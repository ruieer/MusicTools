//! Переименование файлов по шаблону: {artist}, {title}, {album}, {year}, {genre}.

use std::path::{Path, PathBuf};

use crate::tags;

pub const PLACEHOLDERS: [&str; 5] = ["artist", "title", "album", "year", "genre"];
pub const MAX_STEM: usize = 120;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenameItem {
    pub from: PathBuf,
    pub to: PathBuf,
}

#[derive(Debug, Default, Clone)]
pub struct RenamePlan {
    pub items: Vec<RenameItem>,
    /// Файлы, которые не переименовываются: нет названия или уже с нужным именем.
    pub unchanged: Vec<PathBuf>,
    /// Файлы без пригодных тегов.
    pub skipped: Vec<PathBuf>,
}

/// Подставляет теги в шаблон; пустые поля не оставляют двойных разделителей.
pub fn render(template: &str, fields: &tags::Fields) -> String {
    let year = fields.year.map(|year| year.to_string());
    let mut text = template.to_string();
    let values: [(&str, Option<&str>); 5] = [
        ("artist", fields.artist.as_deref()),
        ("title", fields.title.as_deref()),
        ("album", fields.album.as_deref()),
        ("year", year.as_deref()),
        ("genre", fields.genre.as_deref()),
    ];
    for (name, value) in values {
        text = text.replace(&format!("{{{name}}}"), value.unwrap_or("").trim());
    }
    // если поля не нашлось, разделители вокруг него схлопываются
    loop {
        let before = text.clone();
        text = text.replace("  ", " ");
        while text.contains("--") {
            text = text.replace("--", "-");
        }
        while text.contains(" - - ") {
            text = text.replace(" - - ", " - ");
        }
        if text == before {
            break;
        }
    }
    let collapsed: Vec<&str> = text.split(' ').filter(|part| !part.is_empty()).collect();
    collapsed.join(" ").trim().to_string()
}

/// Убирает символы, запрещённые в именах Windows, и обрезает длину.
pub fn sanitize(stem: &str) -> String {
    let mut cleaned: String = stem
        .chars()
        .map(|ch| match ch {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            ch if (ch as u32) < 32 => '_',
            ch => ch,
        })
        .collect();
    while cleaned.contains("__") {
        cleaned = cleaned.replace("__", "_");
    }
    cleaned = cleaned
        .trim_matches(|ch: char| ch.is_whitespace() || ch == '.' || ch == '-')
        .to_string();
    if cleaned.chars().count() > MAX_STEM {
        cleaned = cleaned.chars().take(MAX_STEM).collect();
        cleaned = cleaned.trim_end().to_string();
    }
    if cleaned.is_empty() {
        "track".to_string()
    } else {
        cleaned
    }
}

fn free_name(
    dir: &Path,
    stem: &str,
    ext: &str,
    source: &Path,
    taken: &std::collections::HashSet<PathBuf>,
) -> PathBuf {
    let mut candidate = dir.join(format!("{stem}{ext}"));
    let mut index = 2;
    // занято на диске или уже запланировано другим файлом в этом же прогоне
    while (candidate.exists() || taken.contains(&candidate)) && candidate != source {
        candidate = dir.join(format!("{stem} ({index}){ext}"));
        index += 1;
    }
    candidate
}

/// Что и куда будет переименовано (без изменения файлов).
pub fn plan(files: &[PathBuf], template: &str) -> RenamePlan {
    let mut plan = RenamePlan::default();
    let mut taken: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    for path in files {
        let Some(fields) = tags::read(path) else {
            plan.skipped.push(path.clone());
            continue;
        };
        if fields.title.is_none() && fields.artist.is_none() {
            plan.skipped.push(path.clone());
            continue;
        }
        let rendered = render(template, &fields);
        if rendered.is_empty() {
            plan.skipped.push(path.clone());
            continue;
        }
        let stem = sanitize(&rendered);
        let ext = path
            .extension()
            .map(|ext| format!(".{}", ext.to_string_lossy().to_lowercase()))
            .unwrap_or_default();
        let dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
        let target = free_name(&dir, &stem, &ext, path, &taken);
        taken.insert(target.clone());
        if target == *path {
            plan.unchanged.push(path.clone());
        } else {
            plan.items.push(RenameItem {
                from: path.clone(),
                to: target,
            });
        }
    }
    plan.items.sort_by(|a, b| a.from.cmp(&b.from));
    plan
}

