//! Порядки работы из Python download_music.py / manual_fix.py / replace_live.py.
//!
//! Список треков читается из `current_list.txt` (как в Python GUI), а при его
//! отсутствии — из `my_music_list.txt`. Отчёты и журналы остаются совместимыми
//! с Python: `report.csv`, `not_found.txt`, `manual_log.csv`, `download_log.csv`,
//! `replace_log.csv` и `replaced_backup`.
//!
//! Python-диалоги нельзя безопасно перенести в односторонний `Job`: у него нет
//! канала ввода. Поэтому ручной разбор автоматически берёт только уверенные
//! кандидаты (те же пороги, что при загрузке списка), а сомнительные оставляет
//! на потом. Браузер не открывается. Ссылки для download/replace читаются из
//! `links.txt` рядом с программой:
//!
//! ```text
//! https://example.com/watch?v=...                  # скачать, имя из видео
//! https://example.com/watch?v=... | Artist - Title # скачать с заданным именем
//! https://example.com/watch?v=... => Artist - Title # заменить точное имя
//! ```
//!
//! Замена не использует нечёткий выбор: при неоднозначном или отсутствующем
//! совпадении старый файл не затрагивается.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use lofty::file::TaggedFileExt;
use lofty::read_from_path;
use lofty::tag::ItemKey;
use serde_json::Value;

use crate::covers;
use crate::env;
use crate::i18n::Lang;
use crate::job::{Event, Job};
use crate::meta;
use crate::settings::Config;
use crate::tags;

const THRESHOLD: f64 = 78.0;
const REVIEW_MIN: f64 = 60.0;
const TITLE_ACCEPT_MIN: f64 = 75.0;
const ARTIST_ACCEPT_MIN: f64 = 70.0;
const MIN_DUR: f64 = 45.0;
const MAX_DUR: f64 = 15.0 * 60.0;
const MAX_FILENAME_LEN: usize = 120;
const SEARCH_PAUSE: Duration = Duration::from_millis(600);
const REPORT_HEADER: [&str; 8] = [
    "#",
    "запрос",
    "статус",
    "источник",
    "оценка",
    "найдено",
    "ссылка",
    "теги из",
];
const MANUAL_HEADER: [&str; 3] = ["запрос", "действие", "ссылка"];
const DOWNLOAD_HEADER: [&str; 2] = ["файл", "ссылка"];
const REPLACE_HEADER: [&str; 4] = ["файл", "ссылка", "было, с", "стало, с"];
const THUMBNAIL_EXTS: [&str; 4] = [".webp", ".jpg", ".jpeg", ".png"];
const BAD_WORDS: [&str; 14] = [
    "live",
    "cover",
    "karaoke",
    "remix",
    "slowed",
    "reverb",
    "nightcore",
    "sped",
    "instrumental",
    "кавер",
    "ремикс",
    "караоке",
    "концерт",
    "минус",
];
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Скачивание списка `current_list.txt` с поиском, проверкой, тегами и отчётом.
pub fn download_list_job(
    app_dir: &std::path::Path,
    cfg: &crate::settings::Config,
    lang: crate::i18n::Lang,
) -> crate::job::Job {
    let app_dir = app_dir.to_path_buf();
    let cfg = cfg.clone();
    Job::work(move |tx| run_download_list(&app_dir, &cfg, lang, tx))
}

/// Неинтерактивный разбор `review/error/missing` из `report.csv`.
pub fn manual_fix_job(dir: &std::path::Path, lang: crate::i18n::Lang) -> crate::job::Job {
    let dir = dir.to_path_buf();
    Job::work(move |tx| {
        let app_dir = env::app_dir();
        let cfg = Config::load(&app_dir);
        run_manual_fix(&app_dir, &dir, &cfg, lang, tx)
    })
}

/// Неинтерактивный download/replace по директивам из `links.txt`.
pub fn replace_live_job(dir: &std::path::Path, lang: crate::i18n::Lang) -> crate::job::Job {
    let dir = dir.to_path_buf();
    Job::work(move |tx| {
        let app_dir = env::app_dir();
        let cfg = Config::load(&app_dir);
        run_replace_live(&app_dir, &dir, &cfg, lang, tx)
    })
}

#[derive(Default, Debug)]
struct ListStats {
    ok: usize,
    review: usize,
    missing: usize,
    error: usize,
    skipped: usize,
    retagged: usize,
}

fn run_download_list(app_dir: &Path, cfg: &Config, lang: Lang, tx: &Sender<Event>) -> i32 {
    let list_path = pick_list_file(app_dir);
    let Some(list_path) = list_path else {
        emit(
            tx,
            msg(
                lang,
                "Не найден current_list.txt или my_music_list.txt.",
                "Neither current_list.txt nor my_music_list.txt was found.",
            ),
        );
        return 1;
    };
    let text = match fs::read_to_string(&list_path) {
        Ok(text) => text,
        Err(ex) => {
            emit(tx, format!("{}: {ex}", list_path.display()));
            return 1;
        }
    };
    let lines = parse_list(&text);
    let music_dir = resolve_path(app_dir, &cfg.music_dir(app_dir));
    if let Err(ex) = fs::create_dir_all(&music_dir) {
        emit(tx, format!("{}: {ex}", music_dir.display()));
        return 1;
    }

    let (codec, kbps) = cfg.preset();
    let native = codec == "m4a" && kbps == "128";
    emit(
        tx,
        msg(
            lang,
            &format!(
                "[скачивание] формат: {}, битрейт: {kbps} кбит/с{}",
                codec.to_uppercase(),
                if native {
                    " (родной AAC YouTube, без перекодировки)"
                } else {
                    " (перекодировка через ffmpeg)"
                }
            ),
            &format!(
                "[download] format: {}, bitrate: {kbps} kbps{}",
                codec.to_uppercase(),
                if native {
                    " (native YouTube AAC, no re-encoding)"
                } else {
                    " (ffmpeg re-encoding)"
                }
            ),
        ),
    );
    emit(
        tx,
        msg(
            lang,
            &format!("[скачивание] итоговый пресет: {codec}_{kbps}"),
            &format!("[download] final preset: {codec}_{kbps}"),
        ),
    );
    emit(
        tx,
        msg(
            lang,
            "Метаданные: MusicBrainz → Spotify → Deezer → Bandcamp → Last.fm → YouTube",
            "Metadata: MusicBrainz → Spotify → Deezer → Bandcamp → Last.fm → YouTube",
        ),
    );
    emit(
        tx,
        msg(
            lang,
            "Жанры приоритет: Last.fm → Deezer → остальные",
            "Genre priority: Last.fm → Deezer → the others",
        ),
    );
    emit(
        tx,
        msg(
            lang,
            &format!("Список: {} ({})", list_path.display(), lines.len()),
            &format!("List: {} ({})", list_path.display(), lines.len()),
        ),
    );
    if lines.is_empty() {
        emit(tx, msg(lang, "Список пуст.", "The list is empty."));
        return 0;
    }
    let keys = cfg.meta_keys();
    if keys.spotify_id.is_empty() || keys.spotify_secret.is_empty() {
        emit(
            tx,
            msg(
                lang,
                "Spotify: ключи не заданы, используется поиск без ключей (без жанров).",
                "Spotify: no API keys, using keyless lookup (without genres).",
            ),
        );
    }

    let mut report = match CsvAppender::open(app_dir.join("report.csv"), &REPORT_HEADER) {
        Ok(report) => report,
        Err(ex) => {
            emit(tx, format!("report.csv: {ex}"));
            return 1;
        }
    };
    let mut not_found = match OpenOptions::new()
        .create(true)
        .append(true)
        .open(app_dir.join("not_found.txt"))
    {
        Ok(file) => file,
        Err(ex) => {
            emit(tx, format!("not_found.txt: {ex}"));
            return 1;
        }
    };

    let mut stats = ListStats::default();
    let total = lines.len();
    for (index, line) in lines.iter().enumerate() {
        let n = index + 1;
        let (artist, title) = split_line(line);
        let base = music_dir.join(safe_filename(line));

        if let Some(existing) = find_existing(&base) {
            match retag_existing(app_dir, cfg, &existing, &artist, &title, lang, tx) {
                Ok(true) => {
                    stats.retagged += 1;
                    emit(
                        tx,
                        format!(
                            "[{n}/{total}] retag    {line} | albumartist={} | genre={}",
                            artist,
                            tags::read(&existing)
                                .and_then(|fields| fields.genre)
                                .unwrap_or_else(|| "-".to_string())
                        ),
                    );
                }
                Ok(false) => {
                    stats.skipped += 1;
                    emit(tx, format!("[{n}/{total}] skip     {line}"));
                }
                Err(ex) => {
                    stats.skipped += 1;
                    emit(
                        tx,
                        format!("[{n}/{total}] skip     {line} (retag failed: {ex})"),
                    );
                }
            }
            continue;
        }

        let mut status = "missing";
        let mut source = String::new();
        let mut score = String::new();
        let mut found = String::new();
        let mut url = String::new();
        let mut meta_src = String::new();

        let (accept, any_candidate) = find_best(app_dir, &artist, &title, lang, tx);
        match accept {
            Some((candidate, candidate_score)) => {
                source = candidate.source.clone();
                score = candidate_score.total.round().to_string();
                found = candidate.title.clone();
                url = candidate.url.clone();
                emit(
                    tx,
                    format!(
                        "[{n}/{total}] {} | {} | {:.0}% | {url}",
                        candidate.source, candidate.title, candidate_score.total
                    ),
                );
                match download_track(
                    cfg,
                    app_dir,
                    &base,
                    &url,
                    DownloadLimits {
                        min_duration: MIN_DUR,
                        max_duration: MAX_DUR,
                        min_bytes: 50_000,
                    },
                    lang,
                    tx,
                ) {
                    Ok(path) => {
                        let yt_cover = pop_thumbnail(&base, cfg.cover_size());
                        let video = match video_info(app_dir, &url) {
                            Ok(video) => Some(video),
                            Err(ex) => {
                                emit(
                                    tx,
                                    msg(
                                        lang,
                                        &format!("  теги видео недоступны: {ex}"),
                                        &format!("  video metadata unavailable: {ex}"),
                                    ),
                                );
                                None
                            }
                        };
                        match collect_metadata(
                            cfg,
                            app_dir,
                            TrackQuery {
                                artist: &artist,
                                title: &title,
                                url: &url,
                            },
                            video,
                            cfg.cover_size(),
                            lang,
                            tx,
                        ) {
                            Ok((metadata, cover)) => {
                                let cover = cover.or(yt_cover);
                                if let Err(ex) = apply_metadata(
                                    app_dir,
                                    &path,
                                    &metadata,
                                    cover,
                                    TrackNames {
                                        artist: &artist,
                                        title: &title,
                                    },
                                    lang,
                                    tx,
                                ) {
                                    emit(
                                        tx,
                                        msg(
                                            lang,
                                            &format!("  не удалось записать теги: {line} ({ex})"),
                                            &format!("  could not write tags: {line} ({ex})"),
                                        ),
                                    );
                                } else {
                                    meta_src = metadata.sources.join("+");
                                    emit(
                                        tx,
                                        format!(
                                            "    albumartist={} | genre={} | from={}",
                                            metadata.album_artist.as_deref().unwrap_or(&artist),
                                            metadata.genre.as_deref().unwrap_or("-"),
                                            if meta_src.is_empty() { "-" } else { &meta_src }
                                        ),
                                    );
                                }
                            }
                            Err(ex) => emit(
                                tx,
                                msg(
                                    lang,
                                    &format!("  метаданные: {ex}"),
                                    &format!("  metadata: {ex}"),
                                ),
                            ),
                        }
                        status = "ok";
                    }
                    Err(ex) => {
                        remove_download_artifacts(&base);
                        status = "error";
                        emit(
                            tx,
                            msg(
                                lang,
                                &format!("[{n}/{total}] ОШИБКА скачивания: {line} ({ex})"),
                                &format!("[{n}/{total}] DOWNLOAD ERROR: {line} ({ex})"),
                            ),
                        );
                    }
                }
            }
            None => match any_candidate {
                Some((candidate, candidate_score)) if candidate_score.total >= REVIEW_MIN => {
                    status = "review";
                    source = candidate.source.clone();
                    score = candidate_score.total.round().to_string();
                    found = candidate.title.clone();
                    url = candidate.url.clone();
                }
                _ => {}
            },
        }

        if matches!(status, "review" | "missing")
            && let Err(ex) = writeln!(not_found, "{line}").and_then(|_| not_found.flush())
        {
            emit(tx, format!("not_found.txt: {ex}"));
            return 1;
        }
        let row = vec![
            n.to_string(),
            line.clone(),
            status.to_string(),
            source,
            score,
            found,
            url,
            meta_src,
        ];
        if let Err(ex) = report.row(&row) {
            emit(tx, format!("report.csv: {ex}"));
            return 1;
        }
        match status {
            "ok" => stats.ok += 1,
            "review" => stats.review += 1,
            "missing" => stats.missing += 1,
            "error" => stats.error += 1,
            _ => {}
        }
        emit(tx, format!("[{n}/{total}] {status:8} {line}"));
        thread::sleep(SEARCH_PAUSE);
    }

    emit(
        tx,
        msg(
            lang,
            &format!("\nИтог: {stats:?}"),
            &format!("\nSummary: {stats:?}"),
        ),
    );
    emit(
        tx,
        msg(
            lang,
            "Сомнительные и ненайденные — в report.csv и not_found.txt",
            "Review and missing tracks are in report.csv and not_found.txt",
        ),
    );
    if stats.error > 0 { 1 } else { 0 }
}

