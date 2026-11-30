//! Обновление внешних инструментов без пересборки приложения.
//!
//! В Rust-версии инструменты являются исполняемыми файлами, поэтому yt-dlp
//! устанавливается как официальный `yt-dlp.exe`, а не как Python-wheel.
//! Все загрузки идут по фиксированным HTTPS-адресам. Файлы сначала попадают в
//! временную папку рядом с `tools/bin`; только после проверки загрузки и
//! распаковки они заменяют старые инструменты.

use std::fs::{self, File};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;
use ureq::Agent;

use crate::env;
use crate::i18n::Lang;

const USER_AGENT: &str = "MusicTools tool updater";
const YTDLP_LATEST_URL: &str = "https://api.github.com/repos/yt-dlp/yt-dlp/releases/latest";
const YTDLP_DOWNLOAD_URL: &str =
    "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe";
const FFMPEG_VERSION_URL: &str = "https://www.gyan.dev/ffmpeg/builds/release-version";
const FFMPEG_DOWNLOAD_URL: &str =
    "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip";

const DOWNLOAD_CHUNK: usize = 256 * 1024;
const MIN_DOWNLOAD_BYTES: u64 = 4096;
const MAX_YTDLP_BYTES: u64 = 128 * 1024 * 1024;
const MAX_FFMPEG_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_JSON_BYTES: u64 = 1024 * 1024;
const MAX_VERSION_BYTES: u64 = 64 * 1024;
const VERSION_COMMAND_TIMEOUT: Duration = Duration::from_secs(12);

// Пути к архиву и каталогу не подставляются в текст PowerShell-команды.
// Они передаются дочернему процессу через переменные окружения.
const POWERSHELL_EXTRACT: &str = "$ErrorActionPreference = 'Stop'; Expand-Archive -LiteralPath $env:MUSICTOOLS_UPDATE_ARCHIVE -DestinationPath $env:MUSICTOOLS_UPDATE_DESTINATION -Force";
const ARCHIVE_ENV: &str = "MUSICTOOLS_UPDATE_ARCHIVE";
const DESTINATION_ENV: &str = "MUSICTOOLS_UPDATE_DESTINATION";

/// Проверить обновления и установить недостающие или устаревшие инструменты.
///
/// Ошибка одного инструмента не мешает проверить/установить другой. Если хотя бы
/// одна операция не удалась, возвращается сводная ошибка; уже установленные
/// инструменты при этом остаются на месте.
pub fn update_all<F>(lang: Lang, mut log: F) -> Result<(), String>
where
    F: FnMut(String),
{
    let agent = tool_agent();
    let bin = env::app_dir().join("tools").join("bin");
    let mut errors = Vec::new();
    let mut installed_any = false;

    log(text(
        lang,
        "Проверяю обновления инструментов…",
        "Checking for tool updates…",
    ));

    match update_ytdlp(&agent, &bin, lang, &mut log) {
        Ok(Some(_)) => installed_any = true,
        Ok(None) => {}
        Err(ex) => errors.push(format!("yt-dlp: {ex}")),
    }
    match update_ffmpeg(&agent, &bin, lang, &mut log) {
        Ok(Some(_)) => installed_any = true,
        Ok(None) => {}
        Err(ex) => errors.push(format!("ffmpeg/ffprobe: {ex}")),
    }

    // env::setup() добавляет tools/bin в PATH только при запуске. Не меняем
    // process-wide PATH из фонового потока: после создания каталога нужен
    // перезапуск, если он ещё не был в PATH.
    if installed_any && !path_contains(&bin) {
        log(text(
            lang,
            "Перезапустите программу, чтобы новые инструменты появились в PATH.",
            "Restart the program so the new tools appear in PATH.",
        ));
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "{}:\n{}",
            text(
                lang,
                "Обновление завершено с ошибками",
                "Update completed with errors",
            ),
            errors.join("\n")
        ))
    }
}

