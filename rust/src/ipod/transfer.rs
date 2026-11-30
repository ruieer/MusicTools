//! Передача музыки на iPod — порт `src/engine/ipod_transfer.py` для nano 2G.
//!
//! Порядок: проверка тома и модели, запрет при запущенном iTunes, подготовка файлов
//! (конвертация в m4a 256k с кэшем по SHA-256), сверка содержимого с уже лежащими на
//! устройстве треками, проверка свободного места, резервная копия базы, копирование
//! файлов, добавление треков и обложек, плейлист, запись базы одной транзакцией и
//! проверка результата чтением. Если новые записи не подтвердились — база и `.ithmb`
//! восстанавливаются из копии, скопированные файлы удаляются.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use lofty::file::{AudioFile, TaggedFileExt};
use lofty::prelude::{Accessor, ItemKey};
use lofty::read_from_path;

use crate::i18n::t;
use crate::{covers, env};

use super::artwork::{ArtworkDb, set_track_artwork};
use super::db::{Database, MHIP, MHSD, MHYP, Record};
use super::models::{self, Generation};
use super::txn::{self, sha256_hex};
use super::writer::{self, NewTrack};

/// Форматы, которые nano 2G проигрывает как есть.
pub const COMPATIBLE: [&str; 7] = ["mp3", "m4a", "m4b", "aac", "wav", "aiff", "aif"];
/// Всё, что принимаем на вход (остальное конвертируется в m4a).
pub const AUDIO_EXTENSIONS: [&str; 11] = [
    "mp3", "m4a", "m4b", "aac", "wav", "aiff", "aif", "flac", "opus", "ogg", "wma",
];
const PROCESSES_TO_CLOSE: [&str; 1] = ["itunes.exe"];
const PROCESSES_HELPER: [&str; 1] = ["ituneshelper.exe"];
const RESERVE_BYTES: u64 = 5 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct Device {
    pub root: PathBuf,
    pub model: String,
    pub model_number: String,
    pub generation: Generation,
    pub artwork: bool,
    pub free: u64,
    pub musicdirs: u8,
    pub sqlite: bool,
    pub shuffle: bool,
}

#[derive(Debug, Clone)]
pub struct Options {
    pub with_artwork: bool,
    pub playlist: String,
    pub assume_nano2g: bool,
    pub allow_other: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            with_artwork: true,
            playlist: String::new(),
            assume_nano2g: false,
            allow_other: false,
        }
    }
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub added: usize,
    pub already: usize,
    pub total: usize,
    pub backup: Option<PathBuf>,
}

/// Музыкальные поля исходного файла (теги + встроенная обложка).
#[derive(Debug, Default, Clone)]
pub struct Meta {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub albumartist: String,
    pub genre: String,
    pub composer: String,
    pub comment: String,
    pub grouping: String,
    pub year: u32,
    pub track_number: u32,
    pub total_tracks: u32,
    pub cd_number: u32,
    pub total_cds: u32,
    pub cover: Option<Vec<u8>>,
}

/// Том iPod: есть `iPod_Control/iTunes/iTunesDB` и папка `iPod_Control/Music`.
pub fn is_ipod_root(root: &Path) -> bool {
    root.join("iPod_Control/iTunes/iTunesDB").is_file() && root.join("iPod_Control/Music").is_dir()
}

/// `iPod`ы среди подключённых дисков плюс `MUSICTOOLS_IPOD_ROOT` для проверки без устройства.
pub fn find_ipods() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    #[cfg(windows)]
    {
        for letter in b'A'..=b'Z' {
            let root = PathBuf::from(format!("{}:\\", letter as char));
            if drive_type(&root).is_some_and(|kind| kind == 2 || kind == 3) && is_ipod_root(&root) {
                roots.push(root);
            }
        }
    }
    if let Some(extra) = std::env::var_os("MUSICTOOLS_IPOD_ROOT") {
        let extra = PathBuf::from(extra);
        if is_ipod_root(&extra) {
            roots.push(extra);
        }
    }
    roots
}

/// Сведения об устройстве: модель, поколение, обложки, свободное место.
pub fn describe(root: &Path) -> Device {
    let sysinfo = read_sysinfo(root);
    let raw_model_number = sysinfo
        .as_deref()
        .and_then(|text| sysinfo_value(text, "ModelNumStr"))
        .unwrap_or_default();
    let serial = read_serial(root);
    let mut info = models::lookup_model(&raw_model_number)
        .or_else(|| serial.as_deref().and_then(models::lookup_serial));
    if info.is_none() && is_ipod_root(root) {
        #[cfg(windows)]
        if let Some(usb) = super::usb::for_mountpoint(root) {
            info = models::lookup_serial(&usb.serial)
                .or_else(|| models::lookup_usb_product(usb.product_id, usb.capacity_gb));
        }
    }
    let generation = info
        .map(|info| info.generation)
        .unwrap_or(Generation::Unknown);
    let model_number = info
        .map(|info| info.number.clone())
        .unwrap_or_else(|| clean_model_number(&raw_model_number));
    let model_name = sysinfo
        .as_deref()
        .and_then(|text| sysinfo_value(text, "Model"))
        .unwrap_or_default();
    let sqlite = std::fs::read(root.join("iPod_Control/iTunes/iTunesDB"))
        .map(|data| data.starts_with(b"SQLite format 3"))
        .unwrap_or(false);
    let shuffle = root.join("iPod_Control/iTunes/iTunesSD").is_file() || generation.is_shuffle();
    let model = info.map(|info| info.display_name()).unwrap_or_else(|| {
        if model_name.is_empty() {
            if model_number.is_empty() {
                t("iPod (модель неизвестна)", "iPod (unknown model)").to_string()
            } else {
                format!("iPod {model_number}")
            }
        } else {
            model_name
        }
    });
    Device {
        root: root.to_path_buf(),
        model,
        model_number,
        artwork: info.is_some_and(|info| info.generation.supports_artwork()) && !shuffle,
        free: free_space(root).unwrap_or(0),
        musicdirs: info.map(|info| info.musicdirs).unwrap_or(0),
        generation,
        sqlite,
        shuffle,
    }
}

