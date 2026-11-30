//! Атомарная запись базы и резервная копия — порт `pygpod/db/transaction.py` плюс
//! `MusicToolsBackups` из Python-версии.
//!
//! Один `rename` атомарен, а сохранение трогает несколько файлов (iTunesDB, ArtworkDB,
//! `.ithmb`). Поэтому:
//! 1. staging: каждый новый файл пишется рядом с целью как `<имя>.pygpod-new` и сбрасывается
//!    на диск; цель при этом не меняется;
//! 2. журнал `iPod_Control/iTunes/pygpod.journal` со списком переименований и удалений и
//!    SHA-256 каждого staging-файла — точка фиксации;
//! 3. применение: staging-файлы переименовываются поверх целей, удаления выполняются,
//!    журнал стирается.
//!
//! Имена файлов совпадают с pygpod: недописанную транзакцию Python-версии можно завершить
//! здесь и наоборот. `recover` докатывает журнал (повтор шага безопасен) и удаляет
//! staging-файлы без журнала; при пропавшем staging-файле сверяется SHA-256 цели, иначе
//! запись отвергается — ничего не перезаписывается.

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::artwork::ArtworkDb;
use crate::i18n::t;

pub const STAGING_SUFFIX: &str = ".pygpod-new";
pub const JOURNAL_NAME: &str = "pygpod.journal";
pub const ITUNES_DIR: &str = "iPod_Control/iTunes";
pub const ARTWORK_DIR: &str = "iPod_Control/Artwork";
pub const BACKUP_DIR: &str = "iPod_Control/iTunes/MusicToolsBackups";

/// Файлы базы устройства и их имена в резервной копии (как в `ipod_transfer.py`).
pub const DEVICE_DATABASES: [(&str, &str); 4] = [
    ("iPod_Control/iTunes/iTunesDB", "iTunesDB"),
    ("iPod_Control/iTunes/iTunesCDB", "iTunesCDB"),
    ("iPod_Control/iTunes/iTunesPrefs", "iTunesPrefs"),
    ("iPod_Control/Artwork/ArtworkDB", "ArtworkDB"),
];

#[derive(Debug)]
struct Staged {
    staging: PathBuf,
    target: PathBuf,
    sha256: String,
}

/// Набор файлов, которые попадут на устройство все вместе или никак.
pub struct Transaction {
    root: PathBuf,
    staged: Vec<Staged>,
    deletes: Vec<PathBuf>,
    done: bool,
    journal_written: bool,
}

impl Transaction {
    pub fn new(root: &Path) -> Result<Transaction, String> {
        let root = absolute(root)?;
        if !root.is_dir() {
            return Err(format!(
                "{}: {}",
                root.display(),
                t("не папка устройства", "not a device folder"),
            ));
        }
        Ok(Transaction {
            root,
            staged: Vec::new(),
            deletes: Vec::new(),
            done: false,
            journal_written: false,
        })
    }

    /// Начинает новую версию файла `target`.
    pub fn stage_bytes(&mut self, target: &Path, data: &[u8]) -> Result<(), String> {
        if self.done {
            return Err(t(
                "транзакция уже завершена",
                "the transaction is already finished",
            )
            .to_string());
        }
        let target = self.resolve(target)?;
        let staging = sibling_staging(&target);
        self.resolve(&staging)?;
        if let Some(parent) = staging.parent() {
            std::fs::create_dir_all(parent).map_err(|ex| format!("{}: {ex}", parent.display()))?;
        }
        std::fs::write(&staging, data).map_err(|ex| format!("{}: {ex}", staging.display()))?;
        // тот же файл дважды в одну транзакцию — побеждает последняя версия
        self.staged.retain(|item| item.staging != staging);
        let sha256 = sha256_hex(data);
        {
            let file = std::fs::OpenOptions::new()
                .write(true)
                .open(&staging)
                .map_err(|ex| format!("{}: {ex}", staging.display()))?;
            file.sync_all()
                .map_err(|ex| format!("{}: {ex}", staging.display()))?;
        }
        self.staged.push(Staged {
            staging,
            target,
            sha256,
        });
        Ok(())
    }