/// Вернуть описания доступных обновлений без загрузки файлов.
///
/// Элементы имеют вид `yt-dlp 2025.1.1 → 2025.2.2` или
/// `ffmpeg 7.1 → 8.0`; `-` вместо старой версии означает, что инструмент
/// отсутствует. Ошибка любой проверки приводит к `Err`, а не к частичному
/// списку, который можно было бы принять за полный.
pub fn available_updates<F>(lang: Lang, mut log: F) -> Result<Vec<String>, String>
where
    F: FnMut(String),
{
    let agent = tool_agent();
    let bin = env::app_dir().join("tools").join("bin");
    let mut updates = Vec::new();
    let mut errors = Vec::new();

    log(text(
        lang,
        "Проверяю обновления инструментов…",
        "Checking for tool updates…",
    ));

    match available_ytdlp(&agent, &bin, lang, &mut log) {
        Ok(Some(update)) => updates.push(update),
        Ok(None) => {}
        Err(ex) => errors.push(format!("yt-dlp: {ex}")),
    }
    match available_ffmpeg(&agent, &bin, lang, &mut log) {
        Ok(Some(update)) => updates.push(update),
        Ok(None) => {}
        Err(ex) => errors.push(format!("ffmpeg/ffprobe: {ex}")),
    }

    if errors.is_empty() {
        Ok(updates)
    } else {
        Err(format!(
            "{}:\n{}",
            text(
                lang,
                "Не удалось проверить обновления",
                "Could not check for updates",
            ),
            errors.join("\n")
        ))
    }
}

fn available_ytdlp<F>(
    agent: &Agent,
    bin: &Path,
    lang: Lang,
    log: &mut F,
) -> Result<Option<String>, String>
where
    F: FnMut(String),
{
    let latest = latest_ytdlp(agent)?;
    let installed = installed_version("yt-dlp", bin);
    if !needs_update(&latest, installed.as_deref()) {
        let version = installed.as_deref().unwrap_or("-");
        log(text(
            lang,
            &format!("yt-dlp {version} — уже последний"),
            &format!("yt-dlp {version} is up to date"),
        ));
        return Ok(None);
    }

    let update = update_description("yt-dlp", installed.as_deref(), &latest);
    log(text(
        lang,
        &format!("Доступно обновление: {update}"),
        &format!("Update available: {update}"),
    ));
    Ok(Some(update))
}

fn available_ffmpeg<F>(
    agent: &Agent,
    bin: &Path,
    lang: Lang,
    log: &mut F,
) -> Result<Option<String>, String>
where
    F: FnMut(String),
{
    let latest = latest_ffmpeg(agent)?;
    let ffmpeg = installed_version("ffmpeg", bin);
    let ffprobe = installed_version("ffprobe", bin);
    if !needs_update(&latest, ffmpeg.as_deref()) && ffprobe.is_some() {
        let version = ffmpeg.as_deref().unwrap_or("-");
        log(text(
            lang,
            &format!("ffmpeg {version} — уже последний"),
            &format!("ffmpeg {version} is up to date"),
        ));
        return Ok(None);
    }

    let update = update_description("ffmpeg", ffmpeg.as_deref(), &latest);
    log(text(
        lang,
        &format!("Доступно обновление: {update} (ffmpeg и ffprobe)"),
        &format!("Update available: {update} (ffmpeg and ffprobe)"),
    ));
    Ok(Some(update))
}

fn update_ytdlp<F>(
    agent: &Agent,
    bin: &Path,
    lang: Lang,
    log: &mut F,
) -> Result<Option<String>, String>
where
    F: FnMut(String),
{
    let latest = latest_ytdlp(agent)?;
    let installed = installed_version("yt-dlp", bin);
    if !needs_update(&latest, installed.as_deref()) {
        let version = installed.as_deref().unwrap_or("-");
        log(text(
            lang,
            &format!("yt-dlp {version} — уже последний"),
            &format!("yt-dlp {version} is up to date"),
        ));
        return Ok(None);
    }

    log(download_message(
        lang,
        "yt-dlp",
        installed.as_deref(),
        &latest,
    ));
    let staging = TempDir::new_in(&tools_dir(bin), "musictools_ytdlp")?;
    let executable = staging.path.join("yt-dlp.exe");
    download(
        agent,
        YTDLP_DOWNLOAD_URL,
        &executable,
        "yt-dlp",
        MAX_YTDLP_BYTES,
        lang,
        log,
    )?;
    validate_payload(&executable, PayloadKind::Executable)?;
    replace_staged(&staging.path, bin, &["yt-dlp.exe"])?;

    log(text(
        lang,
        &format!("yt-dlp обновлён до {latest} (tools/bin)"),
        &format!("yt-dlp updated to {latest} (tools/bin)"),
    ));
    Ok(Some(update_description(
        "yt-dlp",
        installed.as_deref(),
        &latest,
    )))
}