/// Можно ли писать в этот iPod (как `check_model` в Python-версии).
pub fn check_model(
    device: &Device,
    assume_nano2g: bool,
    allow_other: bool,
) -> Result<String, String> {
    if device.shuffle || device.generation.is_shuffle() {
        return Err(t(
            "iPod shuffle не поддерживается (у него другая база — iTunesSD)",
            "iPod shuffle is not supported (it uses a different database — iTunesSD)",
        )
        .to_string());
    }
    if device.sqlite {
        return Err(format!(
            "{}: {}",
            device.model,
            t(
                "база SQLite (nano 5G и новее) не поддерживается",
                "SQLite database (nano 5G and newer) is not supported"
            )
        ));
    }
    match device.generation {
        Generation::Nano2 => Ok(format!(
            "{}: {}",
            t("Подтверждена модель", "Model confirmed"),
            device.model
        )),
        Generation::Unknown => {
            if assume_nano2g {
                Ok(t(
                    "Модель не определяется; запись разрешена по подтверждению nano 2G",
                    "The model could not be identified; writing is allowed as nano 2G",
                )
                .to_string())
            } else {
                Err(t(
                    "Модель iPod не определена. Отметьте «это nano 2G», только если это действительно nano 2G",
                    "The iPod model could not be identified. Tick “this is nano 2G” only if it really is nano 2G",
                )
                .to_string())
            }
        }
        _ => {
            if allow_other {
                let note = if device.generation.requires_hash() {
                    t(
                        " (база с подписью, нужен корректный SysInfo)",
                        " (signed database, a valid SysInfo is required)",
                    )
                } else {
                    ""
                };
                Ok(format!(
                    "{} {}: {}{note}",
                    t("Модель", "Model"),
                    device.model,
                    t(
                        "запись разрешена как экспериментальная",
                        "writing allowed as experimental"
                    )
                ))
            } else {
                Err(format!(
                    "{} {}. {}",
                    t("Обнаружен", "Detected"),
                    device.model,
                    t(
                        "Проверенная модель — nano 2G; для этой модели отметьте «разрешить другие модели (экспериментально)»",
                        "Only nano 2G is verified; for this model tick “allow other models (experimental)”"
                    )
                ))
            }
        }
    }
}

/// Аудиофайлы из папки (рекурсивно) или один файл.
pub fn collect_audio(source: &Path) -> Vec<PathBuf> {
    if source.is_dir() {
        let mut files = Vec::new();
        collect_recursive(source, &mut files);
        files.sort();
        files
    } else if source.is_file() {
        vec![source.to_path_buf()]
    } else {
        Vec::new()
    }
}

fn collect_recursive(dir: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_recursive(&path, files);
        } else if is_audio(&path) {
            files.push(path);
        }
    }
}

fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            let ext = ext.to_ascii_lowercase();
            AUDIO_EXTENSIONS.contains(&ext.as_str())
        })
}

fn is_compatible(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            let ext = ext.to_ascii_lowercase();
            COMPATIBLE.contains(&ext.as_str())
        })
}

/// Файл, готовый к копированию: совместимый или сконвертированный в кэше.
pub fn prepare_audio(
    source: &Path,
    cache_dir: &Path,
    log: &mut dyn FnMut(&str),
) -> Result<PathBuf, String> {
    if is_compatible(source) {
        return Ok(source.to_path_buf());
    }
    let data = std::fs::read(source).map_err(|ex| format!("{}: {ex}", source.display()))?;
    let target = cache_dir.join(format!("{}_ipod.m4a", &sha256_hex(&data)[..16]));
    if target.is_file() {
        return Ok(target);
    }
    std::fs::create_dir_all(cache_dir).map_err(|ex| format!("{}: {ex}", cache_dir.display()))?;
    let ffmpeg = env::which("ffmpeg").ok_or(t(
        "Для конвертации нужен ffmpeg из папки bin или переменной PATH",
        "Conversion requires ffmpeg in the bin folder or on PATH",
    ))?;
    log(&format!(
        "   {} {} → m4a 256k",
        t("конвертация", "converting"),
        source.file_name().unwrap_or_default().to_string_lossy()
    ));
    let temporary = target.with_file_name(format!(
        "{}.part.m4a",
        target.file_stem().unwrap_or_default().to_string_lossy()
    ));
    let output = env::command(ffmpeg)
        .arg("-y")
        .arg("-loglevel")
        .arg("error")
        .arg("-i")
        .arg(source)
        .arg("-map")
        .arg("0:a:0")
        .arg("-map_metadata")
        .arg("0")
        .arg("-vn")
        .arg("-c:a")
        .arg("aac")
        .arg("-b:a")
        .arg("256k")
        .arg(&temporary)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|ex| format!("ffmpeg: {ex}"))?;
    if !output.status.success() || !temporary.is_file() {
        let _ = std::fs::remove_file(&temporary);
        let message = String::from_utf8_lossy(&output.stderr);
        let tail: String = message
            .chars()
            .rev()
            .take(2000)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        return Err(if tail.trim().is_empty() {
            t("Ошибка ffmpeg", "ffmpeg failed").to_string()
        } else {
            tail
        });
    }
    std::fs::rename(&temporary, &target).map_err(|ex| format!("{}: {ex}", target.display()))?;
    Ok(target)
}