fn retag_existing(
    app_dir: &Path,
    cfg: &Config,
    path: &Path,
    artist: &str,
    title: &str,
    lang: Lang,
    tx: &Sender<Event>,
) -> Result<bool, String> {
    let fields = tags::read(path).ok_or_else(|| "не удалось прочитать теги".to_string())?;
    let album_artist = read_album_artist(path).unwrap_or_default();
    let has_genre = fields
        .genre
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty());
    if !album_artist.trim().is_empty() && has_genre {
        return Ok(false);
    }

    let (metadata, cover) =
        if album_artist.trim().is_empty() && has_genre && !artist.trim().is_empty() {
            // Python не ходит в сеть, если не хватает только album artist.
            (WorkflowMeta::default(), None)
        } else {
            let has_cover = covers::load_cover(path).is_some();
            let (metadata, cover) = collect_metadata(
                cfg,
                app_dir,
                TrackQuery {
                    artist,
                    title,
                    url: "",
                },
                None,
                cfg.cover_size(),
                lang,
                tx,
            )?;
            (metadata, if has_cover { None } else { cover })
        };
    apply_metadata(
        app_dir,
        path,
        &metadata,
        cover,
        TrackNames { artist, title },
        lang,
        tx,
    )?;
    Ok(true)
}

#[derive(Debug, Clone)]
struct SearchCandidate {
    source: String,
    title: String,
    channel: String,
    duration: Option<f64>,
    url: String,
}

#[derive(Debug, Clone, Copy)]
struct CandidateScore {
    total: f64,
    title: f64,
    artist: f64,
}

impl CandidateScore {
    fn accepted(self) -> bool {
        self.title >= TITLE_ACCEPT_MIN
            && self.artist >= ARTIST_ACCEPT_MIN
            && self.total >= THRESHOLD
    }
}

type BestCandidate = (SearchCandidate, CandidateScore);

#[derive(Clone, Copy)]
struct DownloadLimits {
    min_duration: f64,
    max_duration: f64,
    min_bytes: u64,
}

#[derive(Clone, Copy)]
struct TrackQuery<'a> {
    artist: &'a str,
    title: &'a str,
    url: &'a str,
}

#[derive(Clone, Copy)]
struct TrackNames<'a> {
    artist: &'a str,
    title: &'a str,
}

fn find_best(
    app_dir: &Path,
    artist: &str,
    title: &str,
    lang: Lang,
    tx: &Sender<Event>,
) -> (Option<BestCandidate>, Option<BestCandidate>) {
    let mut best_accept: Option<BestCandidate> = None;
    let mut best_any: Option<BestCandidate> = None;
    for (prefix, label, count) in [("ytsearch", "YouTube", 5), ("scsearch", "SoundCloud", 5)] {
        let query = format!("{prefix}{count}:{}", query_text(artist, title));
        let candidates = match search_source(app_dir, &query) {
            Ok(candidates) => candidates,
            Err(ex) => {
                emit(
                    tx,
                    msg(
                        lang,
                        &format!("{label}: поиск не удался ({ex})"),
                        &format!("{label}: search failed ({ex})"),
                    ),
                );
                continue;
            }
        };
        for candidate in candidates {
            let Some(score) = score_candidate(&candidate, artist, title) else {
                continue;
            };
            if best_any
                .as_ref()
                .is_none_or(|(_, best)| score.total > best.total)
            {
                best_any = Some((candidate.clone(), score));
            }
            if score.accepted()
                && best_accept
                    .as_ref()
                    .is_none_or(|(_, best)| score.total > best.total)
            {
                best_accept = Some((candidate, score));
            }
        }
        if best_accept.is_some() {
            break;
        }
    }
    (best_accept, best_any)
}

fn search_source(app_dir: &Path, query: &str) -> Result<Vec<SearchCandidate>, String> {
    let json = ytdlp_json(
        app_dir,
        &[
            "--flat-playlist".to_string(),
            "--skip-download".to_string(),
            query.to_string(),
        ],
    )?;
    let entries: &[Value] = match json.get("entries") {
        Some(Value::Array(entries)) => entries,
        Some(Value::Null) => &[],
        None => std::slice::from_ref(&json),
        _ => return Err("yt-dlp вернул entries не того типа".to_string()),
    };
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for entry in entries {
        let url = entry
            .get("webpage_url")
            .and_then(Value::as_str)
            .or_else(|| entry.get("url").and_then(Value::as_str))
            .unwrap_or_default()
            .trim()
            .to_string();
        if url.is_empty() || !seen.insert(url.clone()) {
            continue;
        }
        found.push(SearchCandidate {
            source: if query.starts_with("scsearch") {
                "SoundCloud".to_string()
            } else {
                "YouTube".to_string()
            },
            title: entry
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("?")
                .to_string(),
            channel: entry
                .get("channel")
                .and_then(Value::as_str)
                .or_else(|| entry.get("uploader").and_then(Value::as_str))
                .unwrap_or_default()
                .to_string(),
            duration: entry.get("duration").and_then(json_number),
            url,
        });
    }
    Ok(found)
}

fn ytdlp_json(app_dir: &Path, args: &[String]) -> Result<Value, String> {
    let exe = find_tool(app_dir, "yt-dlp")
        .ok_or_else(|| "yt-dlp не найден (tools/bin, bin или PATH)".to_string())?;
    let mut command = env::command(exe);
    command
        .args(["--dump-single-json", "--no-warnings"])
        .args(args)
        .current_dir(app_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = command.output().map_err(|ex| ex.to_string())?;
    if !output.status.success() {
        return Err(error_tail(&output));
    }
    serde_json::from_slice(&output.stdout).map_err(|ex| format!("ответ yt-dlp не JSON: {ex}"))
}

#[derive(Debug, Default, Clone)]
struct VideoInfo {
    artist: String,
    track: String,
    title: String,
    channel: String,
    duration: Option<f64>,
    album: Option<String>,
    genre: Option<String>,
    track_number: Option<u32>,
    track_total: Option<u32>,
    disc_number: Option<u32>,
    release_year: Option<String>,
    upload_date: Option<String>,
}

impl VideoInfo {
    fn from_json(json: &Value) -> Self {
        let genre = json
            .get("genre")
            .and_then(Value::as_str)
            .and_then(|value| {
                value
                    .split([';', ','])
                    .map(str::trim)
                    .find(|v| !v.is_empty())
            })
            .map(str::to_string);
        let upload_date = json
            .get("upload_date")
            .and_then(Value::as_str)
            .and_then(leading_year);
        let channel = json_string(json, "channel");
        let channel = if channel.trim().is_empty() {
            json_string(json, "uploader")
        } else {
            channel
        };
        Self {
            artist: json_string(json, "artist"),
            track: json_string(json, "track"),
            title: json_string(json, "title"),
            channel,
            duration: json.get("duration").and_then(json_number),
            album: Some(json_string(json, "album")).into_non_empty(),
            genre,
            track_number: json
                .get("track_number")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok().filter(|v| *v > 0)),
            track_total: json
                .get("track_total")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok().filter(|v| *v > 0)),
            disc_number: json
                .get("disc_number")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok().filter(|v| *v > 0)),
            release_year: json
                .get("release_year")
                .and_then(Value::as_u64)
                .and_then(|year| u16::try_from(year).ok())
                .map(|year| year.to_string())
                .or(upload_date.clone()),
            upload_date,
        }
    }

    fn year(&self) -> Option<String> {
        self.release_year
            .clone()
            .or_else(|| self.upload_date.clone())
    }

    fn guess_name(&self) -> String {
        if !self.artist.trim().is_empty() && !self.track.trim().is_empty() {
            return format!("{} - {}", self.artist.trim(), self.track.trim());
        }
        let title = self.title.trim();
        if title.contains(" - ") {
            return title.to_string();
        }
        let mut channel = self.channel.trim().to_string();
        if let Some(prefix) = strip_topic_suffix(&channel) {
            channel = prefix.to_string();
        }
        if channel.is_empty() || title.is_empty() {
            title.to_string()
        } else {
            format!("{channel} - {title}")
        }
    }

    fn display_line(&self) -> String {
        format!(
            "{} | {} | {}",
            if self.title.is_empty() {
                "?"
            } else {
                &self.title
            },
            self.channel,
            format_duration(self.duration, false)
        )
    }
}

trait IntoNonEmpty {
    fn into_non_empty(self) -> Self;
}