fn update_ffmpeg<F>(
    agent: &Agent,
    bin: &Path,
    lang: Lang,
    log: &mut F,
) -> Result<Option<String>, String>
where
    F: FnMut(String),
{
    let latest = latest_ffmpeg(agent)?;
    let ffmpeg = installed_version("ffmpeg", bin);
    let ffprobe = installed_version("ffprobe", bin);
    if !needs_update(&latest, ffmpeg.as_deref()) && ffprobe.is_some() {
        let version = ffmpeg.as_deref().unwrap_or("-");
        log(text(
            lang,
            &format!("ffmpeg {version} — уже последний"),
            &format!("ffmpeg {version} is up to date"),
        ));
        return Ok(None);
    }

    log(download_message(lang, "ffmpeg", ffmpeg.as_deref(), &latest));
    let staging = TempDir::new_in(&tools_dir(bin), "musictools_ffmpeg")?;
    let archive = staging.path.join("ffmpeg.zip");
    download(
        agent,
        FFMPEG_DOWNLOAD_URL,
        &archive,
        "ffmpeg",
        MAX_FFMPEG_BYTES,
        lang,
        log,
    )?;
    validate_payload(&archive, PayloadKind::Zip)?;

    let unpacked = staging.path.join("unpacked");
    fs::create_dir(&unpacked).map_err(|ex| format!("cannot create extraction directory: {ex}"))?;
    expand_archive(&archive, &unpacked)?;

    // Сначала находим и проверяем оба файла. Ни один из них не попадёт в bin,
    // если архив неполон или содержит неисполняемые данные.
    let sources = [
        find_archive_binary(&unpacked, "ffmpeg.exe")?,
        find_archive_binary(&unpacked, "ffprobe.exe")?,
    ];
    for (name, source) in ["ffmpeg.exe", "ffprobe.exe"].iter().zip(&sources) {
        validate_payload(source, PayloadKind::Executable)
            .map_err(|ex| format!("bin/{name}: {ex}"))?;
    }
    for (name, source) in ["ffmpeg.exe", "ffprobe.exe"].iter().zip(&sources) {
        fs::rename(source, staging.path.join(name))
            .map_err(|ex| format!("cannot stage bin/{name}: {ex}"))?;
    }

    replace_staged(&staging.path, bin, &["ffmpeg.exe", "ffprobe.exe"])?;
    log(text(
        lang,
        &format!("ffmpeg/ffprobe обновлены до {latest} (tools/bin)"),
        &format!("ffmpeg/ffprobe updated to {latest} (tools/bin)"),
    ));
    Ok(Some(update_description(
        "ffmpeg",
        ffmpeg.as_deref(),
        &latest,
    )))
}

fn tool_agent() -> Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(30))
        .timeout_read(Duration::from_secs(60))
        .timeout_write(Duration::from_secs(30))
        .user_agent(USER_AGENT)
        .build()
}

fn get(agent: &Agent, url: &str) -> Result<ureq::Response, String> {
    debug_assert!(url.starts_with("https://"));
    let response = agent.get(url).call().map_err(|ex| ex.to_string())?;
    if !response.get_url().starts_with("https://") {
        return Err("server redirected the request to a non-HTTPS URL".to_string());
    }
    Ok(response)
}

fn read_limited(response: ureq::Response, limit: u64) -> Result<Vec<u8>, String> {
    let mut data = Vec::new();
    response
        .into_reader()
        .take(limit + 1)
        .read_to_end(&mut data)
        .map_err(|ex| ex.to_string())?;
    if data.len() as u64 > limit {
        return Err(format!("response exceeds the {limit}-byte limit"));
    }
    Ok(data)
}