/// Применяет план; возвращает число переименованных файлов и ошибки.
pub fn apply(plan: &RenamePlan) -> (usize, Vec<String>) {
    let mut done = 0;
    let mut errors = Vec::new();
    for item in &plan.items {
        match std::fs::rename(&item.from, &item.to) {
            Ok(()) => done += 1,
            Err(ex) => errors.push(format!("{}: {ex}", item.from.display())),
        }
    }
    (done, errors)
}

#[cfg(test)]
use crate::covers;

#[cfg(test)]
fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(artist: &str, title: &str, album: Option<&str>, year: Option<u32>) -> tags::Fields {
        tags::Fields {
            artist: Some(artist.into()),
            title: Some(title.into()),
            album: album.map(str::to_string),
            year,
            genre: None,
        }
    }

    #[test]
    fn renders_all_placeholders() {
        let f = fields(
            "Akira Yamaoka",
            "Tender Sugar",
            Some("Silent Hill 4"),
            Some(2004),
        );
        assert_eq!(
            render("{artist} - {title}", &f),
            "Akira Yamaoka - Tender Sugar"
        );
        assert_eq!(
            render("{artist} - {album} ({year}) - {title}", &f),
            "Akira Yamaoka - Silent Hill 4 (2004) - Tender Sugar"
        );
    }

    #[test]
    fn missing_field_does_not_leave_separators() {
        let f = fields("Artist", "Title", None, None);
        assert_eq!(render("{artist} - {album} - {title}", &f), "Artist - Title");
        assert_eq!(render("{artist} - {title} {year}", &f), "Artist - Title");
    }

    #[test]
    fn sanitizes_windows_names() {
        assert_eq!(sanitize("AC/DC: Back in Black?"), "AC_DC_ Back in Black_");
        assert_eq!(sanitize("  ..Title.. "), "Title");
        assert_eq!(sanitize(""), "track");
        assert_eq!(sanitize(&"x".repeat(200)).chars().count(), MAX_STEM);
    }

    /// Реальное переименование двух файлов с одинаковыми тегами (проверка коллизий).
    #[test]
    fn renames_real_files_and_numbers_collisions() {
        crate::env::setup();
        let Some(ffmpeg) = crate::env::which("ffmpeg") else {
            eprintln!("ffmpeg не найден — тест пропущен");
            return;
        };
        let dir = std::env::temp_dir().join(format!("mt_rs_rename_{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let mut files = Vec::new();
        for name in ["a.m4a", "b.m4a"] {
            let path = dir.join(name);
            let status = crate::env::command(&ffmpeg)
                .args([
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
                .arg(&path)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
            assert!(status.expect("ffmpeg запустился").success());
            tags::write(
                &path,
                &fields("AC/DC", "Back: in Black", Some("Album"), Some(1980)),
            )
            .expect("теги записаны");
            files.push(path);
        }

        let first_plan = plan(&files, "{artist} - {title}");
        assert_eq!(first_plan.items.len(), 2, "оба файла переименовываются");
        assert_eq!(
            file_name(&first_plan.items[0].to),
            "AC_DC - Back_ in Black.m4a"
        );
        assert_eq!(
            file_name(&first_plan.items[1].to),
            "AC_DC - Back_ in Black (2).m4a",
            "совпадение получает номер"
        );
        let (done, errors) = apply(&first_plan);
        assert_eq!(done, 2);
        assert!(errors.is_empty(), "{errors:?}");
        assert!(dir.join("AC_DC - Back_ in Black.m4a").exists());
        assert!(dir.join("AC_DC - Back_ in Black (2).m4a").exists());

        // второй прогон ничего не делает: имена уже совпадают с шаблоном
        let again = plan(&covers::list_audio(&dir), "{artist} - {title}");
        assert!(again.items.is_empty(), "повторно не переименовывается");
        assert_eq!(again.unchanged.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn placeholder_list_matches_render() {
        let f = tags::Fields::default();
        for name in PLACEHOLDERS {
            assert_eq!(render(&format!("{{{name}}}"), &f), "");
        }
    }
}