/// Теги и обложка исходного файла (у сконвертированной копии их может не быть).
pub fn read_meta(source: &Path) -> Meta {
    let mut meta = Meta::default();
    if let Ok(tagged) = read_from_path(source)
        && let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag())
    {
        meta.title = clean(tag.title().map(|v| v.to_string()));
        meta.artist = clean(tag.artist().map(|v| v.to_string()));
        meta.album = clean(tag.album().map(|v| v.to_string()));
        meta.albumartist = clean(tag.get_string(ItemKey::AlbumArtist).map(|v| v.to_string()));
        meta.genre = clean(tag.genre().map(|v| v.to_string()));
        meta.composer = clean(tag.get_string(ItemKey::Composer).map(|v| v.to_string()));
        meta.comment = clean(tag.comment().map(|v| v.to_string()));
        meta.grouping = clean(tag.get_string(ItemKey::ContentGroup).map(|v| v.to_string()));
        meta.year = tag.date().map(|date| u32::from(date.year)).unwrap_or(0);
        meta.track_number = tag.track().unwrap_or(0);
        meta.total_tracks = tag.track_total().unwrap_or(0);
        meta.cd_number = tag.disk().unwrap_or(0);
        meta.total_cds = tag.disk_total().unwrap_or(0);
    }
    let stem = source
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_string())
        .unwrap_or_default();
    if meta.title.is_empty() {
        if meta.artist.is_empty()
            && let Some((artist, title)) = stem.split_once(" - ")
        {
            meta.artist = artist.trim().to_string();
            meta.title = title.trim().to_string();
        }
        if meta.title.is_empty() {
            meta.title = stem;
        }
    }
    if meta.artist.is_empty() {
        meta.artist = "Unknown Artist".to_string();
    }
    if meta.album.is_empty() {
        meta.album = "Unknown Album".to_string();
    }
    meta.cover = covers::load_cover(source);
    meta
}

fn clean(value: Option<String>) -> String {
    value
        .unwrap_or_default()
        .chars()
        .filter(|ch| *ch >= ' ' || *ch == '\t')
        .collect::<String>()
        .trim()
        .to_string()
}

pub(crate) fn prepare_device(
    root: &Path,
    options: &Options,
    log: &mut dyn FnMut(&str),
) -> Result<Device, String> {
    let device = describe(root);
    log(&format!(
        "{} {} — {}",
        t("Устройство:", "Device:"),
        device.model,
        root.display()
    ));
    if let Some(name) = running_process(&PROCESSES_TO_CLOSE)? {
        return Err(format!(
            "{} {name} {}",
            t("Закройте", "Close"),
            t(
                "перед автономной передачей: он может перезаписать базу iPod",
                "before an offline transfer: it can overwrite the iPod database"
            )
        ));
    }
    if running_process(&PROCESSES_HELPER)?.is_some() {
        log(t(
            "Внимание: работает iTunesHelper — он может сам запустить iTunes. Если iTunes откроется, закройте его до конца передачи.",
            "Warning: iTunesHelper is running — it may launch iTunes. If iTunes opens, close it before the transfer ends.",
        ));
    }
    let note = check_model(&device, options.assume_nano2g, options.allow_other)?;
    log(&note);
    if txn::interrupted_commit(root) {
        return Err(t(
            "На iPod осталась незавершённая запись базы. Запустите передачу ещё раз после проверки iPod или восстановите копию из MusicToolsBackups",
            "The iPod has an unfinished database write. Run the transfer again after checking the iPod or restore a backup from MusicToolsBackups",
        )
        .to_string());
    }
    Ok(device)
}