fn latest_ytdlp(agent: &Agent) -> Result<String, String> {
    let data = read_limited(get(agent, YTDLP_LATEST_URL)?, MAX_JSON_BYTES)?;
    let json: Value = serde_json::from_slice(&data).map_err(|ex| format!("invalid JSON: {ex}"))?;
    ytdlp_version_from_json(&json)
}

fn ytdlp_version_from_json(json: &Value) -> Result<String, String> {
    let raw = json
        .get("tag_name")
        .and_then(Value::as_str)
        .ok_or_else(|| "release JSON has no tag_name".to_string())?
        .trim();
    let version = raw.strip_prefix('v').unwrap_or(raw).trim();
    if version.is_empty() || version_numbers(version).is_none() {
        return Err("release JSON has an invalid yt-dlp version".to_string());
    }
    Ok(version.to_string())
}

fn latest_ffmpeg(agent: &Agent) -> Result<String, String> {
    let data = read_limited(get(agent, FFMPEG_VERSION_URL)?, MAX_VERSION_BYTES)?;
    ffmpeg_version_from_text(&String::from_utf8_lossy(&data))
}

fn ffmpeg_version_from_text(response: &str) -> Result<String, String> {
    let version = response
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .ok_or_else(|| "empty ffmpeg version response".to_string())?;
    if version_numbers(version).is_none() {
        return Err("invalid ffmpeg version response".to_string());
    }
    Ok(version.to_string())
}

fn installed_version(name: &str, bin: &Path) -> Option<String> {
    let local = bin.join(format!("{name}.exe"));
    let executable = if local.is_file() {
        local
    } else {
        env::which(name)?
    };
    let argument = if name == "yt-dlp" {
        "--version"
    } else {
        "-version"
    };
    let output = version_command_output(&executable, argument)?;
    if !output.status.success() {
        return None;
    }

    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    let mut words = text.split_whitespace();
    let token = if name == "yt-dlp" {
        words.next()?
    } else {
        words
            .skip_while(|word| !word.eq_ignore_ascii_case("version"))
            .nth(1)?
    }
    .trim_end_matches(',');
    version_numbers(token)?;
    Some(token.to_string())
}

fn version_command_output(executable: &Path, argument: &str) -> Option<std::process::Output> {
    let mut child = env::command(executable)
        .arg(argument)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + VERSION_COMMAND_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return child.wait_with_output().ok(),
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => return None,
        }
    }
}