    /// Удаляет файл после фиксации (например, старый `.ithmb`).
    #[cfg(test)]
    pub fn delete_on_commit(&mut self, path: &Path) -> Result<(), String> {
        let path = self.resolve(path)?;
        self.deletes.push(path);
        Ok(())
    }

    /// Достигнута ли точка фиксации: изменения применены `commit()` или будут применены
    /// `recover()` при следующем открытии.
    #[cfg(test)]
    pub fn journal_written(&self) -> bool {
        self.journal_written
    }

    pub fn commit(&mut self) -> Result<(), String> {
        if self.done {
            return Err(t(
                "транзакция уже завершена",
                "the transaction is already finished",
            )
            .to_string());
        }
        self.write_journal()?;
        self.done = true;
        self.journal_written = true;
        apply_journal(&self.root)
    }

    /// Отменяет подготовленные файлы; цели не тронуты.
    #[cfg(test)]
    pub fn abort(&mut self) {
        if self.done {
            return;
        }
        self.done = true;
        for item in &self.staged {
            let _ = std::fs::remove_file(&item.staging);
        }
    }

    fn resolve(&self, path: &Path) -> Result<PathBuf, String> {
        resolve_inside(&self.root, path)
    }

    fn relative(&self, path: &Path) -> Result<String, String> {
        let absolute = self.resolve(path)?;
        let relative = absolute.strip_prefix(&self.root).map_err(|_| {
            format!(
                "{} {}",
                absolute.display(),
                t("вне устройства", "is outside the device"),
            )
        })?;
        Ok(relative
            .components()
            .map(|component| component.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"))
    }

    fn write_journal(&mut self) -> Result<(), String> {
        let mut replace = Vec::with_capacity(self.staged.len());
        for item in &self.staged {
            replace.push(vec![
                self.relative(&item.staging)?,
                self.relative(&item.target)?,
                item.sha256.clone(),
            ]);
        }
        let mut delete = Vec::with_capacity(self.deletes.len());
        for path in &self.deletes {
            delete.push(self.relative(path)?);
        }
        let journal = Journal { replace, delete };
        let path = journal_path(&self.root);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|ex| format!("{}: {ex}", parent.display()))?;
        }
        let temporary = path.with_extension("journal.tmp");
        let data = serde_json::to_vec(&journal)
            .map_err(|ex| format!("{}: {ex}", t("журнал", "journal")))?;
        std::fs::write(&temporary, data).map_err(|ex| format!("{}: {ex}", temporary.display()))?;
        if let Ok(file) = std::fs::File::open(&temporary) {
            let _ = file.sync_all();
        }
        std::fs::rename(&temporary, &path).map_err(|ex| format!("{}: {ex}", path.display()))?;
        sync_dir(path.parent());
        Ok(())
    }

    /// Записывает журнал, не применяя его (проверка восстановления).
    #[cfg(test)]
    fn write_journal_only(&mut self) -> Result<(), String> {
        self.write_journal()
    }
}

#[derive(Serialize, Deserialize)]
struct Journal {
    #[serde(default)]
    replace: Vec<Vec<String>>,
    #[serde(default)]
    delete: Vec<String>,
}

#[derive(Debug, PartialEq)]
pub enum Recovered {
    Nothing,
    RolledForward,
    RolledBack,
}

/// Есть ли журнал недописанной транзакции.
pub fn interrupted_commit(root: &Path) -> bool {
    root.join(ITUNES_DIR).join(JOURNAL_NAME).is_file()
}

/// Завершает или отменяет прерванную запись.
pub fn recover(root: &Path) -> Result<Recovered, String> {
    let root = absolute(root)?;
    let mut result = Recovered::Nothing;
    if journal_path(&root).is_file() {
        apply_journal(&root)?;
        result = Recovered::RolledForward;
    }
    for dir in staging_dirs(&root) {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.ends_with(STAGING_SUFFIX) || name == format!("{JOURNAL_NAME}.tmp") {
                let _ = std::fs::remove_file(entry.path());
                if result != Recovered::RolledForward {
                    result = Recovered::RolledBack;
                }
            }
        }
    }
    Ok(result)
}