/// Основная операция. `root` — конкретный том или None (искать среди подключённых).
pub fn transfer(
    root: Option<&Path>,
    sources: &[PathBuf],
    options: &Options,
    log: &mut dyn FnMut(&str),
) -> Result<Outcome, String> {
    log(t(
        "Поиск подключённого iPod...",
        "Looking for a connected iPod...",
    ));
    let root = match root {
        Some(root) => {
            if !is_ipod_root(root) {
                return Err(format!(
                    "{}: {}",
                    root.display(),
                    t(
                        "нет iPod_Control/iTunes/iTunesDB — это не iPod или он не смонтирован",
                        "no iPod_Control/iTunes/iTunesDB — not an iPod or not mounted"
                    )
                ));
            }
            root.to_path_buf()
        }
        None => {
            let found = find_ipods();
            match found.len() {
                0 => return Err(t(
                    "iPod не найден: смонтированный том должен содержать iPod_Control/iTunes/iTunesDB",
                    "No iPod found: a mounted volume must contain iPod_Control/iTunes/iTunesDB",
                )
                .to_string()),
                1 => found[0].clone(),
                _ => {
                    let names = found
                        .iter()
                        .map(|path| path.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ");
                    return Err(format!(
                        "{} ({names}) {}",
                        t("Подключено несколько iPod", "Several iPods are connected"),
                        t("— выберите нужный в списке", "— pick the right one in the list")
                    ));
                }
            }
        }
    };
    let device = prepare_device(&root, options, log)?;

    let mut incoming: Vec<PathBuf> = Vec::new();
    for source in sources {
        incoming.extend(collect_audio(source));
    }
    if incoming.is_empty() {
        return Err(t(
            "Не найдено доступных аудиофайлов",
            "No audio files to process",
        )
        .to_string());
    }
    log(&format!(
        "{} {}",
        t("Файлов для обработки:", "Files to process:"),
        incoming.len()
    ));

    let mut db = Database::open(&root.join("iPod_Control/iTunes/iTunesDB"))?;
    log(&format!(
        "iTunesDB: {} {}, {} {}",
        t("версия", "version"),
        db.db_version,
        t("платформа", "platform"),
        db.platform
    ));
    if !db.damage.is_empty() {
        return Err(format!(
            "{}: {}",
            t(
                "iTunesDB повреждена или прочитана не полностью; запись отменена",
                "iTunesDB is damaged or was not fully parsed; writing cancelled"
            ),
            db.damage.join("; ")
        ));
    }
    log(&format!(
        "{} {}",
        t("Треков на iPod:", "Tracks on iPod:"),
        db.tracks.len()
    ));
    let with_artwork = options.with_artwork && device.artwork;
    if options.with_artwork && !with_artwork {
        log(t(
            "Эта модель не показывает обложки — они не добавляются.",
            "This model does not show artwork — it is not added.",
        ));
    }

    let cache_dir = env::app_dir().join("ipod_convert_cache");
    let mut prepared: Vec<(PathBuf, PathBuf)> = Vec::new();
    for source in &incoming {
        log(&format!(
            "{}: {}",
            t("Подготовка", "Preparing"),
            source.file_name().unwrap_or_default().to_string_lossy()
        ));
        match prepare_audio(source, &cache_dir, log) {
            Ok(path) => prepared.push((source.clone(), path)),
            Err(ex) => log(&format!(
                "{}: {ex}",
                t(
                    "   пропуск, подготовить не удалось",
                    "   skipped, could not prepare"
                )
            )),
        }
    }
    if prepared.is_empty() {
        return Err(t(
            "Ни один файл не удалось подготовить",
            "None of the files could be prepared",
        )
        .to_string());
    }

    let mut hashes: Vec<(PathBuf, PathBuf, String, u64)> = Vec::new();
    let mut sizes: Vec<u64> = Vec::new();
    for (source, path) in prepared {
        let data = std::fs::read(&path).map_err(|ex| format!("{}: {ex}", path.display()))?;
        sizes.push(data.len() as u64);
        hashes.push((source, path, sha256_hex(&data), data.len() as u64));
    }

    log(t(
        "Сверка с треками в базе iPod...",
        "Matching against tracks on the iPod...",
    ));
    let mut existing: Vec<(String, u64, u32)> = Vec::new(); // (sha256, dbid, track_id)
    let candidates: Vec<_> = db
        .tracks
        .iter()
        .filter(|track| sizes.contains(&(track.file_size as u64)) && track.ipod_path.is_some())
        .collect();
    for track in &candidates {
        let Some(ipod_path) = &track.ipod_path else {
            continue;
        };
        let path = ipod_path_to_os(&root, ipod_path);
        match std::fs::read(&path) {
            Ok(data) => existing.push((sha256_hex(&data), track.dbid, track.track_id)),
            Err(ex) => log(&format!(
                "{} {ipod_path}: {ex}",
                t(
                    "Не удалось проверить существующий трек",
                    "Could not check the existing track"
                )
            )),
        }
    }
    log(&format!(
        "{} {}",
        t(
            "Совпадающих по размеру треков:",
            "Tracks with a matching size:"
        ),
        candidates.len()
    ));

    let mut selected: Vec<String> = Vec::new();
    let mut to_add: Vec<(PathBuf, PathBuf, String)> = Vec::new();
    let mut already: Vec<u32> = Vec::new();
    for (source, path, digest, _size) in hashes {
        if let Some((_, _, track_id)) = existing.iter().find(|(hash, _, _)| *hash == digest) {
            log(&format!(
                "{}: {}",
                t("Уже на iPod", "Already on iPod"),
                source.file_name().unwrap_or_default().to_string_lossy()
            ));
            already.push(*track_id);
        } else if selected.contains(&digest) {
            log(&format!(
                "{}: {}",
                t(
                    "Повтор в выбранном списке",
                    "Duplicate in the selected list"
                ),
                source.file_name().unwrap_or_default().to_string_lossy()
            ));
        } else {
            selected.push(digest.clone());
            to_add.push((source, path, digest));
        }
    }

    let total = db.tracks.len();
    if to_add.is_empty() && options.playlist.is_empty() {
        log(t(
            "Новых треков нет — база iPod не менялась.",
            "No new tracks — the iPod database was not changed.",
        ));
        return Ok(Outcome {
            added: 0,
            already: already.len(),
            total,
            ..Default::default()
        });
    }

    let required = to_add
        .iter()
        .map(|(_, path, _)| std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0))
        .sum::<u64>()
        + RESERVE_BYTES;
    let free = free_space(&root).ok_or_else(|| {
        t(
            "Не удалось определить свободное место на iPod",
            "Could not determine free space on the iPod",
        )
        .to_string()
    })?;
    if required > free {
        let mb = t("МБ", "MB");
        return Err(format!(
            "{}: {} {} {mb}, {} {} {mb}",
            t("Недостаточно места на iPod", "Not enough space on the iPod"),
            t("нужно около", "needs about"),
            required / (1024 * 1024),
            t("свободно", "free"),
            free / (1024 * 1024)
        ));
    }

    let backup = txn::backup_databases(&root)?;
    log(&format!(
        "{}: {}",
        t("Резервная копия базы", "Database backup"),
        backup.display()
    ));

    let mut artwork = if with_artwork {
        ArtworkDb::open(&root.join(super::txn::ARTWORK_DIR)).ok()
    } else {
        None
    };
    let mut added: Vec<(u32, u64)> = Vec::new(); // (track_id, dbid)
    let mut copied: Vec<PathBuf> = Vec::new();
    let result = (|| -> Result<(), String> {
        for (index, (source, path, digest)) in to_add.iter().enumerate() {
            log(&format!(
                "{} [{}/{}]: {}",
                t("Добавление", "Adding"),
                index + 1,
                to_add.len(),
                source.file_name().unwrap_or_default().to_string_lossy()
            ));
            let extension = path
                .extension()
                .and_then(|ext| ext.to_str())
                .unwrap_or("m4a")
                .to_ascii_lowercase();
            let folder = format!("F{:02}", digest.as_bytes()[0] % device.musicdirs.max(1));
            let mut name = format!("{}.{extension}", digest[..8].to_uppercase());
            let mut relative = format!("iPod_Control/Music/{folder}/{name}");
            let mut counter = 1;
            while root.join(&relative).exists() {
                name = format!("{}_{counter}.{extension}", digest[..8].to_uppercase());
                relative = format!("iPod_Control/Music/{folder}/{name}");
                counter += 1;
            }
            let target = root.join(&relative);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|ex| format!("{}: {ex}", parent.display()))?;
            }
            std::fs::copy(path, &target).map_err(|ex| format!("{}: {ex}", target.display()))?;
            copied.push(target.clone());

            let meta = read_meta(source);
            let file_size = std::fs::metadata(path)
                .map(|m| m.len() as u32)
                .unwrap_or_default();
            let (duration_ms, bitrate, sample_rate) = media_info(path);
            let ipod_path = format!(":iPod_Control:Music:{folder}:{name}");
            let track = NewTrack {
                title: meta.title.clone(),
                artist: meta.artist.clone(),
                album: meta.album.clone(),
                albumartist: meta.albumartist.clone(),
                genre: meta.genre.clone(),
                composer: meta.composer.clone(),
                comment: meta.comment.clone(),
                grouping: meta.grouping.clone(),
                year: meta.year,
                track_number: meta.track_number,
                total_tracks: meta.total_tracks,
                cd_number: meta.cd_number,
                total_cds: meta.total_cds,
                duration_ms,
                file_size,
                bitrate,
                sample_rate,
                ipod_path,
            };
            let added_track = writer::add_track(&mut db, &track)?;
            let album_id = writer::ensure_album(&mut db, &meta.album, &meta.albumartist);
            let artist_id = writer::ensure_artist(&mut db, &meta.artist);
            writer::set_track_groups(&mut db, added_track.dbid, album_id, artist_id);
            if let (Some(artwork), Some(cover)) = (artwork.as_mut(), meta.cover.as_ref()) {
                match artwork.add_image(added_track.dbid, cover) {
                    Ok(image_id) => {
                        set_track_artwork(&mut db, added_track.dbid, image_id, cover.len() as u32)?;
                    }
                    Err(ex) => log(&format!(
                        "   {} ({ex}), {}",
                        t("обложку добавить не удалось", "could not add artwork"),
                        t("трек без обложки", "track left without artwork")
                    )),
                }
            }
            added.push((added_track.track_id, added_track.dbid));
        }

        if !options.playlist.is_empty() {
            let playlist_id = writer::ensure_playlist(&mut db, &options.playlist)?;
            let mut present = playlist_track_ids(&db.root, playlist_id);
            let mut ids: Vec<u32> = already.clone();
            ids.extend(added.iter().map(|(track_id, _)| *track_id));
            for track_id in ids {
                if present.contains(&track_id) {
                    continue;
                }
                writer::add_track_to_playlist(&mut db, playlist_id, track_id)?;
                present.push(track_id);
            }
            log(&format!(
                "{} «{}»: {} {}",
                t("Плейлист", "Playlist"),
                options.playlist,
                t("треков", "tracks"),
                present.len()
            ));
        }

        log(t("Сохранение iTunesDB...", "Saving iTunesDB..."));
        let bytes = writer::write_database(&db)?;
        txn::save_databases(&root, &bytes, artwork.as_ref())
    })();

    if let Err(error) = result {
        let committed = Database::open(&root.join("iPod_Control/iTunes/iTunesDB"))
            .map(|current| {
                current
                    .tracks
                    .iter()
                    .any(|track| added.iter().any(|(_, dbid)| *dbid == track.dbid))
            })
            .unwrap_or(false);
        if committed {
            log(t(
                "Запись базы уже применилась — скопированные файлы оставлены.",
                "The database write already applied — copied files were kept.",
            ));
        } else if let Err(restore_error) = rollback_transfer(&backup, &root, &copied) {
            log(&format!(
                "{}: {restore_error}. {}",
                t(
                    "Не удалось восстановить базу",
                    "Could not restore the database"
                ),
                t("Скопированные файлы оставлены.", "Copied files were kept.")
            ));
            return Err(format!(
                "{error}; {}: {restore_error}",
                t(
                    "восстановление из копии тоже не удалось",
                    "restoring from the backup also failed"
                )
            ));
        }
        return Err(error);
    }

    log(t(
        "Проверка записанной базы...",
        "Verifying the written database...",
    ));
    let verified = match Database::open(&root.join("iPod_Control/iTunes/iTunesDB")) {
        Ok(database) => database,
        Err(error) => {
            rollback_transfer(&backup, &root, &copied).map_err(|restore_error| {
                format!(
                    "{error}; {}: {restore_error}",
                    t(
                        "восстановление из копии тоже не удалось",
                        "restoring from the backup also failed"
                    )
                )
            })?;
            return Err(format!(
                "{} ({error}); {} {}",
                t(
                    "Не удалось прочитать записанную базу",
                    "Could not read the written database"
                ),
                t(
                    "база восстановлена из копии",
                    "database restored from the backup"
                ),
                backup.display()
            ));
        }
    };
    let lost = added
        .iter()
        .any(|(_, dbid)| !verified.tracks.iter().any(|track| track.dbid == *dbid));
    if lost || !verified.damage.is_empty() {
        rollback_transfer(&backup, &root, &copied)?;
        return Err(format!(
            "{}; {} {}",
            t(
                "Не удалось подтвердить новые записи",
                "Could not confirm the new entries"
            ),
            t(
                "база восстановлена из копии",
                "database restored from the backup"
            ),
            backup.display()
        ));
    }

    Ok(Outcome {
        added: added.len(),
        already: already.len(),
        total: verified.tracks.len(),
        backup: Some(backup),
    })
}