impl IntoNonEmpty for Option<String> {
    fn into_non_empty(self) -> Self {
        self.filter(|value| !value.trim().is_empty())
    }
}

fn video_info(app_dir: &Path, url: &str) -> Result<VideoInfo, String> {
    let json = ytdlp_json(
        app_dir,
        &[
            "--skip-download".to_string(),
            "--no-playlist".to_string(),
            url.to_string(),
        ],
    )?;
    Ok(VideoInfo::from_json(&json))
}

fn json_string(json: &Value, key: &str) -> String {
    json.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn json_number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
        .filter(|number| number.is_finite())
}

fn query_text(artist: &str, title: &str) -> String {
    format!("{artist} {title}").trim().to_string()
}

fn score_candidate(
    candidate: &SearchCandidate,
    artist: &str,
    title: &str,
) -> Option<CandidateScore> {
    if candidate
        .duration
        .is_some_and(|duration| duration != 0.0 && !(MIN_DUR..=MAX_DUR).contains(&duration))
    {
        return None;
    }
    let q_artist = normalise(artist);
    let q_title = normalise(title);
    let c_title = normalise(&candidate.title);
    let c_channel = normalise(&candidate.channel);
    let c_title_clean = if q_artist.is_empty() {
        c_title.clone()
    } else {
        collapse_spaces(&c_title.replace(&q_artist, " "))
    };

    let mut title_score = token_sort_ratio(&q_title, &c_title_clean);
    if q_title.chars().count() >= 8 {
        title_score = title_score.max(0.95 * partial_ratio(&q_title, &c_title_clean));
    }
    let artist_score = if q_artist.is_empty() {
        100.0
    } else if q_artist.chars().count() >= 4 {
        partial_ratio(&q_artist, &c_title).max(partial_ratio(&q_artist, &c_channel)) * 100.0
    } else {
        let in_title = c_title.split_whitespace().any(|word| word == q_artist);
        let in_channel = c_channel.split_whitespace().any(|word| word == q_artist);
        if in_title || in_channel { 100.0 } else { 0.0 }
    };
    title_score *= 100.0;
    let mut total = 0.6 * title_score + 0.4 * artist_score;
    let query_words = normalise(&query_text(artist, title));
    let q_words: HashSet<&str> = query_words.split_whitespace().collect();
    let c_words: HashSet<&str> = c_title.split_whitespace().collect();
    if BAD_WORDS
        .iter()
        .any(|word| c_words.contains(word) && !q_words.contains(word))
    {
        total -= 25.0;
    }
    if c_channel.contains("topic") || c_title.contains("official audio") {
        total += 5.0;
    }
    Some(CandidateScore {
        total,
        title: title_score,
        artist: artist_score,
    })
}

fn normalise(text: &str) -> String {
    text.to_lowercase()
        .replace('ё', "е")
        .chars()
        .filter(|ch| ch.is_alphanumeric() || *ch == '_' || ch.is_whitespace())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn collapse_spaces(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn ratio(a: &str, b: &str) -> f64 {
    let left: Vec<char> = normalise(a).chars().collect();
    let right: Vec<char> = normalise(b).chars().collect();
    if left.is_empty() || right.is_empty() {
        return 0.0;
    }
    // Нормированное Indel-сходство, как fuzz.ratio в rapidfuzz.
    let (rows, columns) = if left.len() <= right.len() {
        (left.len(), right.len())
    } else {
        (right.len(), left.len())
    };
    let mut previous = vec![0; columns + 1];
    for row in 1..=rows {
        let mut current = vec![0; columns + 1];
        for column in 1..=columns {
            let a = if left.len() <= right.len() {
                left[row - 1]
            } else {
                right[row - 1]
            };
            let b = if left.len() <= right.len() {
                right[column - 1]
            } else {
                left[column - 1]
            };
            current[column] = if a == b {
                previous[column - 1] + 1
            } else {
                previous[column].max(current[column - 1])
            };
        }
        previous = current;
    }
    2.0 * previous[columns] as f64 / (left.len() + right.len()) as f64
}

fn token_sort_ratio(a: &str, b: &str) -> f64 {
    fn sorted(text: &str) -> String {
        let normalised = normalise(text);
        let mut words: Vec<&str> = normalised.split_whitespace().collect();
        words.sort_unstable();
        words.join(" ")
    }
    ratio(&sorted(a), &sorted(b))
}

fn partial_ratio(a: &str, b: &str) -> f64 {
    let left: Vec<char> = normalise(a).chars().collect();
    let right: Vec<char> = normalise(b).chars().collect();
    if left.is_empty() || right.is_empty() {
        return 0.0;
    }
    let (short, long) = if left.len() <= right.len() {
        (&left, &right)
    } else {
        (&right, &left)
    };
    if short.len() == long.len() {
        let a: String = short.iter().collect();
        let b: String = long.iter().collect();
        return ratio(&a, &b);
    }
    let mut best: f64 = 0.0;
    for start in 0..=long.len() - short.len() {
        let window: String = long[start..start + short.len()].iter().collect();
        let needle: String = short.iter().collect();
        best = best.max(ratio(&needle, &window));
    }
    best
}

fn format_attempts(cfg: &Config) -> [&'static str; 2] {
    if cfg.preset() == ("m4a", "128") {
        ["bestaudio[ext=m4a]/bestaudio", "bestaudio/best"]
    } else {
        ["bestaudio/best", "bestaudio[ext=m4a]/bestaudio"]
    }
}

fn download_track(
    cfg: &Config,
    app_dir: &Path,
    base: &Path,
    url: &str,
    limits: DownloadLimits,
    lang: Lang,
    tx: &Sender<Event>,
) -> Result<PathBuf, String> {
    let DownloadLimits {
        min_duration,
        max_duration,
        min_bytes,
    } = limits;
    let ytdlp = find_tool(app_dir, "yt-dlp")
        .ok_or_else(|| "yt-dlp не найден (tools/bin, bin или PATH)".to_string())?;
    let ffmpeg = find_tool(app_dir, "ffmpeg")
        .ok_or_else(|| "ffmpeg не найден (tools/bin, bin или PATH)".to_string())?;
    let mut last_error = String::new();
    for (attempt, format) in format_attempts(cfg).into_iter().enumerate() {
        if attempt > 0 {
            remove_download_artifacts(base);
        }
        emit(
            tx,
            msg(
                lang,
                &format!("   скачиваю… (попытка {}, {format})", attempt + 1),
                &format!("   downloading… (attempt {}, {format})", attempt + 1),
            ),
        );
        let args = ytdlp_download_args(cfg, base, url, format, ffmpeg.parent());
        match run_streamed(app_dir, &ytdlp, &args, lang, tx) {
            Ok(()) => match ensure_target(cfg, app_dir, base, lang, tx).and_then(|path| {
                validate_audio(app_dir, &path, min_duration, max_duration, min_bytes)?;
                Ok(path)
            }) {
                Ok(path) => return Ok(path),
                Err(ex) => last_error = ex,
            },
            Err(ex) => last_error = ex,
        }
        if attempt == 0 {
            thread::sleep(Duration::from_secs(3));
        } else {
            thread::sleep(Duration::from_secs(6));
        }
    }
    remove_download_artifacts(base);
    Err(last_error)
}

fn ytdlp_download_args(
    cfg: &Config,
    base: &Path,
    url: &str,
    format: &str,
    ffmpeg_dir: Option<&Path>,
) -> Vec<String> {
    let (codec, kbps) = cfg.preset();
    let mut args: Vec<String> = [
        "--newline",
        "--no-playlist",
        "--retries",
        "5",
        "--fragment-retries",
        "5",
        "-x",
        "--audio-format",
        codec,
        "--audio-quality",
        kbps,
        "--write-thumbnail",
        "--convert-thumbnails",
        "jpg",
        "--add-metadata",
        "-f",
        format,
        "-o",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    if let Some(dir) = ffmpeg_dir.filter(|dir| !dir.as_os_str().is_empty()) {
        args.push("--ffmpeg-location".to_string());
        args.push(dir.to_string_lossy().to_string());
    }
    args.push(output_template(base));
    args.push(url.to_string());
    args
}

fn output_template(base: &Path) -> String {
    format!("{}.%(ext)s", base.to_string_lossy().replace('%', "%%"))
}

fn ensure_target(
    cfg: &Config,
    app_dir: &Path,
    base: &Path,
    lang: Lang,
    tx: &Sender<Event>,
) -> Result<PathBuf, String> {
    let (codec, kbps) = cfg.preset();
    let wanted = format!(".{codec}");
    let mut path =
        find_existing(base).ok_or_else(|| format!("не появился файл {}", base.display()))?;
    let current_ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_lowercase)
        .unwrap_or_default();
    if current_ext != wanted.trim_start_matches('.') {
        let target = append_extension(base, &wanted);
        transcode(app_dir, &path, &target, codec, kbps, lang, tx)?;
        let _ = fs::remove_file(&path);
        path = target;
    }
    if codec == "m4a" && kbps == "128" {
        return Ok(path);
    }
    let wanted_kbps = kbps.parse::<i64>().unwrap_or(128);
    if let Some(current) = probe_bitrate(app_dir, &path) {
        let current = current.clamp(64, 320) as i64;
        let tolerance = (wanted_kbps * 15 / 100).max(24);
        if (current - wanted_kbps).abs() > tolerance {
            let temp = retag_temp_path(&path, "q");
            let result = transcode(app_dir, &path, &temp, codec, kbps, lang, tx)
                .and_then(|_| fs::rename(&temp, &path).map_err(|ex| ex.to_string()));
            if result.is_err() {
                let _ = fs::remove_file(&temp);
            }
            result?;
        }
    }
    Ok(path)
}

fn transcode(
    app_dir: &Path,
    source: &Path,
    target: &Path,
    codec: &str,
    kbps: &str,
    lang: Lang,
    tx: &Sender<Event>,
) -> Result<(), String> {
    let ffmpeg = find_tool(app_dir, "ffmpeg")
        .ok_or_else(|| "ffmpeg не найден (tools/bin, bin или PATH)".to_string())?;
    emit(
        tx,
        msg(
            lang,
            &format!("   ffmpeg: {} → {codec} {kbps} кбит/с", file_name(source)),
            &format!("   ffmpeg: {} → {codec} {kbps} kbps", file_name(source)),
        ),
    );
    let encoder = if codec == "mp3" { "libmp3lame" } else { "aac" };
    let bitrate = format!("{kbps}k");
    let args: Vec<String> = [
        "-y",
        "-hide_banner",
        "-nostats",
        "-loglevel",
        "error",
        "-progress",
        "pipe:1",
        "-i",
    ]
    .into_iter()
    .map(str::to_string)
    .chain(
        [
            "-map",
            "0:a:0",
            "-vn",
            "-map_metadata",
            "0",
            "-c:a",
            encoder,
            "-b:a",
            bitrate.as_str(),
        ]
        .into_iter()
        .map(str::to_string),
    )
    .chain([target.to_string_lossy().to_string()])
    .collect();
    run_streamed(app_dir, &ffmpeg, &args, lang, tx)?;
    if !target.is_file() || fs::metadata(target).map(|meta| meta.len()).unwrap_or(0) < 1_000 {
        return Err("ffmpeg не создал аудиофайл".to_string());
    }
    Ok(())
}

fn run_streamed(
    app_dir: &Path,
    program: &Path,
    args: &[String],
    lang: Lang,
    tx: &Sender<Event>,
) -> Result<(), String> {
    let mut command = env::command(program);
    command
        .args(args)
        .current_dir(app_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|ex| {
        msg(
            lang,
            &format!("не удалось запустить {}: {ex}", program.display()),
            &format!("could not start {}: {ex}", program.display()),
        )
    })?;
    let stdout: Option<Box<dyn std::io::Read + Send>> = child
        .stdout
        .take()
        .map(|stream| Box::new(stream) as Box<dyn std::io::Read + Send>);
    let stderr: Option<Box<dyn std::io::Read + Send>> = child
        .stderr
        .take()
        .map(|stream| Box::new(stream) as Box<dyn std::io::Read + Send>);
    let recent = Arc::new(Mutex::new(Vec::<String>::new()));
    let mut readers = Vec::new();
    for stream in [stdout, stderr].into_iter().flatten() {
        let tx = tx.clone();
        let recent = recent.clone();
        readers.push(thread::spawn(move || {
            for line in BufReader::new(stream).lines() {
                let Ok(line) = line else { break };
                let text = line.trim_end().to_string();
                if text.is_empty() {
                    continue;
                }
                if tx.send(Event::Line(text.clone())).is_err() {
                    break;
                }
                let mut recent = recent
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                recent.push(text);
                if recent.len() > 4 {
                    recent.remove(0);
                }
            }
        }));
    }
    let status = child.wait().map_err(|ex| ex.to_string())?;
    for reader in readers {
        let _ = reader.join();
    }
    if !status.success() {
        let recent = recent
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        return Err(format!(
            "{}: код выхода {}{}",
            file_name(program),
            status.code().unwrap_or(-1),
            if recent.is_empty() {
                String::new()
            } else {
                format!(" ({})", recent.join(" | "))
            }
        ));
    }
    Ok(())
}

fn validate_audio(
    app_dir: &Path,
    path: &Path,
    min_duration: f64,
    max_duration: f64,
    min_bytes: u64,
) -> Result<(), String> {
    let size = fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
    if size < min_bytes {
        return Err(format!(
            "{}: подозрительно маленький файл ({size} байт)",
            file_name(path)
        ));
    }
    let duration = probe_duration(app_dir, path)?;
    if !duration.is_finite() || !(min_duration..=max_duration).contains(&duration) {
        return Err(format!(
            "{}: длина {duration:.1} с вне допустимого диапазона",
            file_name(path)
        ));
    }
    Ok(())
}

fn probe_duration(app_dir: &Path, path: &Path) -> Result<f64, String> {
    let ffprobe = find_tool(app_dir, "ffprobe")
        .ok_or_else(|| "ffprobe не найден (tools/bin, bin или PATH)".to_string())?;
    let mut command = env::command(ffprobe);
    command
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(path);
    let output = output_with_timeout(command, Duration::from_secs(15))?;
    if !output.status.success() {
        return Err(error_tail(&output));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    text.trim()
        .parse::<f64>()
        .map_err(|_| "ffprobe не вернул длительность".to_string())
}

fn probe_bitrate(app_dir: &Path, path: &Path) -> Option<u64> {
    let ffprobe = find_tool(app_dir, "ffprobe")?;
    let mut command = env::command(ffprobe);
    command
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=bit_rate",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(path);
    let output = output_with_timeout(command, Duration::from_secs(15)).ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse::<u64>()
        .ok()
        .filter(|bitrate| *bitrate > 0)
}

fn output_with_timeout(mut command: Command, timeout: Duration) -> Result<Output, String> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|ex| ex.to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "нет stdout".to_string())?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "нет stderr".to_string())?;
    let stdout_reader = thread::spawn(move || {
        let mut stdout = stdout;
        let mut bytes = Vec::new();
        stdout.read_to_end(&mut bytes).map(|_| bytes)
    });
    let stderr_reader = thread::spawn(move || {
        let mut stderr = stderr;
        let mut bytes = Vec::new();
        stderr.read_to_end(&mut bytes).map(|_| bytes)
    });
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|ex| ex.to_string())? {
            break status;
        }
        if started.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stdout_reader.join();
            let _ = stderr_reader.join();
            return Err(format!("превышено время ожидания {} с", timeout.as_secs()));
        }
        thread::sleep(Duration::from_millis(25));
    };
    let stdout = stdout_reader
        .join()
        .map_err(|_| "поток stdout завершился с ошибкой".to_string())?
        .map_err(|ex| ex.to_string())?;
    let stderr = stderr_reader
        .join()
        .map_err(|_| "поток stderr завершился с ошибкой".to_string())?
        .map_err(|ex| ex.to_string())?;
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