/// Копия базы и обложек перед записью: `iPod_Control/iTunes/MusicToolsBackups/<штамп>/`.
/// Возвращает папку копии.
pub fn backup_databases(root: &Path) -> Result<PathBuf, String> {
    let root = absolute(root)?;
    if !root.join("iPod_Control/iTunes/iTunesDB").is_file() {
        return Err(t(
            "На устройстве не найдена iTunesDB; передача отменена",
            "iTunesDB was not found on the device; transfer cancelled",
        )
        .to_string());
    }
    let directory = root.join(BACKUP_DIR).join(timestamp());
    if directory.exists() {
        return Err(format!(
            "{} {} {}",
            t("копия", "backup"),
            directory.display(),
            t("уже существует", "already exists"),
        ));
    }
    std::fs::create_dir_all(directory.join("Artwork"))
        .map_err(|ex| format!("{}: {ex}", directory.display()))?;
    for (relative, name) in DEVICE_DATABASES {
        let source = root.join(relative);
        if source.is_file() {
            copy_file(&source, &directory.join(name))?;
        }
    }
    let artwork = root.join(ARTWORK_DIR);
    if let Ok(entries) = std::fs::read_dir(&artwork) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() && has_extension(&path, "ithmb") {
                copy_file(&path, &directory.join("Artwork").join(entry.file_name()))?;
            }
        }
    }
    Ok(directory)
}

/// Возвращает файлы базы и `.ithmb` из копии на устройство (атомарно, через временный файл).
pub fn restore_backup(backup: &Path, root: &Path) -> Result<(), String> {
    let root = absolute(root)?;
    for (relative, name) in DEVICE_DATABASES {
        restore_file(&backup.join(name), &root.join(relative))?;
    }
    if let Ok(entries) = std::fs::read_dir(backup.join("Artwork")) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() && has_extension(&path, "ithmb") {
                restore_file(&path, &root.join(ARTWORK_DIR).join(entry.file_name()))?;
            }
        }
    }
    Ok(())
}

/// Сохраняет iTunesDB и обложки одной транзакцией, предварительно завершив прерванную запись.
pub fn save_databases(
    root: &Path,
    itunesdb: &[u8],
    artwork: Option<&ArtworkDb>,
) -> Result<(), String> {
    recover(root)?;
    let mut transaction = Transaction::new(root)?;
    transaction.stage_bytes(&root.join("iPod_Control/iTunes/iTunesDB"), itunesdb)?;
    if let Some(artwork) = artwork {
        transaction.stage_bytes(
            &root.join(ARTWORK_DIR).join("ArtworkDB"),
            &artwork.to_bytes()?,
        )?;
        for (name, data) in &artwork.ithmb {
            transaction.stage_bytes(&root.join(ARTWORK_DIR).join(name), data)?;
        }
    }
    transaction.commit()
}

