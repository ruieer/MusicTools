//! Обогащение треков: теги и обложка из сети (MusicBrainz → Spotify → Deezer → Last.fm).
//!
//! Для каждого файла: сначала обложка приводится к выбранному размеру, затем по
//! имеющимся в теге исполнителю и названию ищутся альбом, год, жанр и обложка.

use std::path::PathBuf;
use std::time::SystemTime;

use crate::covers;
use crate::i18n::Lang;
use crate::job::{Event, Job};
use crate::meta;
use crate::tags;

#[derive(Default, Debug, PartialEq, Eq)]
pub struct EnrichStats {
    pub files: usize,
    pub enriched: usize,
    pub covers: usize,
    pub skipped: usize,
    pub errors: usize,
}

pub fn enrich_job(
    dir: PathBuf,
    size: u32,
    keys: meta::Keys,
    lang: Lang,
    since: Option<SystemTime>,
) -> Job {
    let ru = lang.is_ru();
    Job::work(move |tx| {
        let files: Vec<PathBuf> = covers::list_audio(&dir)
            .into_iter()
            .filter(|path| newer_than(path, since))
            .collect();
        let total = files.len();
        let _ = tx.send(Event::Line(match (ru, since.is_some()) {
            (true, true) => format!("Новые треки: {total} файлов"),
            (true, false) => format!("Теги и обложки: {total} файлов"),
            (false, true) => format!("New tracks: {total} files"),
            (false, false) => format!("Tags and covers: {total} files"),
        }));
        if total == 0 {
            return 0;
        }
        let stats = enrich_all(&files, size, &keys, lang, &|n, total, text| {
            let _ = tx.send(Event::Line(format!("[{n}/{total}] {text}")));
        });
        let summary = if ru {
            format!(
                "Обновлено: {}, обложек: {}, пропущено: {}, ошибок: {}",
                stats.enriched, stats.covers, stats.skipped, stats.errors
            )
        } else {
            format!(
                "Updated: {}, covers: {}, skipped: {}, errors: {}",
                stats.enriched, stats.covers, stats.skipped, stats.errors
            )
        };
        let _ = tx.send(Event::Line(summary));
        if stats.errors > 0 { 1 } else { 0 }
    })
}

pub fn enrich_all<F>(
    files: &[PathBuf],
    size: u32,
    keys: &meta::Keys,
    lang: Lang,
    report: &F,
) -> EnrichStats
where
    F: Fn(usize, usize, &str),
{
    let ru = lang.is_ru();
    let total = files.len();
    let mut stats = EnrichStats {
        files: total,
        ..EnrichStats::default()
    };
    for (index, path) in files.iter().enumerate() {
        let n = index + 1;
        let name = file_name(path);
        // обложка нужного размера — даже если метаданных не нашлось
        let _ = covers::fix_all(std::slice::from_ref(path), size, &|_, _, _| {});

        let Some(fields) = tags::read(path) else {
            stats.skipped += 1;
            report(
                n,
                total,
                &format!("{}: {name}", if ru { "нет тега" } else { "no tag" }),
            );
            continue;
        };
        let (Some(artist), Some(title)) = (fields.artist.clone(), fields.title.clone()) else {
            stats.skipped += 1;
            report(
                n,
                total,
                &format!(
                    "{}: {name}",
                    if ru {
                        "нет исполнителя/названия"
                    } else {
                        "no artist/title"
                    }
                ),
            );
            continue;
        };

        let found = meta::lookup(keys, &artist, &title, &mut |line| report(n, total, &line));
        if found.is_empty() {
            stats.skipped += 1;
            continue;
        }

        let merged = tags::Fields {
            title: found.title.clone().or(fields.title.clone()),
            artist: found.artist.clone().or(fields.artist.clone()),
            album: found.album.clone().or(fields.album.clone()),
            year: found
                .year
                .as_deref()
                .and_then(|year| year.parse::<u32>().ok())
                .or(fields.year),
            genre: found.genre.clone().or(fields.genre.clone()),
        };
        let mut message = String::new();
        if merged != fields {
            match tags::write(path, &merged) {
                Ok(()) => {
                    stats.enriched += 1;
                    message = format!(
                        "{}: {name}",
                        if ru {
                            "теги обновлены"
                        } else {
                            "tags updated"
                        }
                    );
                }
                Err(ex) => {
                    stats.errors += 1;
                    message = format!("{}: {name} ({ex})", if ru { "ошибка" } else { "error" });
                }
            }
        }

        if let Some(url) = &found.cover_url {
            match meta::fetch_bytes(url).and_then(|bytes| {
                covers::prepare_cover(&bytes, size)
                    .ok_or_else(|| "картинка не разобрана".to_string())
            }) {
                Ok(jpeg) => match covers::save_cover(path, jpeg) {
                    Ok(()) => {
                        stats.covers += 1;
                        message = format!(
                            "{}: {name}",
                            if ru {
                                "обложка обновлена"
                            } else {
                                "cover updated"
                            }
                        );
                    }
                    Err(ex) => {
                        stats.errors += 1;
                        message = format!(
                            "{}: {name} ({ex})",
                            if ru {
                                "ошибка обложки"
                            } else {
                                "cover error"
                            }
                        );
                    }
                },
                Err(ex) => {
                    stats.errors += 1;
                    message = format!(
                        "{}: {name} ({ex})",
                        if ru {
                            "обложка не скачана"
                        } else {
                            "cover not fetched"
                        }
                    );
                }
            }
        }

        if !message.is_empty() {
            report(n, total, &message);
        } else {
            stats.skipped += 1;
        }
    }
    stats
}