fn error_tail(output: &Output) -> String {
    let text = String::from_utf8_lossy(&output.stderr);
    let mut lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.len() > 3 {
        lines = lines.split_off(lines.len() - 3);
    }
    if lines.is_empty() {
        format!("код выхода {}", output.status.code().unwrap_or(-1))
    } else {
        lines.join(" | ")
    }
}

fn pop_thumbnail(base: &Path, size: u32) -> Option<Vec<u8>> {
    let mut cover = None;
    for ext in THUMBNAIL_EXTS {
        let path = append_extension(base, ext);
        if !path.is_file() {
            continue;
        }
        if cover.is_none()
            && let Ok(bytes) = fs::read(&path)
        {
            cover = covers::prepare_cover(&bytes, size);
        }
        let _ = fs::remove_file(path);
    }
    cover
}

fn remove_download_artifacts(base: &Path) {
    for ext in [
        ".m4a", ".mp3", ".webp", ".jpg", ".jpeg", ".png", ".part", ".ytdl",
    ] {
        let _ = fs::remove_file(append_extension(base, ext));
    }
}

#[derive(Debug, Default, Clone)]
struct WorkflowMeta {
    album: Option<String>,
    album_artist: Option<String>,
    year: Option<String>,
    genre: Option<String>,
    track: Option<u32>,
    track_total: Option<u32>,
    disc: Option<u32>,
    cover_url: Option<String>,
    sources: Vec<&'static str>,
}

#[derive(Debug, Clone, Default)]
struct MetaSource {
    source: &'static str,
    album: Option<String>,
    artist: Option<String>,
    year: Option<String>,
    genre: Option<String>,
    cover_url: Option<String>,
    track: Option<u32>,
    track_total: Option<u32>,
    disc: Option<u32>,
}

impl MetaSource {
    fn from_candidate(candidate: &meta::Candidate) -> Self {
        Self {
            source: candidate.source,
            album: clean_option(candidate.album.clone()),
            artist: clean_option(Some(candidate.artist.clone())),
            year: clean_option(candidate.year.clone()),
            genre: clean_option(candidate.genre.clone()),
            cover_url: clean_option(candidate.cover_url.clone()),
            track: None,
            track_total: None,
            disc: None,
        }
    }

    fn from_video(video: &VideoInfo) -> Self {
        Self {
            source: "YouTube",
            album: clean_option(video.album.clone()),
            artist: None,
            year: clean_option(video.year()),
            genre: clean_option(video.genre.clone()),
            cover_url: None,
            track: video.track_number,
            track_total: video.track_total,
            disc: video.disc_number,
        }
    }
}

fn clean_option(value: Option<String>) -> Option<String> {
    value.filter(|item| !item.trim().is_empty())
}

fn merge_metadata(sources: &[MetaSource]) -> WorkflowMeta {
    const FIELD_ORDER: [&str; 6] = [
        "MusicBrainz",
        "Spotify",
        "Deezer",
        "Bandcamp",
        "Last.fm",
        "YouTube",
    ];
    const GENRE_ORDER: [&str; 6] = [
        "Last.fm",
        "Deezer",
        "MusicBrainz",
        "Spotify",
        "Bandcamp",
        "YouTube",
    ];
    const COVER_ORDER: [&str; 4] = ["MusicBrainz", "Spotify", "Deezer", "Bandcamp"];
    let mut merged = WorkflowMeta::default();
    for name in FIELD_ORDER {
        let Some(source) = sources.iter().find(|source| source.source == name) else {
            continue;
        };
        let mut used = false;
        if merged.album.is_none() {
            merged.album = source.album.clone();
            used |= merged.album.is_some();
        }
        if merged.album_artist.is_none() {
            merged.album_artist = source.artist.clone();
            used |= merged.album_artist.is_some();
        }
        if merged.year.is_none() {
            merged.year = source.year.clone();
            used |= merged.year.is_some();
        }
        if merged.track.is_none() {
            merged.track = source.track;
            used |= merged.track.is_some();
        }
        if merged.track_total.is_none() {
            merged.track_total = source.track_total;
            used |= merged.track_total.is_some();
        }
        if merged.disc.is_none() {
            merged.disc = source.disc;
            used |= merged.disc.is_some();
        }
        if used {
            push_source(&mut merged.sources, name);
        }
    }
    for name in GENRE_ORDER {
        if let Some(source) = sources.iter().find(|source| source.source == name)
            && let Some(genre) = &source.genre
        {
            merged.genre = Some(genre.clone());
            push_source(&mut merged.sources, name);
            break;
        }
    }
    for name in COVER_ORDER {
        if let Some(url) = sources
            .iter()
            .find(|source| source.source == name)
            .and_then(|source| source.cover_url.clone())
        {
            merged.cover_url = Some(url);
            break;
        }
    }
    merged
}

fn push_source(sources: &mut Vec<&'static str>, source: &'static str) {
    if !sources.contains(&source) {
        sources.push(source);
    }
}

fn collect_metadata(
    cfg: &Config,
    app_dir: &Path,
    query: TrackQuery<'_>,
    video: Option<VideoInfo>,
    size: u32,
    lang: Lang,
    tx: &Sender<Event>,
) -> Result<(WorkflowMeta, Option<Vec<u8>>), String> {
    let TrackQuery { artist, title, url } = query;
    let candidates = meta::candidates(&cfg.meta_keys(), artist, title, &mut |line| {
        emit(tx, format!("  {line}"));
    });
    let mut sources: Vec<MetaSource> = candidates.iter().map(MetaSource::from_candidate).collect();
    let video = match video {
        Some(video) => Some(video),
        None if !url.is_empty() => match video_info(app_dir, url) {
            Ok(video) => Some(video),
            Err(ex) => {
                emit(
                    tx,
                    msg(
                        lang,
                        &format!("  теги видео недоступны: {ex}"),
                        &format!("  video metadata unavailable: {ex}"),
                    ),
                );
                None
            }
        },
        None => None,
    };
    if let Some(video) = video {
        sources.push(MetaSource::from_video(&video));
    }
    let mut merged = merge_metadata(&sources);
    let mut cover = None;
    for name in ["MusicBrainz", "Spotify", "Deezer", "Bandcamp"] {
        let Some(source) = sources.iter().find(|source| source.source == name) else {
            continue;
        };
        let Some(url) = &source.cover_url else {
            continue;
        };
        match meta::fetch_bytes(url).and_then(|bytes| {
            covers::prepare_cover(&bytes, size).ok_or_else(|| "картинка не разобрана".to_string())
        }) {
            Ok(jpeg) => {
                cover = Some(jpeg);
                push_source(&mut merged.sources, name);
                break;
            }
            Err(ex) => emit(
                tx,
                msg(
                    lang,
                    &format!("  обложка {name}: {ex}"),
                    &format!("  cover {name}: {ex}"),
                ),
            ),
        }
    }
    Ok((merged, cover))
}