fn apply_journal(root: &Path) -> Result<(), String> {
    let path = journal_path(root);
    let data = std::fs::read(&path).map_err(|ex| format!("{}: {ex}", path.display()))?;
    let journal: Journal = serde_json::from_slice(&data)
        .map_err(|ex| format!("{} {}: {ex}", t("журнал", "journal"), path.display()))?;

    let mut replace = Vec::new();
    for entry in &journal.replace {
        if entry.len() < 2 {
            return Err(
                t("в журнале запись без цели", "a journal entry has no target").to_string(),
            );
        }
        let staging = resolve_relative(root, &entry[0])?;
        let target = resolve_relative(root, &entry[1])?;
        if !staging.exists() {
            let expected = entry.get(2).filter(|hash| !hash.is_empty());
            if let Some(expected) = expected
                && sha256_file(&target).as_deref() != Some(expected.as_str())
            {
                return Err(format!(
                    "{}: {} {} {} {}; {} ({} {} {})",
                    t(
                        "незавершённое сохранение нельзя завершить",
                        "an unfinished save cannot be completed"
                    ),
                    entry[0],
                    t("пропал, а", "is gone, and"),
                    entry[1],
                    t("не содержит его данных", "does not contain its data"),
                    t("ничего не перезаписано", "nothing was overwritten"),
                    t("удалите", "delete"),
                    path.display(),
                    t("или восстановите копию", "or restore a backup"),
                ));
            }
        }
        replace.push((staging, target));
    }

    for (staging, target) in replace {
        if staging.exists() {
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|ex| format!("{}: {ex}", parent.display()))?;
            }
            std::fs::rename(&staging, &target)
                .map_err(|ex| format!("{}: {ex}", target.display()))?;
            sync_dir(target.parent());
        }
    }
    for relative in &journal.delete {
        let target = resolve_relative(root, relative)?;
        match std::fs::remove_file(&target) {
            Ok(()) => sync_dir(target.parent()),
            Err(ex) if ex.kind() == std::io::ErrorKind::NotFound => {}
            Err(ex) => return Err(format!("{}: {ex}", target.display())),
        }
    }
    std::fs::remove_file(&path).map_err(|ex| format!("{}: {ex}", path.display()))?;
    sync_dir(path.parent());
    Ok(())
}

fn journal_path(root: &Path) -> PathBuf {
    root.join(ITUNES_DIR).join(JOURNAL_NAME)
}

fn sibling_staging(target: &Path) -> PathBuf {
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    target.with_file_name(format!("{name}{STAGING_SUFFIX}"))
}

fn resolve_relative(root: &Path, relative: &str) -> Result<PathBuf, String> {
    if relative.starts_with('/') || relative.starts_with('\\') || relative.contains(':') {
        return Err(format!(
            "{}: {relative:?}",
            t("недопустимый путь в журнале", "invalid path in the journal")
        ));
    }
    let mut path = root.to_path_buf();
    for part in relative.split(['/', '\\']) {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return Err(format!(
                "{}: {relative:?}",
                t(
                    "путь в журнале выходит за устройство",
                    "a journal path points outside the device"
                )
            ));
        }
        path.push(part);
    }
    Ok(path)
}

fn resolve_inside(root: &Path, path: &Path) -> Result<PathBuf, String> {
    let absolute = absolute(path)?;
    if !absolute.starts_with(root) {
        return Err(format!(
            "{} {}",
            path.display(),
            t("вне устройства", "is outside the device")
        ));
    }
    Ok(absolute)
}

/// Абсолютный путь без разворота ссылок и без `..`.
pub fn absolute(path: &Path) -> Result<PathBuf, String> {
    let path = std::path::absolute(path).map_err(|ex| format!("{}: {ex}", path.display()))?;
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(format!(
                    "{}: {}",
                    t(
                        "путь с .. не поддерживается",
                        "paths with .. are not supported"
                    ),
                    path.display()
                ));
            }
            other => normalized.push(other),
        }
    }
    Ok(normalized)
}

fn staging_dirs(root: &Path) -> Vec<PathBuf> {
    [ITUNES_DIR, ARTWORK_DIR, "Photos", "Photos/Thumbs"]
        .iter()
        .map(|relative| root.join(relative))
        .filter(|path| path.is_dir())
        .collect()
}

fn copy_file(source: &Path, target: &Path) -> Result<(), String> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|ex| format!("{}: {ex}", parent.display()))?;
    }
    std::fs::copy(source, target)
        .map(|_| ())
        .map_err(|ex| format!("{} → {}: {ex}", source.display(), target.display()))
}

fn restore_file(backup: &Path, target: &Path) -> Result<(), String> {
    if !backup.is_file() {
        return Ok(());
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|ex| format!("{}: {ex}", parent.display()))?;
    }
    let temporary = target.with_file_name(format!(
        "{}.restore-{}",
        target
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default(),
        std::process::id()
    ));
    std::fs::copy(backup, &temporary).map_err(|ex| format!("{}: {ex}", temporary.display()))?;
    std::fs::rename(&temporary, target).map_err(|ex| format!("{}: {ex}", target.display()))?;
    Ok(())
}

fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
}