fn download<F>(
    agent: &Agent,
    url: &str,
    destination: &Path,
    label: &str,
    max_bytes: u64,
    lang: Lang,
    log: &mut F,
) -> Result<(), String>
where
    F: FnMut(String),
{
    let response = get(agent, url)?;
    let total = response
        .header("Content-Length")
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    if total > max_bytes {
        return Err(format!("download exceeds the {max_bytes}-byte limit"));
    }

    let file = File::create(destination).map_err(|ex| {
        format!(
            "cannot create temporary file {}: {ex}",
            destination.display()
        )
    })?;
    let mut writer = BufWriter::new(file);
    let mut reader = response.into_reader();
    let mut buffer = [0u8; DOWNLOAD_CHUNK];
    let mut done = 0u64;
    let mut last_percent = -10i32;

    loop {
        let count = reader.read(&mut buffer).map_err(|ex| ex.to_string())?;
        if count == 0 {
            break;
        }
        done += count as u64;
        if done > max_bytes {
            return Err(format!("download exceeds the {max_bytes}-byte limit"));
        }
        writer
            .write_all(&buffer[..count])
            .map_err(|ex| ex.to_string())?;

        if total != 0 {
            let percent = ((done as u128 * 100) / total as u128).min(100) as i32;
            if percent >= last_percent + 10 || percent == 100 {
                last_percent = percent;
                log(if lang.is_ru() {
                    format!("{label}: скачано {percent}%")
                } else {
                    format!("{label}: downloaded {percent}%")
                });
            }
        }
    }

    writer.flush().map_err(|ex| ex.to_string())?;
    writer.get_ref().sync_all().map_err(|ex| ex.to_string())?;
    drop(writer);

    if done < MIN_DOWNLOAD_BYTES {
        return Err("downloaded an empty or truncated file".to_string());
    }
    if total != 0 && done != total {
        return Err(format!(
            "incomplete download: expected {total} bytes, got {done}"
        ));
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum PayloadKind {
    Executable,
    Zip,
}

fn validate_payload(path: &Path, kind: PayloadKind) -> Result<(), String> {
    let metadata =
        fs::metadata(path).map_err(|ex| format!("cannot inspect {}: {ex}", path.display()))?;
    if !metadata.is_file() || metadata.len() < MIN_DOWNLOAD_BYTES {
        return Err("file is empty or truncated".to_string());
    }
    let mut header = [0u8; 4];
    let mut file = File::open(path).map_err(|ex| ex.to_string())?;
    file.read_exact(&mut header).map_err(|ex| ex.to_string())?;
    if !valid_magic(kind, &header) {
        return Err(match kind {
            PayloadKind::Executable => "downloaded file is not a Windows executable",
            PayloadKind::Zip => "downloaded file is not a ZIP archive",
        }
        .to_string());
    }
    Ok(())
}

fn valid_magic(kind: PayloadKind, header: &[u8]) -> bool {
    match kind {
        PayloadKind::Executable => header.starts_with(b"MZ"),
        PayloadKind::Zip => header.starts_with(b"PK\x03\x04"),
    }
}

fn expand_archive(archive: &Path, destination: &Path) -> Result<(), String> {
    let output = env::command("powershell.exe")
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            POWERSHELL_EXTRACT,
        ])
        .env(ARCHIVE_ENV, archive)
        .env(DESTINATION_ENV, destination)
        .output()
        .map_err(|ex| format!("cannot run PowerShell Expand-Archive: {ex}"))?;
    if output.status.success() {
        return Ok(());
    }

    let mut detail = String::from_utf8_lossy(&output.stderr).into_owned();
    detail.push_str(&String::from_utf8_lossy(&output.stdout));
    let detail = detail.trim();
    if detail.is_empty() {
        Err("PowerShell Expand-Archive failed".to_string())
    } else {
        Err(format!(
            "PowerShell Expand-Archive failed: {}",
            detail.chars().take(2000).collect::<String>()
        ))
    }
}

fn find_archive_binary(root: &Path, name: &str) -> Result<PathBuf, String> {
    let mut matches = Vec::new();
    collect_archive_binaries(root, name, &mut matches)?;
    matches.sort();
    match matches.len() {
        1 => Ok(matches.remove(0)),
        0 => Err(format!("archive does not contain bin/{name}")),
        count => Err(format!("archive contains {count} copies of bin/{name}")),
    }
}

fn collect_archive_binaries(
    root: &Path,
    name: &str,
    matches: &mut Vec<PathBuf>,
) -> Result<(), String> {
    for entry in
        fs::read_dir(root).map_err(|ex| format!("cannot inspect extracted archive: {ex}"))?
    {
        let entry = entry.map_err(|ex| ex.to_string())?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|ex| ex.to_string())?;
        if kind.is_dir() {
            collect_archive_binaries(&path, name, matches)?;
        } else if kind.is_file() && archive_binary_name(&path.to_string_lossy()) == Some(name) {
            matches.push(path);
        }
    }
    Ok(())
}

fn archive_binary_name(path: &str) -> Option<&'static str> {
    let normalized = path.replace('\\', "/");
    let mut parts = normalized.split('/').filter(|part| !part.is_empty());
    let file = parts.next_back()?;
    let parent = parts.next_back()?;
    if !parent.eq_ignore_ascii_case("bin") {
        return None;
    }
    if file.eq_ignore_ascii_case("ffmpeg.exe") {
        Some("ffmpeg.exe")
    } else if file.eq_ignore_ascii_case("ffprobe.exe") {
        Some("ffprobe.exe")
    } else {
        None
    }
}