fn apply_metadata(
    app_dir: &Path,
    path: &Path,
    metadata: &WorkflowMeta,
    cover: Option<Vec<u8>>,
    names: TrackNames<'_>,
    lang: Lang,
    tx: &Sender<Event>,
) -> Result<(), String> {
    let TrackNames { artist, title } = names;
    let ffmpeg = find_tool(app_dir, "ffmpeg")
        .ok_or_else(|| "ffmpeg не найден (tools/bin, bin или PATH)".to_string())?;
    let existing_album = tags::read(path)
        .and_then(|fields| fields.album)
        .and_then(|album| (!album.trim().is_empty()).then_some(album));
    let album = resolve_album(metadata.album.as_deref(), existing_album.as_deref(), title);
    let album_artist = metadata
        .album_artist
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(artist);
    let mut args: Vec<String> = [
        "-y",
        "-hide_banner",
        "-nostats",
        "-loglevel",
        "error",
        "-progress",
        "pipe:1",
        "-i",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    args.push(path.to_string_lossy().to_string());
    args.extend(
        ["-map", "0", "-map_metadata", "0", "-c", "copy"]
            .into_iter()
            .map(str::to_string),
    );
    args.extend([
        "-metadata".to_string(),
        format!("artist={artist}"),
        "-metadata".to_string(),
        format!("title={title}"),
        "-metadata".to_string(),
        format!("album_artist={album_artist}"),
    ]);
    if let Some(album) = album {
        args.push("-metadata".to_string());
        args.push(format!("album={album}"));
    }
    if let Some(year) = &metadata.year {
        args.push("-metadata".to_string());
        args.push(format!("date={year}"));
    }
    if let Some(genre) = &metadata.genre {
        args.push("-metadata".to_string());
        args.push(format!("genre={genre}"));
    }
    if let Some(track) = metadata.track {
        let value = if let Some(total) = metadata.track_total {
            format!("{track}/{total}")
        } else {
            track.to_string()
        };
        args.push("-metadata".to_string());
        args.push(format!("track={value}"));
    }
    if let Some(disc) = metadata.disc {
        args.push("-metadata".to_string());
        args.push(format!("disc={disc}"));
    }
    let temp = retag_temp_path(path, "retag");
    args.push(temp.to_string_lossy().to_string());
    let result = run_streamed(app_dir, &ffmpeg, &args, lang, tx).and_then(|_| {
        if fs::metadata(&temp).map(|meta| meta.len()).unwrap_or(0) < 1_000 {
            Err("ffmpeg не записал теги".to_string())
        } else {
            fs::rename(&temp, path).map_err(|ex| ex.to_string())
        }
    });
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result?;
    if let Some(jpeg) = cover {
        covers::save_cover(path, jpeg)?;
    }
    Ok(())
}

fn resolve_album(
    metadata_album: Option<&str>,
    existing_album: Option<&str>,
    title: &str,
) -> Option<String> {
    let title = title.trim();
    let album = metadata_album
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if title.is_empty() {
        return album.map(str::to_string);
    }
    if let Some(album) = album {
        if looks_like_single(album, title) {
            return Some(format!("{title}(single)"));
        }
        return Some(album.to_string());
    }
    match existing_album
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(existing) if !looks_like_single(existing, title) => None,
        _ => Some(format!("{title}(single)")),
    }
}

fn looks_like_single(album: &str, title: &str) -> bool {
    let mut stripped = album.trim().to_lowercase();
    for marker in [
        "(single)",
        "[single]",
        "( single )",
        "[ single ]",
        " - single",
    ] {
        if let Some(rest) = stripped.strip_suffix(marker) {
            stripped = rest.to_string();
            break;
        }
    }
    let stripped = normalise(&stripped);
    !stripped.is_empty() && stripped == normalise(title)
}

fn read_album_artist(path: &Path) -> Option<String> {
    let tagged = read_from_path(path).ok()?;
    let tag = tagged.primary_tag().or_else(|| tagged.first_tag())?;
    tag.get_string(ItemKey::AlbumArtist).map(str::to_string)
}

#[derive(Debug)]
struct Todo {
    line: String,
    status: String,
    url: String,
    found: String,
    score: Option<f64>,
}

#[derive(Default, Debug)]
struct ManualStats {
    downloaded: usize,
    deferred: usize,
    errors: usize,
}

fn run_manual_fix(app_dir: &Path, dir: &Path, cfg: &Config, lang: Lang, tx: &Sender<Event>) -> i32 {
    let report_path = app_dir.join("report.csv");
    let text = match fs::read_to_string(&report_path) {
        Ok(text) => text,
        Err(_) => {
            emit(
                tx,
                msg(
                    lang,
                    "Не найден report.csv — сначала запустите загрузку списка.",
                    "report.csv not found — run the list download first.",
                ),
            );
            return 0;
        }
    };
    let skipped = match fs::read_to_string(app_dir.join("manual_skipped.txt")) {
        Ok(text) => text.lines().map(str::to_string).collect(),
        Err(ex) if ex.kind() == std::io::ErrorKind::NotFound => HashSet::new(),
        Err(ex) => {
            emit(tx, format!("manual_skipped.txt: {ex}"));
            return 1;
        }
    };
    let dir = resolve_path(app_dir, dir);
    if let Err(ex) = fs::create_dir_all(&dir) {
        emit(tx, format!("{}: {ex}", dir.display()));
        return 1;
    }
    let todo = match build_todo(&text, &skipped, &dir) {
        Ok(todo) => todo,
        Err(ex) => {
            emit(tx, format!("report.csv: {ex}"));
            return 1;
        }
    };
    emit(
        tx,
        msg(
            lang,
            "Неинтерактивный режим: браузер не открывается, скачиваются только уверенные кандидаты.",
            "Non-interactive mode: no browser is opened; only confident candidates are downloaded.",
        ),
    );
    emit(
        tx,
        msg(
            lang,
            &format!("К разбору: {} треков (review/error/missing).", todo.len()),
            &format!("To review: {} tracks (review/error/missing).", todo.len()),
        ),
    );
    let mut log = match CsvAppender::open(app_dir.join("manual_log.csv"), &MANUAL_HEADER) {
        Ok(log) => log,
        Err(ex) => {
            emit(tx, format!("manual_log.csv: {ex}"));
            return 1;
        }
    };
    let mut stats = ManualStats::default();
    let total = todo.len();
    for (index, item) in todo.iter().enumerate() {
        let n = index + 1;
        emit(
            tx,
            format!("\n[{n}/{total}] {}   ({})", item.line, item.status),
        );
        let (artist, title) = split_line(&item.line);
        let candidates = manual_candidates(app_dir, item, &artist, &title, lang, tx);
        if candidates.is_empty() {
            stats.deferred += 1;
            emit(
                tx,
                msg(
                    lang,
                    "   уверенных кандидатов нет — оставлено на потом",
                    "   no confident candidate — left for later",
                ),
            );
            continue;
        }
        let mut downloaded = false;
        for (candidate, score) in candidates {
            emit(
                tx,
                format!(
                    "   [{}] {} | {:.0}% | {}",
                    candidate.source, candidate.title, score.total, candidate.url
                ),
            );
            let base = dir.join(safe_filename(&item.line));
            match download_track(
                cfg,
                app_dir,
                &base,
                &candidate.url,
                DownloadLimits {
                    min_duration: MIN_DUR,
                    max_duration: MAX_DUR,
                    min_bytes: 50_000,
                },
                lang,
                tx,
            ) {
                Err(ex) => {
                    stats.errors += 1;
                    emit(
                        tx,
                        msg(
                            lang,
                            &format!("   ОШИБКА скачивания: {ex}"),
                            &format!("   DOWNLOAD ERROR: {ex}"),
                        ),
                    );
                    let _ = log.row(&[
                        item.line.clone(),
                        "error".to_string(),
                        candidate.url.clone(),
                    ]);
                    continue;
                }
                Ok(path) => {
                    let yt_cover = pop_thumbnail(&base, cfg.cover_size());
                    let video = video_info(app_dir, &candidate.url).ok();
                    match collect_metadata(
                        cfg,
                        app_dir,
                        TrackQuery {
                            artist: &artist,
                            title: &title,
                            url: &candidate.url,
                        },
                        video,
                        cfg.cover_size(),
                        lang,
                        tx,
                    ) {
                        Ok((metadata, cover)) => {
                            if let Err(ex) = apply_metadata(
                                app_dir,
                                &path,
                                &metadata,
                                cover.or(yt_cover),
                                TrackNames {
                                    artist: &artist,
                                    title: &title,
                                },
                                lang,
                                tx,
                            ) {
                                emit(
                                    tx,
                                    msg(
                                        lang,
                                        &format!("   теги записать не удалось: {ex}"),
                                        &format!("   could not write tags: {ex}"),
                                    ),
                                );
                            }
                        }
                        Err(ex) => emit(
                            tx,
                            msg(
                                lang,
                                &format!("   метаданные: {ex}"),
                                &format!("   metadata: {ex}"),
                            ),
                        ),
                    }
                    if let Err(ex) = log.row(&[
                        item.line.clone(),
                        "downloaded".to_string(),
                        candidate.url.clone(),
                    ]) {
                        emit(tx, format!("manual_log.csv: {ex}"));
                        return 1;
                    }
                    stats.downloaded += 1;
                    downloaded = true;
                    emit(
                        tx,
                        msg(
                            lang,
                            &format!("   готово: {}", file_name(&path)),
                            &format!("   done: {}", file_name(&path)),
                        ),
                    );
                    break;
                }
            }
        }
        if !downloaded {
            stats.deferred += 1;
        }
    }
    emit(
        tx,
        msg(
            lang,
            &format!("\nИтог: {stats:?}"),
            &format!("\nSummary: {stats:?}"),
        ),
    );
    if stats.errors > 0 { 1 } else { 0 }
}