fn sync_dir(path: Option<&Path>) {
    if let Some(path) = path
        && let Ok(directory) = std::fs::File::open(path)
    {
        let _ = directory.sync_all(); // на Windows каталоги не открываются — не ошибка
    }
}

/// Штамп в локальном времени, как `%Y%m%d_%H%M%S_%f` в Python-версии.
fn timestamp() -> String {
    let (year, month, day, hour, minute, second, micros) = local_time();
    format!("{year:04}{month:02}{day:02}_{hour:02}{minute:02}{second:02}_{micros:06}")
}

#[cfg(windows)]
fn local_time() -> (u16, u16, u16, u16, u16, u16, u32) {
    #[repr(C)]
    struct SystemTime {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }
    unsafe extern "system" {
        fn GetLocalTime(time: *mut SystemTime);
    }
    let mut time = SystemTime {
        year: 0,
        month: 0,
        day_of_week: 0,
        day: 0,
        hour: 0,
        minute: 0,
        second: 0,
        milliseconds: 0,
    };
    unsafe { GetLocalTime(&mut time) };
    (
        time.year,
        time.month,
        time.day,
        time.hour,
        time.minute,
        time.second,
        time.milliseconds as u32 * 1000,
    )
}

#[cfg(not(windows))]
fn local_time() -> (u16, u16, u16, u16, u16, u16, u32) {
    use std::time::{SystemTime, UNIX_EPOCH};
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    let days = seconds.div_euclid(86_400);
    let rest = seconds.rem_euclid(86_400);
    // гражданская дата из числа дней от 1970-01-01 (Howard Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u16;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u16;
    let year = (yoe + era * 400 + if month <= 2 { 1 } else { 0 }) as u16;
    (
        year,
        month,
        day,
        (rest / 3_600) as u16,
        ((rest % 3_600) / 60) as u16,
        (rest % 60) as u16,
        0,
    )
}

// --- SHA-256 (журналу нужен именно он: формат совместим с pygpod) -------------------

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub fn sha256_hex(data: &[u8]) -> String {
    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut message = Vec::with_capacity(data.len() + 72);
    message.extend_from_slice(data);
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_len.to_be_bytes());

    for block in message.as_chunks::<64>().0 {
        let mut words = [0u32; 64];
        for (index, chunk) in block.as_chunks::<4>().0.iter().enumerate() {
            words[index] = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        for index in 16..64 {
            let s0 = words[index - 15].rotate_right(7)
                ^ words[index - 15].rotate_right(18)
                ^ (words[index - 15] >> 3);
            let s1 = words[index - 2].rotate_right(17)
                ^ words[index - 2].rotate_right(19)
                ^ (words[index - 2] >> 10);
            words[index] = words[index - 16]
                .wrapping_add(s0)
                .wrapping_add(words[index - 7])
                .wrapping_add(s1);
        }
        let mut w = state;
        for index in 0..64 {
            let s1 = w[4].rotate_right(6) ^ w[4].rotate_right(11) ^ w[4].rotate_right(25);
            let ch = (w[4] & w[5]) ^ (!w[4] & w[6]);
            let temp1 = w[7]
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[index])
                .wrapping_add(words[index]);
            let s0 = w[0].rotate_right(2) ^ w[0].rotate_right(13) ^ w[0].rotate_right(22);
            let maj = (w[0] & w[1]) ^ (w[0] & w[2]) ^ (w[1] & w[2]);
            let temp2 = s0.wrapping_add(maj);
            w[7] = w[6];
            w[6] = w[5];
            w[5] = w[4];
            w[4] = w[3].wrapping_add(temp1);
            w[3] = w[2];
            w[2] = w[1];
            w[1] = w[0];
            w[0] = temp1.wrapping_add(temp2);
        }
        for index in 0..8 {
            state[index] = state[index].wrapping_add(w[index]);
        }
    }
    state.iter().map(|word| format!("{word:08x}")).collect()
}