fn rollback_transfer(backup: &Path, root: &Path, copied: &[PathBuf]) -> Result<(), String> {
    txn::restore_backup(backup, root)?;
    remove_copied(copied);
    Ok(())
}

fn remove_copied(copied: &[PathBuf]) {
    for path in copied {
        let _ = std::fs::remove_file(path);
    }
}

fn playlist_track_ids(root: &Record, playlist_id: u64) -> Vec<u32> {
    let Some(section) = root
        .children
        .iter()
        .find(|section| section.is(MHSD) && section.mhsd_type() == Some(2))
    else {
        return Vec::new();
    };
    section
        .children
        .iter()
        .flat_map(|list| list.children.iter())
        .find(|playlist| playlist.is(MHYP) && playlist.u64_at(0x1C) == Some(playlist_id))
        .map(|playlist| {
            playlist
                .children
                .iter()
                .filter(|child| child.is(MHIP))
                .filter_map(|child| child.u32_at(0x18))
                .collect()
        })
        .unwrap_or_default()
}

/// `:iPod_Control:Music:F00:file.m4a` → путь в файловой системе.
pub fn ipod_path_to_os(root: &Path, ipod_path: &str) -> PathBuf {
    let mut path = root.to_path_buf();
    for part in ipod_path.trim_matches(':').split(':') {
        if !part.is_empty() {
            path.push(part);
        }
    }
    path
}