/// Заменить подготовленные файлы, сохраняя возможность отката при ошибке.
/// Временный каталог находится на том же диске, что и `bin`, поэтому rename
/// не зависит от того, где Windows хранит системный TEMP.
fn replace_staged(staging: &Path, bin: &Path, names: &[&str]) -> Result<(), String> {
    // Сначала проверяем всё, что может быть проверено без изменения старых
    // файлов. Это также исключает частичный откат из-за отсутствующего source.
    for name in names {
        let source = staging.join(name);
        let metadata =
            fs::metadata(&source).map_err(|ex| format!("cannot inspect staged {name}: {ex}"))?;
        if !metadata.is_file() {
            return Err(format!("staged {name} is not a regular file"));
        }
        let target = bin.join(name);
        match fs::symlink_metadata(&target) {
            Ok(metadata) if metadata.is_file() || metadata.file_type().is_symlink() => {}
            Ok(_) => return Err(format!("{} is not a regular file", target.display())),
            Err(ex) if ex.kind() == std::io::ErrorKind::NotFound => {}
            Err(ex) => return Err(format!("cannot inspect {}: {ex}", target.display())),
        }
    }

    fs::create_dir_all(bin).map_err(|ex| format!("cannot create {}: {ex}", bin.display()))?;
    let mut backups: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut installed: Vec<PathBuf> = Vec::new();

    for name in names {
        let target = bin.join(name);
        if fs::symlink_metadata(&target).is_ok() {
            let backup = bin.join(format!(".{name}.{}.old", unique_suffix()));
            if let Err(ex) = fs::rename(&target, &backup) {
                let error = format!("cannot back up {}: {ex}", target.display());
                return Err(with_rollback(error, &backups, &installed));
            }
            backups.push((target, backup));
        }
    }

    for name in names {
        let target = bin.join(name);
        if let Err(ex) = fs::rename(staging.join(name), &target) {
            let error = format!("cannot install {}: {ex}", target.display());
            return Err(with_rollback(error, &backups, &installed));
        }
        installed.push(target);
    }

    for (_, backup) in &backups {
        let _ = fs::remove_file(backup);
    }
    Ok(())
}

fn with_rollback(error: String, backups: &[(PathBuf, PathBuf)], installed: &[PathBuf]) -> String {
    match rollback(backups, installed) {
        Ok(()) => error,
        Err(rollback_error) => format!("{error}\nrollback failed: {rollback_error}"),
    }
}