fn sha256_file(path: &Path) -> Option<String> {
    std::fs::read(path).ok().map(|data| sha256_hex(&data))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("mt_txn_{}_{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(path.join(ITUNES_DIR)).unwrap();
        std::fs::create_dir_all(path.join(ARTWORK_DIR)).unwrap();
        path
    }

    #[test]
    fn sha256_known_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn commit_replaces_files_and_removes_journal() {
        let root = temp_root("commit");
        let database = root.join(ITUNES_DIR).join("iTunesDB");
        std::fs::write(&database, b"old").unwrap();
        let mut transaction = Transaction::new(&root).unwrap();
        transaction.stage_bytes(&database, b"new").unwrap();
        transaction.commit().unwrap();
        assert_eq!(std::fs::read(&database).unwrap(), b"new");
        assert!(!interrupted_commit(&root));
        assert!(!database.with_file_name("iTunesDB.pygpod-new").exists());
    }

    #[test]
    fn delete_on_commit_removes_file_after_commit() {
        let root = temp_root("delete");
        let stale = root.join(ARTWORK_DIR).join("F1027_2.ithmb");
        std::fs::write(&stale, b"stale").unwrap();
        let database = root.join(ITUNES_DIR).join("iTunesDB");
        std::fs::write(&database, b"old").unwrap();
        let mut transaction = Transaction::new(&root).unwrap();
        transaction.stage_bytes(&database, b"new").unwrap();
        transaction.delete_on_commit(&stale).unwrap();
        assert!(!transaction.journal_written());
        transaction.commit().unwrap();
        assert!(transaction.journal_written());
        assert!(!stale.exists(), "устаревший файл удалён");
        assert_eq!(std::fs::read(&database).unwrap(), b"new");
    }

    #[test]
    fn abort_leaves_target_untouched() {
        let root = temp_root("abort");
        let database = root.join(ITUNES_DIR).join("iTunesDB");
        std::fs::write(&database, b"old").unwrap();
        let mut transaction = Transaction::new(&root).unwrap();
        transaction.stage_bytes(&database, b"new").unwrap();
        transaction.abort();
        assert_eq!(std::fs::read(&database).unwrap(), b"old");
        assert_eq!(recover(&root).unwrap(), Recovered::Nothing);
    }

    #[test]
    fn leftover_staging_is_rolled_back() {
        let root = temp_root("rollback");
        let database = root.join(ITUNES_DIR).join("iTunesDB");
        std::fs::write(&database, b"old").unwrap();
        {
            let mut transaction = Transaction::new(&root).unwrap();
            transaction.stage_bytes(&database, b"new").unwrap();
            // как при обрыве: процесс завершился, не дойдя до commit
        }
        assert_eq!(recover(&root).unwrap(), Recovered::RolledBack);
        assert_eq!(std::fs::read(&database).unwrap(), b"old");
    }

    #[test]
    fn journal_is_rolled_forward() {
        let root = temp_root("rollforward");
        let database = root.join(ITUNES_DIR).join("iTunesDB");
        std::fs::write(&database, b"old").unwrap();
        let mut transaction = Transaction::new(&root).unwrap();
        transaction.stage_bytes(&database, b"new").unwrap();
        transaction.write_journal_only().unwrap();
        assert!(interrupted_commit(&root));
        assert_eq!(recover(&root).unwrap(), Recovered::RolledForward);
        assert_eq!(std::fs::read(&database).unwrap(), b"new");
        assert!(!interrupted_commit(&root));
    }

    #[test]
    fn replay_is_idempotent_when_file_was_already_renamed() {
        let root = temp_root("idempotent");
        let database = root.join(ITUNES_DIR).join("iTunesDB");
        std::fs::write(&database, b"old").unwrap();
        let mut transaction = Transaction::new(&root).unwrap();
        transaction.stage_bytes(&database, b"new").unwrap();
        transaction.write_journal_only().unwrap();
        // первый проход докатил переименование, журнал остался
        std::fs::rename(database.with_file_name("iTunesDB.pygpod-new"), &database).unwrap();
        assert_eq!(recover(&root).unwrap(), Recovered::RolledForward);
        assert_eq!(std::fs::read(&database).unwrap(), b"new");
    }

    #[test]
    fn missing_staging_with_wrong_target_is_refused() {
        let root = temp_root("refused");
        let database = root.join(ITUNES_DIR).join("iTunesDB");
        std::fs::write(&database, b"old").unwrap();
        let mut transaction = Transaction::new(&root).unwrap();
        transaction.stage_bytes(&database, b"new").unwrap();
        transaction.write_journal_only().unwrap();
        std::fs::remove_file(database.with_file_name("iTunesDB.pygpod-new")).unwrap();
        let error = recover(&root).unwrap_err();
        assert!(error.contains("нельзя завершить"), "{error}");
        assert_eq!(std::fs::read(&database).unwrap(), b"old");
    }

    #[test]
    fn path_outside_device_is_rejected() {
        let root = temp_root("escape");
        let mut transaction = Transaction::new(&root).unwrap();
        let outside = root.join("..").join("evil.txt");
        assert!(transaction.stage_bytes(&outside, b"x").is_err());
        let relative_escape = root.join("iTunes").join("..").join("..").join("evil.txt");
        assert!(transaction.stage_bytes(&relative_escape, b"x").is_err());
        // два «..» из iPod_Control/iTunes возвращают в корень — это допустимо
        let inside = root
            .join(ITUNES_DIR)
            .join("..")
            .join("..")
            .join("inside.txt");
        assert!(transaction.stage_bytes(&inside, b"x").is_ok());
    }

    #[test]
    fn backup_and_restore_round_trip() {
        let root = temp_root("backup");
        let database = root.join("iPod_Control/iTunes/iTunesDB");
        std::fs::create_dir_all(database.parent().unwrap()).unwrap();
        std::fs::write(&database, b"original").unwrap();
        let artwork = root.join(ARTWORK_DIR).join("F1027_1.ithmb");
        std::fs::write(&artwork, b"frame").unwrap();
        std::fs::write(root.join(ARTWORK_DIR).join("ArtworkDB"), b"artdb").unwrap();

        let backup = backup_databases(&root).unwrap();
        assert_eq!(std::fs::read(backup.join("iTunesDB")).unwrap(), b"original");
        assert_eq!(std::fs::read(backup.join("ArtworkDB")).unwrap(), b"artdb");
        assert_eq!(
            std::fs::read(backup.join("Artwork/F1027_1.ithmb")).unwrap(),
            b"frame"
        );

        std::fs::write(&database, b"broken").unwrap();
        std::fs::write(&artwork, b"broken frame").unwrap();
        restore_backup(&backup, &root).unwrap();
        assert_eq!(std::fs::read(&database).unwrap(), b"original");
        assert_eq!(std::fs::read(&artwork).unwrap(), b"frame");
    }

    #[test]
    fn backup_requires_itunesdb() {
        let root = temp_root("nodb");
        assert!(backup_databases(&root).is_err());
    }

    #[test]
    fn save_databases_writes_both_files() {
        let root = temp_root("save");
        std::fs::create_dir_all(root.join(ITUNES_DIR)).unwrap();
        std::fs::write(root.join(ITUNES_DIR).join("iTunesDB"), b"old").unwrap();
        let mut art = ArtworkDb::create_empty();
        let image = image::RgbImage::from_pixel(10, 10, image::Rgb([1, 2, 3]));
        let mut jpeg = Vec::new();
        image::DynamicImage::ImageRgb8(image)
            .write_to(
                &mut std::io::Cursor::new(&mut jpeg),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        art.add_image(5, &jpeg).unwrap();
        save_databases(&root, b"new database", Some(&art)).unwrap();
        assert_eq!(
            std::fs::read(root.join(ITUNES_DIR).join("iTunesDB")).unwrap(),
            b"new database"
        );
        let artwork_db = root.join(ARTWORK_DIR).join("ArtworkDB");
        assert!(artwork_db.is_file());
        assert!(root.join(ARTWORK_DIR).join("F1027_1.ithmb").is_file());
        assert!(!interrupted_commit(&root));
        let reparsed = ArtworkDb::from_bytes(&std::fs::read(&artwork_db).unwrap()).unwrap();
        assert_eq!(reparsed.images.len(), 1);
    }

    /// Запись настоящих баз в копию iPod через транзакцию — проверка через pygpod отдельно.
    #[test]
    #[ignore]
    fn writes_real_databases_through_transaction() {
        let (Ok(db_path), Ok(art_dir), Some(out)) = (
            std::env::var("MT_ITUNESDB"),
            std::env::var("MT_ARTWORK_DIR"),
            std::env::var_os("MT_OUT_DIR").map(PathBuf::from),
        ) else {
            eprintln!("MT_ITUNESDB/MT_ARTWORK_DIR/MT_OUT_DIR не заданы — тест пропущен");
            return;
        };
        let root = out.join("ipod");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("iPod_Control/iTunes")).unwrap();
        std::fs::create_dir_all(root.join(ARTWORK_DIR)).unwrap();
        let art_dir = PathBuf::from(art_dir);
        for entry in std::fs::read_dir(&art_dir).unwrap().flatten() {
            if entry.path().is_file() {
                std::fs::copy(entry.path(), root.join(ARTWORK_DIR).join(entry.file_name()))
                    .unwrap();
            }
        }
        let artwork_database = if art_dir.join("ArtworkDB").is_file() {
            art_dir.join("ArtworkDB")
        } else {
            PathBuf::from(&art_dir).parent().unwrap().join("ArtworkDB")
        };
        std::fs::copy(&artwork_database, root.join(ARTWORK_DIR).join("ArtworkDB")).unwrap();
        std::fs::copy(&db_path, root.join("iPod_Control/iTunes/iTunesDB")).unwrap();

        let mut db = crate::ipod::db::Database::open(&root.join("iPod_Control/iTunes/iTunesDB"))
            .expect("iTunesDB разобрана");
        let track = crate::ipod::writer::NewTrack {
            title: "Транзакция MusicTools".to_string(),
            artist: "MusicTools".to_string(),
            album: "Проверка записи".to_string(),
            year: 2026,
            duration_ms: 90_000,
            file_size: 1_000_000,
            bitrate: 256,
            sample_rate: 44100,
            ipod_path: ":iPod_Control:Music:F07:MTXN.m4a".to_string(),
            ..Default::default()
        };
        let dbid = crate::ipod::writer::add_track(&mut db, &track)
            .expect("трек добавлен")
            .dbid;

        let mut art = ArtworkDb::open(&root.join(ARTWORK_DIR)).expect("ArtworkDB разобрана");
        let mut pixels = image::RgbImage::new(200, 200);
        for (x, y, pixel) in pixels.enumerate_pixels_mut() {
            *pixel = image::Rgb([(x % 256) as u8, (y % 256) as u8, 90]);
        }
        let mut jpeg = Vec::new();
        image::DynamicImage::ImageRgb8(pixels)
            .write_to(
                &mut std::io::Cursor::new(&mut jpeg),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        let image_id = art.add_image(dbid, &jpeg).expect("обложка добавлена");
        crate::ipod::artwork::set_track_artwork(&mut db, dbid, image_id, jpeg.len() as u32)
            .expect("ссылка прописана");

        let backup = backup_databases(&root).expect("копия сделана");
        save_databases(
            &root,
            &crate::ipod::writer::write_database(&db).unwrap(),
            Some(&art),
        )
        .expect("база записана");

        assert!(!interrupted_commit(&root));
        assert!(backup.join("iTunesDB").is_file());
        assert!(backup.join("ArtworkDB").is_file());
        let written = crate::ipod::db::Database::open(&root.join("iPod_Control/iTunes/iTunesDB"))
            .expect("своя же база читается");
        assert!(written.damage.is_empty());
        assert_eq!(written.tracks.len(), db.tracks.len());
        let artwork_written = ArtworkDb::open(&root.join(ARTWORK_DIR)).unwrap();
        assert_eq!(artwork_written.images.len(), art.images.len());
        println!(
            "dbid={dbid} image_id={image_id} копия={} → {}",
            backup.display(),
            root.display()
        );
    }
}