fn device_dir(root: &Path) -> PathBuf {
    let control = root.join("iPod_Control");
    if let Ok(entries) = std::fs::read_dir(&control) {
        for entry in entries.flatten() {
            if entry
                .file_name()
                .to_string_lossy()
                .eq_ignore_ascii_case("Device")
                && entry.path().is_dir()
            {
                return entry.path();
            }
        }
    }
    control.join("Device")
}

fn read_sysinfo(root: &Path) -> Option<String> {
    std::fs::read(device_dir(root).join("SysInfo"))
        .ok()
        .map(|data| String::from_utf8_lossy(&data).to_string())
}

fn read_serial(root: &Path) -> Option<String> {
    if let Some(text) = read_sysinfo(root)
        && let Some(serial) = sysinfo_value(&text, "SerialNumber")
    {
        return Some(serial);
    }
    let text = std::fs::read_to_string(device_dir(root).join("SysInfoExtended")).ok()?;
    let key = "<key>SerialNumber</key>";
    let after_key = text.split_once(key)?.1;
    let value = after_key.split_once("<string>")?.1;
    let serial = value.split_once("</string>")?.0.trim();
    (!serial.is_empty()).then(|| serial.to_string())
}

fn clean_model_number(value: &str) -> String {
    value
        .trim()
        .trim_start_matches(['x', 'X'])
        .trim_start_matches(['m', 'M'])
        .trim()
        .to_ascii_uppercase()
}

fn sysinfo_value(text: &str, key: &str) -> Option<String> {
    text.lines()
        .find(|line| {
            line.trim_start()
                .to_ascii_lowercase()
                .starts_with(&format!("{}:", key.to_ascii_lowercase()))
        })
        .and_then(|line| line.split_once(':'))
        .map(|(_, value)| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// Занятость процесса по имени (`tasklist`), как в Python-версии.
fn running_process(names: &[&str]) -> Result<Option<String>, String> {
    let output = env::command("tasklist")
        .arg("/FO")
        .arg("CSV")
        .arg("/NH")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let output = match output {
        Ok(output) => output,
        Err(_) => return Ok(None),
    };
    if !output.status.success() {
        return Err("Не удалось проверить запущенные процессы iTunes".to_string());
    }
    let text = String::from_utf8_lossy(&output.stdout).to_ascii_lowercase();
    Ok(names
        .iter()
        .find(|name| text.contains(&format!("\"{name}\"")))
        .map(|name| name.to_string()))
}

fn media_info(path: &Path) -> (u32, u32, u32) {
    let Some(tagged) = read_from_path(path).ok() else {
        return (0, 0, 0);
    };
    let properties = tagged.properties();
    let duration_ms = properties.duration().as_millis() as u32;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let bitrate = properties.audio_bitrate().unwrap_or(0).saturating_mul(1000);
    let sample_rate = properties
        .sample_rate()
        .filter(|rate| *rate > 0)
        .unwrap_or(0);
    (duration_ms, bitrate, sample_rate)
}

#[cfg(windows)]
fn drive_type(root: &Path) -> Option<u32> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = root
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe extern "system" {
        fn GetDriveTypeW(root: *const u16) -> u32;
    }
    let kind = unsafe { GetDriveTypeW(wide.as_ptr()) };
    (kind != 0).then_some(kind)
}

#[cfg(not(windows))]
fn drive_type(_root: &Path) -> Option<u32> {
    None
}

#[cfg(windows)]
fn free_space(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut free = 0u64;
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(
            directory: *const u16,
            free_bytes: *mut u64,
            total_bytes: *mut u64,
            total_free_bytes: *mut u64,
        ) -> i32;
    }
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(free)
}