fn manual_candidates(
    app_dir: &Path,
    item: &Todo,
    artist: &str,
    title: &str,
    lang: Lang,
    tx: &Sender<Event>,
) -> Vec<(SearchCandidate, CandidateScore)> {
    let mut candidates = Vec::new();
    let mut seen = HashSet::new();
    if !item.url.is_empty() {
        seen.insert(item.url.clone());
        candidates.push(SearchCandidate {
            source: "из отчёта".to_string(),
            title: if item.found.is_empty() {
                "?".to_string()
            } else {
                item.found.clone()
            },
            channel: String::new(),
            duration: None,
            url: item.url.clone(),
        });
    }
    for (prefix, label, count) in [("ytsearch", "YouTube", 6), ("scsearch", "SoundCloud", 4)] {
        let query = format!("{prefix}{count}:{}", query_text(artist, title));
        match search_source(app_dir, &query) {
            Ok(found) => {
                for candidate in found {
                    if seen.insert(candidate.url.clone()) {
                        candidates.push(candidate);
                    }
                }
            }
            Err(ex) => emit(
                tx,
                msg(
                    lang,
                    &format!("{label}: поиск не удался ({ex})"),
                    &format!("{label}: search failed ({ex})"),
                ),
            ),
        }
    }
    let mut accepted: Vec<(SearchCandidate, CandidateScore)> = candidates
        .into_iter()
        .filter_map(|candidate| {
            let computed = score_candidate(&candidate, artist, title);
            if candidate.source == "из отчёта" && item.score.is_some_and(|score| score >= THRESHOLD)
            {
                let total = item.score.unwrap_or(THRESHOLD);
                Some((
                    candidate,
                    CandidateScore {
                        total,
                        title: TITLE_ACCEPT_MIN,
                        artist: ARTIST_ACCEPT_MIN,
                    },
                ))
            } else {
                computed
                    .filter(|score| score.accepted())
                    .map(|score| (candidate, score))
            }
        })
        .collect();
    accepted.sort_by(|(a, a_score), (b, b_score)| {
        b_score
            .total
            .total_cmp(&a_score.total)
            .then_with(|| source_rank(&a.source).cmp(&source_rank(&b.source)))
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| a.url.cmp(&b.url))
    });
    accepted
}

fn source_rank(source: &str) -> u8 {
    match source {
        "из отчёта" => 0,
        "YouTube" => 1,
        "SoundCloud" => 2,
        _ => 3,
    }
}