/// Применяет выбранного вручную кандидата: теги и обложка нужного размера.
pub fn apply_candidate(
    path: &std::path::Path,
    candidate: &meta::Candidate,
    size: u32,
) -> Result<String, String> {
    let fields = tags::Fields {
        title: Some(candidate.title.clone()),
        artist: Some(candidate.artist.clone()),
        album: candidate.album.clone(),
        year: candidate
            .year
            .as_deref()
            .and_then(|year| year.parse::<u32>().ok()),
        genre: candidate.genre.clone(),
    };
    tags::write(path, &fields)?;
    let mut message = format!(
        "{}: {} — {}",
        candidate.source, candidate.artist, candidate.title
    );
    if let Some(url) = &candidate.cover_url {
        let bytes = meta::fetch_bytes(url)?;
        let jpeg = covers::prepare_cover(&bytes, size)
            .ok_or_else(|| "картинка не разобрана".to_string())?;
        covers::save_cover(path, jpeg)?;
        message.push_str(&format!(" (+обложка {size}×{size})"));
    }
    Ok(message)
}

fn newer_than(path: &std::path::Path, since: Option<SystemTime>) -> bool {
    let Some(threshold) = since else {
        return true;
    };
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .is_ok_and(|modified| modified >= threshold)
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Config;

    /// Ручной выбор: берём первого кандидата и применяем к файлу (теги + обложка 500).
    #[test]
    #[ignore]
    fn applies_chosen_candidate() {
        crate::env::setup();
        let Some(ffmpeg) = crate::env::which("ffmpeg") else {
            eprintln!("ffmpeg не найден — тест пропущен");
            return;
        };
        let dir = std::env::temp_dir().join(format!("mt_rs_apply_{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let track = dir.join("manual.m4a");
        let mut cmd = crate::env::command(&ffmpeg);
        cmd.args([
            "-y",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=44100:cl=mono",
            "-t",
            "1",
            "-c:a",
            "aac",
        ])
        .arg(&track)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
        assert!(cmd.status().expect("ffmpeg").success());

        let mut lines = Vec::new();
        let found = meta::candidates(
            &Config::default().meta_keys(),
            "Akira Yamaoka",
            "Tender Sugar",
            &mut |line| lines.push(line),
        );
        let candidate = found.first().expect("есть кандидат").clone();
        let message = apply_candidate(&track, &candidate, 500).expect("применено");
        println!("применено: {message}");

        let fields = tags::read(&track).expect("тег читается");
        assert_eq!(fields.title.as_deref(), Some(candidate.title.as_str()));
        assert_eq!(fields.artist.as_deref(), Some(candidate.artist.as_str()));
        assert_eq!(
            covers::cover_dimensions(&covers::load_cover(&track).expect("обложка"))
                .map(|(width, _)| width),
            Some(500),
            "обложка выбранного размера"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Сеть: `cargo test -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn enriches_real_m4a_from_network() {
        crate::env::setup();
        let Some(ffmpeg) = crate::env::which("ffmpeg") else {
            eprintln!("ffmpeg не найден — тест пропущен");
            return;
        };
        let dir = std::env::temp_dir().join(format!("mt_rs_enrich_{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let track = dir.join("track.m4a");
        let mut cmd = crate::env::command(&ffmpeg);
        cmd.args([
            "-y",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=44100:cl=mono",
            "-t",
            "1",
            "-c:a",
            "aac",
        ])
        .arg(&track)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
        assert!(cmd.status().expect("ffmpeg").success());

        tags::write(
            &track,
            &tags::Fields {
                artist: Some("Akira Yamaoka".into()),
                title: Some("Tender Sugar".into()),
                ..tags::Fields::default()
            },
        )
        .expect("теги записаны");

        let cfg = Config::default();
        let stats = enrich_all(
            std::slice::from_ref(&track),
            600,
            &cfg.meta_keys(),
            Lang::Ru,
            &|_, _, line| println!("{line}"),
        );
        assert!(stats.errors == 0, "без ошибок: {stats:?}");
        let fields = tags::read(&track).expect("тег читается");
        // альбом даёт как MusicBrainz, так и Deezer; год бывает недоступен при троттлинге MB
        assert!(fields.album.is_some(), "альбом найден: {fields:?}");
        if fields.year.is_none() {
            eprintln!("год не определён (MusicBrainz мог отдать 503) — не считаем ошибкой");
        }
        assert_eq!(
            covers::cover_dimensions(&covers::load_cover(&track).expect("обложка"))
                .map(|(width, _)| width),
            Some(600),
            "обложка 600×600"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