#[cfg(not(windows))]
fn free_space(_path: &Path) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nano2_sysinfo(root: &Path) {
        std::fs::create_dir_all(root.join("iPod_Control/Device")).unwrap();
        std::fs::write(
            root.join("iPod_Control/Device/SysInfo"),
            "Model: iPod nano\nModelNumStr: xA477\n",
        )
        .unwrap();
    }

    fn fake_ipod(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("mt_transfer_{}_{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("iPod_Control/iTunes")).unwrap();
        std::fs::create_dir_all(root.join("iPod_Control/Music/F00")).unwrap();
        std::fs::create_dir_all(root.join("iPod_Control/Artwork")).unwrap();
        nano2_sysinfo(&root);
        root
    }

    #[test]
    fn ipod_root_requires_database_and_music() {
        let root = fake_ipod("root");
        assert!(!is_ipod_root(&root), "без iTunesDB не том");
        std::fs::write(root.join("iPod_Control/iTunes/iTunesDB"), b"x").unwrap();
        assert!(is_ipod_root(&root));
    }

    #[test]
    fn detects_nano2_and_refuses_sqlite() {
        let root = fake_ipod("model");
        let device = describe(&root);
        assert_eq!(device.generation, Generation::Nano2, "{:?}", device);
        assert_eq!(device.model_number, "A477");
        assert_eq!(device.root, root);
        assert!(device.free > 0, "свободное место читается");
        assert!(device.artwork);
        assert!(check_model(&device, false, false).is_ok());

        std::fs::write(
            root.join("iPod_Control/iTunes/iTunesDB"),
            b"SQLite format 3\0rest",
        )
        .unwrap();
        let device = describe(&root);
        assert!(device.sqlite);
        assert_eq!(device.generation, Generation::Nano2);
        assert!(check_model(&device, true, true).is_err());
    }

    #[test]
    fn detects_classic_shuffle_and_serial_fallback() {
        let classic = fake_ipod("classic");
        std::fs::write(
            classic.join("iPod_Control/Device/SysInfo"),
            "Model: iPod\nModelNumStr: xB029\n",
        )
        .unwrap();
        let device = describe(&classic);
        assert_eq!(device.generation, Generation::Classic1);
        assert_eq!(device.model, "iPod Classic 1st Gen (6G) (80GB)");
        assert!(device.artwork);
        assert!(check_model(&device, false, false).is_err());
        assert!(
            check_model(&device, false, true)
                .unwrap()
                .contains("подписью")
        );

        let shuffle = fake_ipod("shuffle");
        std::fs::write(
            shuffle.join("iPod_Control/Device/SysInfo"),
            "Model: iPod shuffle\nModelNumStr: xA953\n",
        )
        .unwrap();
        std::fs::write(shuffle.join("iPod_Control/iTunes/iTunesSD"), b"shuffle").unwrap();
        let device = describe(&shuffle);
        assert_eq!(device.generation, Generation::Shuffle2);
        assert!(device.shuffle);
        assert!(check_model(&device, true, true).is_err());

        let serial = fake_ipod("serial");
        std::fs::write(
            serial.join("iPod_Control/Device/SysInfo"),
            "Model: iPod\nModelNumStr: xZZZZ\n",
        )
        .unwrap();
        std::fs::write(
            serial.join("iPod_Control/Device/SysInfoExtended"),
            b"<?xml version=\"1.0\"?><plist><dict><key>SerialNumber</key><string>1ABCY5N</string></dict></plist>",
        )
        .unwrap();
        let device = describe(&serial);
        assert_eq!(device.generation, Generation::Classic1);
        assert_eq!(device.model_number, "B029");
    }

    #[test]
    fn unknown_model_needs_confirmation() {
        let root = fake_ipod("unknown");
        std::fs::remove_file(root.join("iPod_Control/Device/SysInfo")).unwrap();
        let device = describe(&root);
        assert_eq!(device.generation, Generation::Unknown);
        assert!(check_model(&device, false, true).is_err());
        assert!(check_model(&device, true, false).is_ok());
    }

    #[test]
    #[ignore]
    fn describes_connected_ipod_via_usb_fallback() {
        let Some(root) = std::env::var_os("MUSICTOOLS_IPOD_ROOT") else {
            return;
        };
        let device = describe(Path::new(&root));
        assert_ne!(device.generation, Generation::Unknown, "{device:?}");
        println!("{device:?}");
    }

    #[test]
    fn ipod_path_is_mapped_inside_root() {
        let root = Path::new("C:/ipod");
        let path = ipod_path_to_os(root, ":iPod_Control:Music:F03:x.m4a");
        assert_eq!(path, root.join("iPod_Control/Music/F03/x.m4a"));
    }

    #[test]
    fn collects_audio_files_by_extension() {
        let root = std::env::temp_dir().join(format!("mt_collect_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("a.mp3"), b"x").unwrap();
        std::fs::write(root.join("sub/b.FLAC"), b"x").unwrap();
        std::fs::write(root.join("c.txt"), b"x").unwrap();
        let files = collect_audio(&root);
        assert_eq!(files.len(), 2, "{files:?}");
    }

    /// Полная передача в копию iPod: дубль в выбранном списке, конвертация и повторный
    /// прогон без изменений. Результат проверяется через pygpod отдельно.
    #[test]
    #[ignore]
    fn transfers_into_ipod_copy() {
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
        std::fs::create_dir_all(root.join("iPod_Control/Music")).unwrap();
        std::fs::create_dir_all(root.join("iPod_Control/Artwork")).unwrap();
        nano2_sysinfo(&root);
        std::fs::copy(&db_path, root.join("iPod_Control/iTunes/iTunesDB")).unwrap();
        let art_dir = PathBuf::from(art_dir);
        for entry in std::fs::read_dir(&art_dir).unwrap().flatten() {
            if entry.path().is_file() {
                std::fs::copy(
                    entry.path(),
                    root.join("iPod_Control/Artwork").join(entry.file_name()),
                )
                .unwrap();
            }
        }
        let artwork_database = if art_dir.join("ArtworkDB").is_file() {
            art_dir.join("ArtworkDB")
        } else {
            art_dir.parent().unwrap().join("ArtworkDB")
        };
        std::fs::copy(
            &artwork_database,
            root.join("iPod_Control/Artwork/ArtworkDB"),
        )
        .unwrap();

        let sources = out.join("sources");
        let _ = std::fs::remove_dir_all(&sources);
        std::fs::create_dir_all(&sources).unwrap();
        let source = sources.join("track.m4a");
        let ffmpeg = env::which("ffmpeg").expect("ffmpeg есть");
        // обложка, чтобы проверить и путь ArtworkDB
        let cover = sources.join("cover.png");
        let mut image = image::RgbImage::new(300, 300);
        for (x, y, pixel) in image.enumerate_pixels_mut() {
            *pixel = image::Rgb([(x % 256) as u8, (y % 256) as u8, 200]);
        }
        image.save(&cover).unwrap();
        let status = env::command(ffmpeg)
            .args([
                "-y",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=2",
                "-i",
            ])
            .arg(&cover)
            .args([
                "-map",
                "0:a",
                "-map",
                "1:v",
                "-metadata",
                "title=Передача MusicTools",
                "-metadata",
                "artist=MusicTools",
                "-metadata",
                "album=Проверка передачи",
                "-c:a",
                "aac",
                "-b:a",
                "128k",
                "-c:v",
                "mjpeg",
                "-disposition:v",
                "attached_pic",
            ])
            .arg(&source)
            .status()
            .expect("ffmpeg запущен");
        assert!(status.success(), "тестовый m4a создан");
        let duplicate = sources.join("copy.m4a");
        std::fs::copy(&source, &duplicate).unwrap();
        let flac = sources.join("track.flac");
        let status = env::command(env::which("ffmpeg").unwrap())
            .args([
                "-y",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=660:duration=2",
                "-metadata",
                "title=FLAC MusicTools",
                "-metadata",
                "artist=MusicTools",
                "-metadata",
                "album=Проверка передачи",
            ])
            .arg(&flac)
            .status()
            .expect("ffmpeg запущен");
        assert!(status.success(), "тестовый flac создан");

        let options = Options {
            with_artwork: true,
            playlist: "MusicTools".to_string(),
            assume_nano2g: false,
            allow_other: false,
        };
        let mut notes = Vec::new();
        let outcome = transfer(
            Some(&root),
            &[source.clone(), duplicate.clone(), flac.clone()],
            &options,
            &mut |line| notes.push(line.to_string()),
        )
        .expect("передача прошла");
        assert_eq!(outcome.added, 2, "два разных файла: {notes:#?}");
        assert_eq!(outcome.already, 0);
        assert!(outcome.backup.is_some());

        let mut second = Vec::new();
        let again = transfer(
            Some(&root),
            &[source, duplicate, flac],
            &options,
            &mut |line| second.push(line.to_string()),
        )
        .expect("повторная передача прошла");
        assert_eq!(again.added, 0, "повтор ничего не добавляет: {second:#?}");
        // все три исходника уже на iPod (дубль тоже нашёлся по SHA-256)
        assert_eq!(again.already, 3);
        println!(
            "передача: {} добавлено, всего {} → {}",
            outcome.added,
            outcome.total,
            root.display()
        );
    }

    #[test]
    fn media_info_reads_real_sample_rate() {
        let dir = std::env::temp_dir().join(format!("mt_sample_rate_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let Some(ffmpeg) = env::which("ffmpeg") else {
            eprintln!("ffmpeg не найден — тест пропущен");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        };
        let path = dir.join("48k.m4a");
        let status = env::command(ffmpeg)
            .args([
                "-y",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=1",
                "-ar",
                "48000",
                "-c:a",
                "aac",
            ])
            .arg(&path)
            .status()
            .expect("ffmpeg запущен");
        assert!(status.success(), "тестовый m4a создан");
        let (_, _, sample_rate) = media_info(&path);
        assert_eq!(sample_rate, 48000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rollback_restores_database_and_removes_copied_files() {
        let root = std::env::temp_dir().join(format!("mt_rollback_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("iPod_Control/iTunes")).unwrap();
        std::fs::create_dir_all(root.join("iPod_Control/Music/F00")).unwrap();
        let database = root.join("iPod_Control/iTunes/iTunesDB");
        std::fs::write(&database, b"original database").unwrap();
        let copied = root.join("iPod_Control/Music/F00/NEW.m4a");
        std::fs::write(&copied, b"new track").unwrap();
        let backup = txn::backup_databases(&root).unwrap();

        std::fs::write(&database, b"corrupted database").unwrap();
        rollback_transfer(&backup, &root, std::slice::from_ref(&copied)).unwrap();

        assert_eq!(std::fs::read(&database).unwrap(), b"original database");
        assert!(!copied.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn free_space_failure_is_not_infinite() {
        let missing =
            std::env::temp_dir().join(format!("mt_missing_volume_{}", std::process::id()));
        assert!(free_space(&missing).is_none());
    }

    #[test]
    fn meta_from_filename_when_tags_are_missing() {
        let root = std::env::temp_dir().join(format!("mt_meta_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("Artist - Title.mp3");
        std::fs::write(&path, b"not real audio").unwrap();
        let meta = read_meta(&path);
        assert_eq!(meta.title, "Title");
        assert_eq!(meta.artist, "Artist");
    }
}