fn build_todo(report: &str, skipped: &HashSet<String>, dir: &Path) -> Result<Vec<Todo>, String> {
    let rows = parse_csv(report)?;
    let header = rows
        .first()
        .ok_or_else(|| "пустой report.csv".to_string())?;
    let columns: HashMap<&str, usize> = header
        .iter()
        .enumerate()
        .map(|(index, name)| (name.as_str(), index))
        .collect();
    let query_column = *columns
        .get("запрос")
        .ok_or_else(|| "нет столбца «запрос»".to_string())?;
    let status_column = *columns
        .get("статус")
        .ok_or_else(|| "нет столбца «статус»".to_string())?;
    let url_column = columns.get("ссылка").copied();
    let found_column = columns.get("найдено").copied();
    let score_column = columns.get("оценка").copied();
    let mut order = Vec::<String>::new();
    let mut latest = HashMap::<String, Vec<String>>::new();
    for row in rows.iter().skip(1) {
        let Some(line) = row.get(query_column) else {
            continue;
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if !latest.contains_key(line) {
            order.push(line.to_string());
        }
        latest.insert(line.to_string(), row.clone());
    }
    let mut todo = Vec::new();
    for line in order {
        if skipped.contains(&line) {
            continue;
        }
        let row = &latest[&line];
        let status = row
            .get(status_column)
            .map(String::as_str)
            .unwrap_or_default();
        if !matches!(status, "review" | "error" | "missing") {
            continue;
        }
        if find_existing(&dir.join(safe_filename(&line))).is_some() {
            continue;
        }
        todo.push(Todo {
            line,
            status: status.to_string(),
            url: url_column
                .and_then(|column| row.get(column))
                .map(|value| value.trim().to_string())
                .unwrap_or_default(),
            found: found_column
                .and_then(|column| row.get(column))
                .cloned()
                .unwrap_or_default(),
            score: score_column
                .and_then(|column| row.get(column))
                .and_then(|value| value.trim().parse::<f64>().ok())
                .filter(|score| score.is_finite()),
        });
    }
    Ok(todo)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinkMode {
    Download,
    Replace,
}

#[derive(Debug, Clone)]
struct LinkCommand {
    mode: LinkMode,
    url: String,
    name: Option<String>,
}

#[derive(Default, Debug)]
struct LinkStats {
    downloaded: usize,
    replaced: usize,
    errors: usize,
}

fn run_replace_live(
    app_dir: &Path,
    dir: &Path,
    cfg: &Config,
    lang: Lang,
    tx: &Sender<Event>,
) -> i32 {
    let path = app_dir.join("links.txt");
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(ex) if ex.kind() == std::io::ErrorKind::NotFound => {
            emit(
                tx,
                msg(
                    lang,
                    "Создайте links.txt: URL — скачать; URL | Имя — скачать с именем; URL => Имя — заменить.",
                    "Create links.txt: URL — download; URL | Name — named download; URL => Name — replace.",
                ),
            );
            return 0;
        }
        Err(ex) => {
            emit(tx, format!("{}: {ex}", path.display()));
            return 1;
        }
    };
    let dir = resolve_path(app_dir, dir);
    if let Err(ex) = fs::create_dir_all(&dir) {
        emit(tx, format!("{}: {ex}", dir.display()));
        return 1;
    }
    emit(
        tx,
        msg(
            lang,
            "Неинтерактивный режим: ссылки читаются из links.txt; замена требует точного имени файла.",
            "Non-interactive mode: links come from links.txt; replacement requires an exact filename.",
        ),
    );
    let mut download_log =
        match CsvAppender::open(app_dir.join("download_log.csv"), &DOWNLOAD_HEADER) {
            Ok(log) => log,
            Err(ex) => {
                emit(tx, format!("download_log.csv: {ex}"));
                return 1;
            }
        };
    let mut replace_log = match CsvAppender::open(app_dir.join("replace_log.csv"), &REPLACE_HEADER)
    {
        Ok(log) => log,
        Err(ex) => {
            emit(tx, format!("replace_log.csv: {ex}"));
            return 1;
        }
    };
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect();
    let mut stats = LinkStats::default();
    let total = lines.len();
    for (index, line) in lines.iter().enumerate() {
        let n = index + 1;
        let command = match parse_link_line(line) {
            Ok(command) => command,
            Err(ex) => {
                stats.errors += 1;
                emit(tx, format!("[{n}/{total}] {ex}"));
                continue;
            }
        };
        let result = match command.mode {
            LinkMode::Download => {
                download_by_link(app_dir, &dir, cfg, &command, lang, tx, &mut download_log)
            }
            LinkMode::Replace => {
                replace_by_link(app_dir, &dir, cfg, &command, lang, tx, &mut replace_log)
            }
        };
        match result {
            Ok(()) => match command.mode {
                LinkMode::Download => stats.downloaded += 1,
                LinkMode::Replace => stats.replaced += 1,
            },
            Err(ex) => {
                stats.errors += 1;
                emit(
                    tx,
                    msg(
                        lang,
                        &format!("[{n}/{total}] ОШИБКА: {ex}"),
                        &format!("[{n}/{total}] ERROR: {ex}"),
                    ),
                );
            }
        }
    }
    emit(
        tx,
        msg(
            lang,
            &format!("\nИтог: {stats:?}"),
            &format!("\nSummary: {stats:?}"),
        ),
    );
    if stats.errors > 0 { 1 } else { 0 }
}

fn parse_link_line(line: &str) -> Result<LinkCommand, String> {
    let line = line.trim();
    if let Some((url, target)) = line.split_once("=>") {
        let target = target.trim();
        if target.is_empty() {
            return Err("после => нужно имя заменяемого трека".to_string());
        }
        return Ok(LinkCommand {
            mode: LinkMode::Replace,
            url: checked_url(url)?,
            name: Some(target.to_string()),
        });
    }
    if let Some((url, name)) = line.split_once('|') {
        let name = name.trim();
        if name.is_empty() {
            return Err("после | нужно имя трека".to_string());
        }
        return Ok(LinkCommand {
            mode: LinkMode::Download,
            url: checked_url(url)?,
            name: Some(name.to_string()),
        });
    }
    Ok(LinkCommand {
        mode: LinkMode::Download,
        url: checked_url(line)?,
        name: None,
    })
}

fn checked_url(url: &str) -> Result<String, String> {
    let url = url.trim();
    if url.starts_with("http://") || url.starts_with("https://") {
        Ok(url.to_string())
    } else {
        Err("нужна ссылка, начинающаяся с http:// или https://".to_string())
    }
}

fn download_by_link(
    app_dir: &Path,
    dir: &Path,
    cfg: &Config,
    command: &LinkCommand,
    lang: Lang,
    tx: &Sender<Event>,
    log: &mut CsvAppender,
) -> Result<(), String> {
    let info = match video_info(app_dir, &command.url) {
        Ok(info) => info,
        Err(ex) => {
            emit(
                tx,
                msg(
                    lang,
                    &format!("   данные по ссылке недоступны: {ex}"),
                    &format!("   link metadata unavailable: {ex}"),
                ),
            );
            VideoInfo::default()
        }
    };
    if !info.title.is_empty() || !info.channel.is_empty() || info.duration.is_some() {
        emit(
            tx,
            msg(
                lang,
                &format!("   Видео: {}", info.display_line()),
                &format!("   Video: {}", info.display_line()),
            ),
        );
    }
    let name = command.name.clone().unwrap_or_else(|| info.guess_name());
    if name.trim().is_empty() {
        return Err("имя не задано и не определяется по данным видео".to_string());
    }
    let (artist, title) = split_line(&name);
    let base = dir.join(safe_filename(&name));
    if let Some(existing) = find_existing(&base) {
        return Err(format!(
            "файл уже есть: {} (используйте => для замены)",
            file_name(&existing)
        ));
    }
    let path = match download_track(
        cfg,
        app_dir,
        &base,
        &command.url,
        DownloadLimits {
            min_duration: 1.0,
            max_duration: f64::MAX,
            min_bytes: 1_000,
        },
        lang,
        tx,
    ) {
        Ok(path) => path,
        Err(ex) => {
            remove_download_artifacts(&base);
            return Err(ex);
        }
    };
    let yt_cover = pop_thumbnail(&base, cfg.cover_size());
    let video = if info.title.is_empty() && info.channel.is_empty() {
        None
    } else {
        Some(info)
    };
    match collect_metadata(
        cfg,
        app_dir,
        TrackQuery {
            artist: &artist,
            title: &title,
            url: &command.url,
        },
        video,
        cfg.cover_size(),
        lang,
        tx,
    ) {
        Ok((metadata, cover)) => {
            if let Err(ex) = apply_metadata(
                app_dir,
                &path,
                &metadata,
                cover.or(yt_cover),
                TrackNames {
                    artist: &artist,
                    title: &title,
                },
                lang,
                tx,
            ) {
                emit(
                    tx,
                    msg(
                        lang,
                        &format!("   теги записать не удалось: {ex}"),
                        &format!("   could not write tags: {ex}"),
                    ),
                );
            }
        }
        Err(ex) => emit(
            tx,
            msg(
                lang,
                &format!("   метаданные: {ex}"),
                &format!("   metadata: {ex}"),
            ),
        ),
    }
    log.row(&[file_name(&path), command.url.clone()])?;
    emit(
        tx,
        msg(
            lang,
            &format!("   скачано: {}", file_name(&path)),
            &format!("   downloaded: {}", file_name(&path)),
        ),
    );
    Ok(())
}

fn replace_by_link(
    app_dir: &Path,
    dir: &Path,
    cfg: &Config,
    command: &LinkCommand,
    lang: Lang,
    tx: &Sender<Event>,
    log: &mut CsvAppender,
) -> Result<(), String> {
    let info = match video_info(app_dir, &command.url) {
        Ok(info) => info,
        Err(ex) => {
            emit(
                tx,
                msg(
                    lang,
                    &format!("   данные по ссылке недоступны: {ex}"),
                    &format!("   link metadata unavailable: {ex}"),
                ),
            );
            VideoInfo::default()
        }
    };
    if !info.title.is_empty() || !info.channel.is_empty() || info.duration.is_some() {
        emit(
            tx,
            msg(
                lang,
                &format!("   Видео: {}", info.display_line()),
                &format!("   Video: {}", info.display_line()),
            ),
        );
    }
    let requested = command
        .name
        .as_deref()
        .ok_or_else(|| "для замены нужно имя после =>".to_string())?;
    let target = resolve_exact_target(dir, requested)?;
    let staging = TempDir::new(dir, "_replace_tmp")?;
    let base = staging.path.join("new");
    let new = download_track(
        cfg,
        app_dir,
        &base,
        &command.url,
        DownloadLimits {
            min_duration: 1.0,
            max_duration: f64::MAX,
            min_bytes: 1_000,
        },
        lang,
        tx,
    )?;
    pop_thumbnail(&base, cfg.cover_size());
    let new_len = probe_duration(app_dir, &new).unwrap_or(0.0);
    let old_len = probe_duration(app_dir, &target).unwrap_or(0.0);
    let tagged = append_extension(&staging.path.join("tagged"), &extension_of(&new));
    preserve_tags_and_cover(&target, &new, &tagged, lang, tx)?;
    validate_audio(app_dir, &tagged, 1.0, f64::MAX, 1_000)?;
    let old_cover = covers::load_cover(&target);
    let new_cover = covers::load_cover(&tagged);
    if old_cover.is_some() && new_cover.is_none() {
        return Err("обложка не перенеслась; старый файл не тронут".to_string());
    }
    let dest = install_replacement(app_dir, &target, &tagged)?;
    log.row(&[
        file_name(&dest),
        command.url.clone(),
        old_len.trunc().to_string(),
        new_len.trunc().to_string(),
    ])?;
    emit(
        tx,
        msg(
            lang,
            &format!(
                "   заменено: {} ({} → {})",
                file_name(&dest),
                format_duration(Some(old_len), false),
                format_duration(Some(new_len), false)
            ),
            &format!(
                "   replaced: {} ({} → {})",
                file_name(&dest),
                format_duration(Some(old_len), false),
                format_duration(Some(new_len), false)
            ),
        ),
    );
    Ok(())
}

fn resolve_exact_target(dir: &Path, requested: &str) -> Result<PathBuf, String> {
    let requested = strip_audio_suffix(requested.trim());
    if requested.is_empty() {
        return Err("пустое имя заменяемого трека".to_string());
    }
    let direct: Vec<PathBuf> = [".m4a", ".mp3"]
        .into_iter()
        .map(|ext| append_extension(&dir.join(safe_filename(requested)), ext))
        .filter(|path| path.is_file())
        .collect();
    match direct.as_slice() {
        [path] => return Ok(path.clone()),
        [] => {}
        _ => return Err(format!("неоднозначное имя: {requested}")),
    }
    let key = normalise(requested);
    let matches: Vec<PathBuf> = covers::list_audio(dir)
        .into_iter()
        .filter(|path| normalise(file_stem(path)) == key)
        .collect();
    match matches.as_slice() {
        [path] => Ok(path.clone()),
        [] => Err(format!("не найден файл с точным именем: {requested}")),
        _ => Err(format!("неоднозначное имя: {requested}")),
    }
}

fn preserve_tags_and_cover(
    old: &Path,
    new: &Path,
    target: &Path,
    lang: Lang,
    tx: &Sender<Event>,
) -> Result<(), String> {
    emit(
        tx,
        msg(
            lang,
            "   переношу теги и обложку…",
            "   copying tags and cover…",
        ),
    );
    fs::copy(new, target).map_err(|ex| format!("{}: {ex}", target.display()))?;
    if let Some(fields) = tags::read(old) {
        tags::write(target, &fields)?;
    }
    if let Some(cover) = covers::load_cover(old) {
        covers::save_cover(target, cover)?;
    }
    if !target.is_file() || fs::metadata(target).map(|meta| meta.len()).unwrap_or(0) < 1_000 {
        return Err("не удалось подготовить файл с перенесёнными тегами".to_string());
    }
    Ok(())
}

fn install_replacement(app_dir: &Path, old: &Path, new: &Path) -> Result<PathBuf, String> {
    let dest = old.with_extension(extension_of(new));
    if dest != old && dest.exists() {
        return Err(format!("цель уже существует: {}", dest.display()));
    }
    let backup_dir = app_dir.join("replaced_backup");
    fs::create_dir_all(&backup_dir).map_err(|ex| ex.to_string())?;
    let backup = unique_backup_path(&backup_dir, old);
    let old_size = fs::metadata(old)
        .map(|meta| meta.len())
        .map_err(|ex| ex.to_string())?;
    let copied = fs::copy(old, &backup).map_err(|ex| ex.to_string())?;
    if copied != old_size {
        let _ = fs::remove_file(&backup);
        return Err("резервная копия неполная".to_string());
    }
    fs::remove_file(old).map_err(|ex| ex.to_string())?;
    if let Err(ex) = fs::rename(new, &dest) {
        let restored = fs::copy(&backup, old);
        return match restored {
            Ok(_) => Err(format!("{ex}; старый файл восстановлен")),
            Err(restore_error) => Err(format!(
                "{ex}; не удалось восстановить старый файл ({restore_error}); резервная копия: {}",
                backup.display()
            )),
        };
    }
    Ok(dest)
}

fn unique_backup_path(dir: &Path, old: &Path) -> PathBuf {
    let original = dir.join(file_name(old));
    if !original.exists() {
        return original;
    }
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let stem = file_stem(old);
    let ext = extension_of(old);
    for _ in 0..100 {
        let candidate = dir.join(format!(
            "{stem}.{timestamp}.{}{ext}",
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(format!(
        "{stem}.{timestamp}.{}{ext}",
        TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ))
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(parent: &Path, prefix: &str) -> Result<Self, String> {
        for _ in 0..100 {
            let path = parent.join(format!(
                ".{prefix}_{}_{}",
                std::process::id(),
                TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self { path }),
                Err(ex) if ex.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(ex) => return Err(ex.to_string()),
            }
        }
        Err("не удалось создать временную папку".to_string())
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct CsvAppender {
    file: File,
}

impl CsvAppender {
    fn open(path: PathBuf, header: &[&str]) -> Result<Self, String> {
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|ex| ex.to_string())?;
        let needs_header = file.metadata().map(|meta| meta.len()).unwrap_or(0) == 0;
        if needs_header {
            file.write_all(&[0xEF, 0xBB, 0xBF])
                .map_err(|ex| ex.to_string())?;
        }
        let mut appender = Self { file };
        if needs_header {
            let header: Vec<String> = header.iter().map(|value| (*value).to_string()).collect();
            appender.write_record(&header)?;
        }
        Ok(appender)
    }

    fn row(&mut self, fields: &[String]) -> Result<(), String> {
        self.write_record(fields)
    }

    fn write_record(&mut self, fields: &[String]) -> Result<(), String> {
        self.file
            .write_all(csv_record(fields).as_bytes())
            .map_err(|ex| ex.to_string())?;
        self.file.flush().map_err(|ex| ex.to_string())
    }
}

fn csv_record(fields: &[String]) -> String {
    let mut record = String::new();
    for (index, field) in fields.iter().enumerate() {
        if index > 0 {
            record.push(',');
        }
        if field
            .chars()
            .any(|ch| matches!(ch, ',' | '"' | '\r' | '\n'))
        {
            record.push('"');
            record.push_str(&field.replace('"', "\"\""));
            record.push('"');
        } else {
            record.push_str(field);
        }
    }
    record.push('\n');
    record
}

fn parse_csv(text: &str) -> Result<Vec<Vec<String>>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let chars: Vec<char> = text.chars().collect();
    let mut rows = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        let mut row = Vec::new();
        let mut field = String::new();
        let mut quoted = false;
        loop {
            if index >= chars.len() {
                if quoted {
                    return Err("незакрытая кавычка в CSV".to_string());
                }
                if !row.is_empty() || !field.is_empty() {
                    row.push(field);
                    rows.push(row);
                }
                break;
            }
            let ch = chars[index];
            if quoted {
                if ch == '"' {
                    if chars.get(index + 1) == Some(&'"') {
                        field.push('"');
                        index += 2;
                    } else {
                        quoted = false;
                        index += 1;
                    }
                } else {
                    field.push(ch);
                    index += 1;
                }
                continue;
            }
            match ch {
                '"' if field.is_empty() => {
                    quoted = true;
                    index += 1;
                }
                ',' => {
                    row.push(std::mem::take(&mut field));
                    index += 1;
                }
                '\r' | '\n' => {
                    if ch == '\r' && chars.get(index + 1) == Some(&'\n') {
                        index += 2;
                    } else {
                        index += 1;
                    }
                    row.push(field);
                    rows.push(row);
                    break;
                }
                _ => {
                    field.push(ch);
                    index += 1;
                }
            }
        }
    }
    Ok(rows)
}

fn pick_list_file(app_dir: &Path) -> Option<PathBuf> {
    let current = app_dir.join("current_list.txt");
    if current.is_file() {
        return Some(current);
    }
    let fallback = app_dir.join("my_music_list.txt");
    fallback.is_file().then_some(fallback)
}

fn parse_list(text: &str) -> Vec<String> {
    text.strip_prefix('\u{feff}')
        .unwrap_or(text)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}

fn split_line(line: &str) -> (String, String) {
    if let Some((artist, title)) = line.split_once(" - ") {
        (artist.trim().to_string(), title.trim().to_string())
    } else {
        (String::new(), line.trim().to_string())
    }
}

fn safe_filename(line: &str) -> String {
    let mut name: String = line
        .chars()
        .map(|ch| match ch {
            '\\' | '/' | ':' | '*' | '"' | '<' | '>' | '|' | '?' => ' ',
            ch if ch.is_control() => ' ',
            ch => ch,
        })
        .collect();
    name = collapse_spaces(&name);
    name = name
        .trim_matches(|ch: char| ch == '.' || ch.is_whitespace())
        .to_string();
    if name.chars().count() > MAX_FILENAME_LEN {
        name = name.chars().take(MAX_FILENAME_LEN).collect();
        name = name
            .trim_end_matches(|ch: char| ch == '.' || ch.is_whitespace())
            .to_string();
    }
    if name.is_empty() {
        "track".to_string()
    } else {
        name
    }
}

fn find_existing(base: &Path) -> Option<PathBuf> {
    [".m4a", ".mp3"]
        .into_iter()
        .map(|ext| append_extension(base, ext))
        .find(|path| path.is_file())
}

fn append_extension(base: &Path, extension: &str) -> PathBuf {
    let mut value = base.as_os_str().to_os_string();
    value.push(extension);
    PathBuf::from(value)
}

fn extension_of(path: &Path) -> String {
    path.extension()
        .map(|extension| format!(".{}", extension.to_string_lossy()))
        .unwrap_or_default()
}

fn strip_audio_suffix(name: &str) -> &str {
    let lower = name.to_lowercase();
    for suffix in [".m4a", ".mp3"] {
        if lower.ends_with(suffix) {
            return &name[..name.len() - suffix.len()];
        }
    }
    name
}

fn retag_temp_path(path: &Path, marker: &str) -> PathBuf {
    path.with_file_name(format!(
        "{}.__{marker}{}",
        file_stem(path),
        extension_of(path)
    ))
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default()
}

fn file_stem(path: &Path) -> &str {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("")
}

fn resolve_path(base: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    }
}

fn find_tool(app_dir: &Path, name: &str) -> Option<PathBuf> {
    for dir in [app_dir.join("tools").join("bin"), app_dir.join("bin")] {
        for ext in ["exe", "cmd", "bat", ""] {
            let candidate = if ext.is_empty() {
                dir.join(name)
            } else {
                dir.join(format!("{name}.{ext}"))
            };
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    env::which(name)
}

fn leading_year(text: &str) -> Option<String> {
    text.get(..4)
        .filter(|year| year.bytes().all(|byte| byte.is_ascii_digit()))
        .map(str::to_string)
}

fn strip_topic_suffix(channel: &str) -> Option<&str> {
    let trimmed = channel.trim_end();
    if trimmed.to_lowercase().ends_with(" - topic") {
        Some(trimmed[..trimmed.len() - " - topic".len()].trim_end())
    } else {
        None
    }
}

fn format_duration(duration: Option<f64>, unknown: bool) -> String {
    let Some(duration) = duration.filter(|value| *value > 0.0) else {
        return if unknown {
            "?:??".to_string()
        } else {
            "0:00".to_string()
        };
    };
    let seconds = duration.trunc() as i64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn emit(tx: &Sender<Event>, text: impl Into<String>) {
    let _ = tx.send(Event::Line(text.into()));
}

fn msg(lang: Lang, ru: &str, en: &str) -> String {
    if lang.is_ru() {
        ru.to_string()
    } else {
        en.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_parser_handles_bom_blanks_and_whitespace() {
        assert_eq!(
            parse_list("\u{feff}  Artist - One  \r\n\r\nTitle Only\n  \n"),
            vec!["Artist - One", "Title Only"]
        );
    }

    #[test]
    fn split_line_uses_only_the_first_separator() {
        assert_eq!(split_line("A - B - C"), ("A".into(), "B - C".into()));
        assert_eq!(split_line("Title"), (String::new(), "Title".into()));
    }

    #[test]
    fn filenames_are_windows_safe_and_limited() {
        assert_eq!(safe_filename("  AC/DC: Song?  "), "AC DC Song");
        assert_eq!(safe_filename(".."), "track");
        assert_eq!(
            safe_filename(&"я".repeat(200)).chars().count(),
            MAX_FILENAME_LEN
        );
        assert_eq!(safe_filename("100% Title"), "100% Title");
    }

    #[test]
    fn csv_parser_handles_quotes_commas_and_newlines() {
        let parsed = parse_csv(
            "\u{feff}a,b,\"quoted\"\r\n1,\"x,y\",\"say \"\"hi\"\"\"\n2,\"line1\nline2\",z\n",
        )
        .unwrap();
        assert_eq!(parsed[0], ["a", "b", "quoted"]);
        assert_eq!(parsed[1], ["1", "x,y", "say \"hi\""]);
        assert_eq!(parsed[2], ["2", "line1\nline2", "z"]);
        assert!(parse_csv("a,\"unfinished").is_err());
    }

    #[test]
    fn csv_writer_escapes_quotes_and_separators() {
        assert_eq!(
            csv_record(&["a,b".into(), "say \"hi\"".into(), "line\n2".into()]),
            "\"a,b\",\"say \"\"hi\"\"\",\"line\n2\"\n"
        );
    }

    #[test]
    fn report_uses_latest_status_and_original_order() {
        let report = concat!(
            "#,запрос,статус,источник,оценка,найдено,ссылка,теги из\n",
            "1,Artist - One,review,YouTube,65,One,https://one,\n",
            "2,Artist - Two,missing,,,,,\n",
            "3,Artist - One,error,YouTube,90,One,https://one,\n",
        );
        let skipped = HashSet::new();
        let todo = build_todo(report, &skipped, Path::new("missing-test-folder")).unwrap();
        assert_eq!(todo.len(), 2);
        assert_eq!(todo[0].line, "Artist - One");
        assert_eq!(todo[0].status, "error");
        assert_eq!(todo[1].line, "Artist - Two");
        assert_eq!(todo[1].status, "missing");
    }

    #[test]
    fn exact_match_is_accepted_and_live_penalty_is_applied() {
        let candidate = SearchCandidate {
            source: "YouTube".into(),
            title: "Tender Sugar".into(),
            channel: "Akira Yamaoka - Topic".into(),
            duration: Some(180.0),
            url: "https://example.test/one".into(),
        };
        let score = score_candidate(&candidate, "Akira Yamaoka", "Tender Sugar").unwrap();
        assert!(score.accepted(), "{score:?}");
        assert!(score.total >= 100.0, "topic bonus: {score:?}");

        let live = SearchCandidate {
            title: "Tender Sugar Live".into(),
            ..candidate
        };
        let score = score_candidate(&live, "Akira Yamaoka", "Tender Sugar").unwrap();
        assert!(!score.accepted(), "live must be penalised: {score:?}");
    }

    #[test]
    fn impossible_duration_is_rejected() {
        let candidate = SearchCandidate {
            source: "YouTube".into(),
            title: "Song".into(),
            channel: "Artist".into(),
            duration: Some(10.0),
            url: "https://example.test".into(),
        };
        assert!(score_candidate(&candidate, "Artist", "Song").is_none());
    }

    #[test]
    fn fuzzy_helpers_ignore_order_case_and_punctuation() {
        assert_eq!(normalise("Ёлка, Песня!"), "елка песня");
        assert_eq!(token_sort_ratio("Tender Sugar", "sugar tender"), 1.0);
        assert!(partial_ratio("Yamaoka", "Akira Yamaoka Topic") > 0.9);
        assert!(ratio("abc", "xyz") < 0.2, "ratio={}", ratio("abc", "xyz"));
    }

    #[test]
    fn native_aac_uses_a_different_format_order() {
        let mut cfg = Config::default();
        assert_eq!(
            format_attempts(&cfg),
            ["bestaudio[ext=m4a]/bestaudio", "bestaudio/best"]
        );
        cfg.audio_preset = "mp3_192".into();
        assert_eq!(
            format_attempts(&cfg),
            ["bestaudio/best", "bestaudio[ext=m4a]/bestaudio"]
        );
    }

    #[test]
    fn output_template_escapes_literal_percent() {
        assert_eq!(
            output_template(Path::new("C:/music/100% Title")),
            "C:/music/100%% Title.%(ext)s"
        );
    }

    #[test]
    fn video_info_and_name_guess_match_python_rules() {
        let json: Value = serde_json::from_str(
            r#"{"artist":"Artist","track":"Song","title":"Video","channel":"Channel - Topic","duration":123,"release_year":2024,"track_number":2}"#,
        )
        .unwrap();
        let info = VideoInfo::from_json(&json);
        assert_eq!(info.guess_name(), "Artist - Song");
        assert_eq!(info.year().as_deref(), Some("2024"));
        assert_eq!(info.track_number, Some(2));
        assert_eq!(format_duration(info.duration, false), "2:03");

        let topic = VideoInfo {
            title: "Song".into(),
            channel: "Artist - Topic".into(),
            ..VideoInfo::default()
        };
        assert_eq!(topic.guess_name(), "Artist - Song");
    }

    #[test]
    fn singles_are_normalised_without_overwriting_real_albums() {
        assert!(looks_like_single("Song (Single)", "song"));
        assert!(looks_like_single("Song - single", "Song"));
        assert!(!looks_like_single("Album", "Song"));
        assert_eq!(
            resolve_album(Some("Song"), None, "Song"),
            Some("Song(single)".into())
        );
        assert_eq!(resolve_album(None, Some("Real Album"), "Song"), None);
        assert_eq!(
            resolve_album(None, None, "Song"),
            Some("Song(single)".into())
        );
    }

    #[test]
    fn metadata_merge_keeps_field_and_genre_priorities() {
        let sources = [
            MetaSource {
                source: "MusicBrainz",
                album: Some("MB Album".into()),
                artist: Some("Album Artist".into()),
                year: Some("2004".into()),
                genre: Some("MB genre".into()),
                cover_url: Some("https://cover".into()),
                ..MetaSource::default()
            },
            MetaSource {
                source: "Last.fm",
                genre: Some("Rock".into()),
                album: Some("LF Album".into()),
                ..MetaSource::default()
            },
        ];
        let merged = merge_metadata(&sources);
        assert_eq!(merged.album.as_deref(), Some("MB Album"));
        assert_eq!(merged.genre.as_deref(), Some("Rock"));
        assert_eq!(merged.sources, ["MusicBrainz", "Last.fm"]);
        assert_eq!(merged.cover_url.as_deref(), Some("https://cover"));
    }

    #[test]
    fn link_directives_are_unambiguous() {
        assert_eq!(
            parse_link_line("https://example.test/watch").unwrap().mode,
            LinkMode::Download
        );
        let named = parse_link_line("https://example.test/watch | Artist - Song").unwrap();
        assert_eq!(named.mode, LinkMode::Download);
        assert_eq!(named.name.as_deref(), Some("Artist - Song"));
        let replace = parse_link_line("https://example.test/watch => Artist - Song").unwrap();
        assert_eq!(replace.mode, LinkMode::Replace);
        assert_eq!(replace.name.as_deref(), Some("Artist - Song"));
        assert!(parse_link_line("ftp://example.test").is_err());
        assert!(parse_link_line("https://example.test =>").is_err());
    }

    #[test]
    fn appending_extension_preserves_dots_in_names() {
        assert_eq!(
            append_extension(Path::new("music/Artist - Song v1.2"), ".m4a"),
            PathBuf::from("music/Artist - Song v1.2.m4a")
        );
    }
}