fn rollback(backups: &[(PathBuf, PathBuf)], installed: &[PathBuf]) -> Result<(), String> {
    let mut errors = Vec::new();
    for target in installed {
        match fs::symlink_metadata(target) {
            Ok(metadata) if metadata.is_file() || metadata.file_type().is_symlink() => {
                if let Err(ex) = fs::remove_file(target) {
                    errors.push(format!("cannot remove {}: {ex}", target.display()));
                }
            }
            Ok(_) => errors.push(format!("refusing to remove non-file {}", target.display())),
            Err(ex) if ex.kind() == std::io::ErrorKind::NotFound => {}
            Err(ex) => errors.push(format!("cannot inspect {}: {ex}", target.display())),
        }
    }
    for (target, backup) in backups.iter().rev() {
        if let Err(ex) = fs::rename(backup, target) {
            errors.push(format!(
                "cannot restore {} from {}: {ex}",
                target.display(),
                backup.display()
            ));
        }
    }
    if errors.is_empty() {
        for (_, backup) in backups {
            let _ = fs::remove_file(backup);
        }
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

fn tools_dir(bin: &Path) -> PathBuf {
    bin.parent().unwrap_or(Path::new(".")).to_path_buf()
}

fn path_contains(path: &Path) -> bool {
    std::env::var_os("PATH")
        .map(|value| std::env::split_paths(&value).any(|entry| entry == path))
        .unwrap_or(false)
}

fn needs_update(latest: &str, installed: Option<&str>) -> bool {
    match installed {
        Some(version) => version_numbers(version).is_none() || is_newer(latest, version),
        None => true,
    }
}

fn is_newer(latest: &str, installed: &str) -> bool {
    match (version_numbers(latest), version_numbers(installed)) {
        (Some(new), Some(old)) => new > old,
        _ => false,
    }
}

/// Повторяет правило Python-версии: первые четыре группы цифр, лексикографическое
/// сравнение. Нечисловые версии не считаются более новыми.
fn version_numbers(version: &str) -> Option<Vec<u64>> {
    let mut numbers = Vec::new();
    let mut digits = String::new();
    for ch in version.chars() {
        if ch.is_ascii_digit() {
            digits.push(ch);
            continue;
        }
        if !digits.is_empty() {
            numbers.push(digits.parse::<u64>().ok()?);
            digits.clear();
            if numbers.len() == 4 {
                return Some(numbers);
            }
        }
    }
    if !digits.is_empty() {
        numbers.push(digits.parse::<u64>().ok()?);
    }
    if numbers.is_empty() {
        None
    } else {
        Some(numbers)
    }
}

fn update_description(name: &str, installed: Option<&str>, latest: &str) -> String {
    format!("{name} {} → {latest}", installed.unwrap_or("-"))
}

fn download_message(lang: Lang, name: &str, installed: Option<&str>, latest: &str) -> String {
    if lang.is_ru() {
        match installed {
            Some(old) => format!("Скачиваю {name} {old} → {latest}…"),
            None => format!("Скачиваю {name} {latest}…"),
        }
    } else {
        match installed {
            Some(old) => format!("Downloading {name} {old} → {latest}…"),
            None => format!("Downloading {name} {latest}…"),
        }
    }
}

fn text<'a>(lang: Lang, ru: &'a str, en: &'a str) -> String {
    if lang.is_ru() { ru } else { en }.to_string()
}

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new_in(parent: &Path, prefix: &str) -> Result<Self, String> {
        fs::create_dir_all(parent)
            .map_err(|ex| format!("cannot create {}: {ex}", parent.display()))?;
        for _ in 0..100 {
            let path = parent.join(format!("{prefix}_{}", unique_suffix()));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self { path }),
                Err(ex) if ex.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(ex) => {
                    return Err(format!(
                        "cannot create temporary directory {}: {ex}",
                        path.display()
                    ));
                }
            }
        }
        Err("cannot allocate a unique temporary directory".to_string())
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn unique_suffix() -> String {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "{}_{timestamp}_{}",
        std::process::id(),
        NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_the_first_four_numeric_components() {
        assert!(is_newer("2026.1.2", "2025.12.31"));
        assert!(is_newer("8.0", "7.1.1-full_build"));
        assert!(!is_newer("7.1", "7.1.0"));
        assert!(!is_newer("1.2.3.4.5", "1.2.3.4"));
        assert!(!is_newer("not a version", "1.2.3"));
        assert!(!is_newer("1.2.3", "not a version"));
    }

    #[test]
    fn missing_or_unreadable_tools_are_installable() {
        assert!(needs_update("2026.1", None));
        assert!(needs_update("2026.1", Some("broken")));
        assert!(!needs_update("2026.1", Some("2026.1")));
        assert!(!needs_update("2026.1", Some("2027.1")));
    }

    #[test]
    fn parses_github_release_metadata() {
        let json: Value = serde_json::from_str(r#"{"tag_name":"v2026.1.2"}"#).unwrap();
        assert_eq!(ytdlp_version_from_json(&json).unwrap(), "2026.1.2");

        let json: Value = serde_json::from_str("{}").unwrap();
        assert!(ytdlp_version_from_json(&json).is_err());
        let json: Value = serde_json::from_str(r#"{"tag_name":"nightly"}"#).unwrap();
        assert!(ytdlp_version_from_json(&json).is_err());
    }

    #[test]
    fn parses_first_nonempty_ffmpeg_version_line() {
        assert_eq!(ffmpeg_version_from_text("\n8.0\n").unwrap(), "8.0");
        assert!(ffmpeg_version_from_text(" \n").is_err());
        assert!(ffmpeg_version_from_text("unavailable").is_err());
    }

    #[test]
    fn recognizes_only_expected_archive_binaries() {
        assert_eq!(
            archive_binary_name("ffmpeg-8.0/bin/ffmpeg.exe"),
            Some("ffmpeg.exe")
        );
        assert_eq!(
            archive_binary_name(r"ffmpeg-8.0\bin\FFPROBE.EXE"),
            Some("ffprobe.exe")
        );
        assert_eq!(archive_binary_name("ffmpeg-8.0/doc/ffmpeg.exe"), None);
        assert_eq!(archive_binary_name("ffmpeg-8.0/bin/ffplay.exe"), None);
    }

    #[test]
    fn rejects_html_and_truncated_payload_signatures() {
        assert!(valid_magic(PayloadKind::Executable, b"MZ\x90\x00"));
        assert!(!valid_magic(PayloadKind::Executable, b"<htm"));
        assert!(valid_magic(PayloadKind::Zip, b"PK\x03\x04"));
        assert!(!valid_magic(PayloadKind::Zip, b"PK\x05\x06"));
    }

    #[test]
    fn all_network_endpoints_are_fixed_https_urls() {
        for url in [
            YTDLP_LATEST_URL,
            YTDLP_DOWNLOAD_URL,
            FFMPEG_VERSION_URL,
            FFMPEG_DOWNLOAD_URL,
        ] {
            assert!(url.starts_with("https://"));
            assert!(!url.contains('{'));
            assert!(!url.contains('}'));
        }
    }

    #[test]
    fn update_descriptions_are_stable_for_callers() {
        assert_eq!(
            update_description("yt-dlp", Some("2025.1.1"), "2025.2.2"),
            "yt-dlp 2025.1.1 → 2025.2.2"
        );
        assert_eq!(update_description("ffmpeg", None, "8.0"), "ffmpeg - → 8.0");
    }

    #[test]
    fn staged_files_replace_existing_tools() {
        let temp = TempDir::new_in(&std::env::temp_dir(), "musictools_update_test").unwrap();
        let staging = temp.path.join("staging");
        let bin = temp.path.join("bin");
        fs::create_dir(&staging).unwrap();
        fs::create_dir(&bin).unwrap();
        fs::write(staging.join("ffmpeg.exe"), b"new ffmpeg").unwrap();
        fs::write(staging.join("ffprobe.exe"), b"new ffprobe").unwrap();
        fs::write(bin.join("ffmpeg.exe"), b"old ffmpeg").unwrap();
        fs::write(bin.join("ffprobe.exe"), b"old ffprobe").unwrap();

        replace_staged(&staging, &bin, &["ffmpeg.exe", "ffprobe.exe"]).unwrap();

        assert_eq!(fs::read(bin.join("ffmpeg.exe")).unwrap(), b"new ffmpeg");
        assert_eq!(fs::read(bin.join("ffprobe.exe")).unwrap(), b"new ffprobe");
        assert!(!staging.join("ffmpeg.exe").exists());
        assert!(!staging.join("ffprobe.exe").exists());
    }

    #[test]
    fn missing_staged_file_does_not_touch_existing_tools() {
        let temp = TempDir::new_in(&std::env::temp_dir(), "musictools_update_test").unwrap();
        let staging = temp.path.join("staging");
        let bin = temp.path.join("bin");
        fs::create_dir(&staging).unwrap();
        fs::create_dir(&bin).unwrap();
        fs::write(staging.join("ffmpeg.exe"), b"new ffmpeg").unwrap();
        fs::write(bin.join("ffmpeg.exe"), b"old ffmpeg").unwrap();
        fs::write(bin.join("ffprobe.exe"), b"old ffprobe").unwrap();

        assert!(replace_staged(&staging, &bin, &["ffmpeg.exe", "ffprobe.exe"]).is_err());

        assert_eq!(fs::read(bin.join("ffmpeg.exe")).unwrap(), b"old ffmpeg");
        assert_eq!(fs::read(bin.join("ffprobe.exe")).unwrap(), b"old ffprobe");
        assert!(staging.join("ffmpeg.exe").exists());
    }
}
