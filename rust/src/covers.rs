//! Обложки: чтение и запись тега, срез однотонных полос, приведение к квадрату
//! выбранного размера (порт trim_bars / finish_cover / fix_covers.py).

use std::path::{Path, PathBuf};

use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, GenericImageView, Rgb, RgbImage};
use lofty::config::WriteOptions;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::read_from_path;
use lofty::tag::Tag;

use crate::i18n::Lang;
use crate::job::Event;
use crate::job::Job;

pub const BAR_TOL: u8 = 28;
pub const JPEG_QUALITY: u8 = 92;
pub const EXTS: [&str; 2] = ["m4a", "mp3"];

/// Обложка из первого тега файла.
pub fn load_cover(path: &Path) -> Option<Vec<u8>> {
    let tagged = read_from_path(path).ok()?;
    let tag = tagged.primary_tag().or_else(|| tagged.first_tag())?;
    tag.pictures()
        .first()
        .map(|picture| picture.data().to_vec())
}

/// Записывает обложку в тег (заменяет первую, если она есть).
pub fn save_cover(path: &Path, jpeg: Vec<u8>) -> Result<(), String> {
    let mut tagged = read_from_path(path).map_err(|ex| ex.to_string())?;
    if tagged.primary_tag().is_none() && tagged.first_tag().is_none() {
        // в свежем файле тега нет — создаём подходящий формату (ID3v2 / MP4 ilst)
        let tag_type = tagged.file_type().primary_tag_type();
        tagged.insert_tag(Tag::new(tag_type));
    }
    let tag = match tagged.primary_tag_mut() {
        Some(tag) => tag,
        None => tagged
            .first_tag_mut()
            .ok_or_else(|| "в файле нет тега для обложки".to_string())?,
    };
    let picture = Picture::unchecked(jpeg)
        .pic_type(PictureType::CoverFront)
        .mime_type(MimeType::Jpeg)
        .build();
    if tag.pictures().is_empty() {
        tag.push_picture(picture);
    } else {
        tag.set_picture(0, picture);
    }
    tagged
        .save_to_path(path, WriteOptions::default())
        .map_err(|ex| ex.to_string())
}

/// Срезает однотонные полосы по краям: если все 4 угла одного цвета, считаем его
/// фоном и обрезаем по границе остального содержимого.
pub fn trim_bars(img: &RgbImage) -> RgbImage {
    let (w, h) = img.dimensions();
    if w < 8 || h < 8 {
        return img.clone();
    }
    let bg = *img.get_pixel(0, 0);
    for (x, y) in [(w - 1, 0), (0, h - 1), (w - 1, h - 1)] {
        if channel_diff(*img.get_pixel(x, y), bg) > BAR_TOL {
            return img.clone();
        }
    }

    // границы пикселей, отличающихся от фона (аналог ImageChops.difference + getbbox)
    let (mut left, mut top, mut right, mut bottom) = (w, h, 0u32, 0u32);
    for y in 0..h {
        for x in 0..w {
            if channel_diff(*img.get_pixel(x, y), bg) > BAR_TOL {
                left = left.min(x);
                top = top.min(y);
                right = right.max(x + 1);
                bottom = bottom.max(y + 1);
            }
        }
    }
    if right <= left || bottom <= top {
        return img.clone();
    }
    let (bw, bh) = (right - left, bottom - top);
    let area = u64::from(bw) * u64::from(bh);
    if area < 8 * u64::from(w) * u64::from(h) / 100 || bw < 32 || bh < 32 {
        return img.clone(); // срезали бы почти всё — не трогаем
    }
    let inset = if bw > 100 && bh > 100 { 2 } else { 0 };
    let mut out = RgbImage::new(bw - 2 * inset, bh - 2 * inset);
    for y in 0..out.height() {
        for x in 0..out.width() {
            out.put_pixel(x, y, *img.get_pixel(left + inset + x, top + inset + y));
        }
    }
    out
}

fn channel_diff(a: Rgb<u8>, b: Rgb<u8>) -> u8 {
    (0..3).map(|i| a.0[i].abs_diff(b.0[i])).max().unwrap_or(0)
}

/// Квадратный JPEG нужной стороны: растяжение до квадрата (как THUMB_MODE = "squish").
pub fn finish_cover(img: &RgbImage, size: u32) -> Result<Vec<u8>, String> {
    let square = image::imageops::resize(img, size, size, image::imageops::FilterType::Lanczos3);
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY)
        .encode_image(&DynamicImage::ImageRgb8(square))
        .map_err(|ex| ex.to_string())?;
    Ok(out)
}

/// Картинка из сети (jpg/png/webp) -> квадратный JPEG выбранного размера.
pub fn prepare_cover(bytes: &[u8], size: u32) -> Option<Vec<u8>> {
    let img = image::load_from_memory(bytes).ok()?.to_rgb8();
    let img = trim_bars(&img);
    finish_cover(&img, size).ok()
}

/// Размер обложки в файле (для лога).
pub fn cover_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    image::load_from_memory(bytes)
        .ok()
        .map(|img| img.dimensions())
}

/// Аудиофайлы папки без рекурсии.
pub fn list_audio(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = match std::fs::read_dir(dir) {
        Ok(entries) => entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .and_then(|ext| ext.to_str())
                    .map(|ext| EXTS.contains(&ext.to_lowercase().as_str()))
                    .unwrap_or(false)
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    files.sort();
    files
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct FixStats {
    pub fixed: usize,
    pub unchanged: usize,
    pub no_cover: usize,
    pub errors: usize,
}

/// Прогон «Исправить обложки» по папке: каждому файлу — обложка ровно `size`×`size`.
/// `since` ограничивает работу файлами, изменёнными не раньше этого момента.
pub fn fix_job(dir: PathBuf, size: u32, lang: Lang, since: Option<std::time::SystemTime>) -> Job {
    let ru = lang.is_ru();
    Job::work(move |tx| {
        let files: Vec<PathBuf> = list_audio(&dir)
            .into_iter()
            .filter(|path| since.is_none_or(|threshold| newer_than(path, threshold)))
            .collect();
        let total = files.len();
        let _ = tx.send(Event::Line(match (ru, since.is_some()) {
            (true, true) => format!("Обложки новых треков: {total} файлов, размер {size}×{size}"),
            (true, false) => format!("Исправление обложек: {total} файлов, размер {size}×{size}"),
            (false, true) => format!("Covers of new tracks: {total} files, size {size}×{size}"),
            (false, false) => format!("Cover repair: {total} files, size {size}×{size}"),
        }));
        if since.is_some() && total == 0 {
            return 0;
        }
        if total == 0 {
            let _ = tx.send(Event::Line(if ru {
                "В папке нет m4a/mp3.".to_string()
            } else {
                "No m4a/mp3 files in the folder.".to_string()
            }));
            return 0;
        }
        let stats = fix_all(&files, size, &|n, total, text: &str| {
            let _ = tx.send(Event::Line(format!("[{n}/{total}] {text}")));
        });
        let summary = if ru {
            format!(
                "Исправлено: {}, без изменений: {}, без обложки: {}, ошибок: {}",
                stats.fixed, stats.unchanged, stats.no_cover, stats.errors
            )
        } else {
            format!(
                "Fixed: {}, unchanged: {}, without cover: {}, errors: {}",
                stats.fixed, stats.unchanged, stats.no_cover, stats.errors
            )
        };
        let _ = tx.send(Event::Line(summary));
        if stats.errors > 0 { 1 } else { 0 }
    })
}

/// Обработка списка файлов; `report` вызывается по каждому исправленному/ошибочному файлу.
pub fn fix_all<F>(files: &[PathBuf], size: u32, report: &F) -> FixStats
where
    F: Fn(usize, usize, &str),
{
    let mut stats = FixStats::default();
    let total = files.len();
    for (index, path) in files.iter().enumerate() {
        let n = index + 1;
        let Some(raw) = load_cover(path) else {
            stats.no_cover += 1;
            continue;
        };
        let Some(img) = image::load_from_memory(&raw).ok().map(|img| img.to_rgb8()) else {
            stats.errors += 1;
            report(
                n,
                total,
                &format!("ошибка: {} (не удалось прочитать обложку)", name(path)),
            );
            continue;
        };
        let trimmed = trim_bars(&img);
        let unchanged =
            trimmed.dimensions() == img.dimensions() && img.dimensions() == (size, size);
        if unchanged {
            stats.unchanged += 1;
            continue;
        }
        let from = cover_dimensions(&raw)
            .map(|(w, h)| format!("{w}×{h}"))
            .unwrap_or_else(|| "?".to_string());
        match finish_cover(&trimmed, size).and_then(|jpeg| save_cover(path, jpeg)) {
            Ok(()) => {
                stats.fixed += 1;
                report(
                    n,
                    total,
                    &format!("исправлено: {} ({from} → {size}×{size})", name(path)),
                );
            }
            Err(ex) => {
                stats.errors += 1;
                report(n, total, &format!("ошибка: {} ({ex})", name(path)));
            }
        }
    }
    stats
}

fn newer_than(path: &Path, threshold: std::time::SystemTime) -> bool {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .is_ok_and(|modified| modified >= threshold)
}

fn name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, color: [u8; 3]) -> RgbImage {
        RgbImage::from_pixel(w, h, Rgb(color))
    }

    #[test]
    fn trims_uniform_bars() {
        // 240×240 белое поле, внутри 160×160 тёмный квадрат
        let mut img = solid(240, 240, [255, 255, 255]);
        for y in 40..200 {
            for x in 40..200 {
                img.put_pixel(x, y, Rgb([20, 30, 40]));
            }
        }
        let trimmed = trim_bars(&img);
        assert_eq!(
            trimmed.dimensions(),
            (156, 156),
            "полосы срезаны, край подрезан на 2"
        );
    }

    #[test]
    fn keeps_image_without_bars() {
        let mut img = solid(120, 120, [10, 20, 30]);
        img.put_pixel(0, 0, Rgb([200, 200, 200]));
        img.put_pixel(119, 119, Rgb([0, 0, 0]));
        assert_eq!(trim_bars(&img).dimensions(), (120, 120));
    }

    #[test]
    fn finish_cover_is_square_jpeg() {
        let img = solid(300, 500, [120, 90, 60]);
        let jpeg = finish_cover(&img, 600).expect("jpeg");
        assert_eq!(&jpeg[..2], &[0xFF, 0xD8], "это JPEG");
        assert_eq!(cover_dimensions(&jpeg), Some((600, 600)));
    }

    /// Сквозная проверка на реальном файле: обложка 500×500 в теге -> прогон -> 600×600.
    fn fixes_cover_size_end_to_end(ext: &str, codec_args: [&str; 2]) {
        crate::env::setup();
        let Some(ffmpeg) = crate::env::which("ffmpeg") else {
            eprintln!("ffmpeg не найден — сквозной тест пропущен");
            return;
        };
        let dir = std::env::temp_dir().join(format!("mt_rs_covers_{}_{ext}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let track = dir.join(format!("track.{ext}"));
        let mut cmd = crate::env::command(&ffmpeg);
        cmd.args([
            "-y",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=44100:cl=mono",
            "-t",
            "1",
        ])
        .args(codec_args)
        .arg(&track)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
        assert!(
            cmd.status().expect("ffmpeg запустился").success(),
            "ffmpeg создал {ext}"
        );

        let img = solid(500, 500, [90, 60, 30]);
        save_cover(&track, finish_cover(&img, 500).expect("jpeg")).expect("обложка записана");
        assert_eq!(
            cover_dimensions(&load_cover(&track).unwrap()),
            Some((500, 500))
        );

        let stats = fix_all(std::slice::from_ref(&track), 600, &|_, _, _| {});
        assert_eq!(stats.fixed, 1, "{ext}: обложка перемасштабирована");
        assert_eq!(
            cover_dimensions(&load_cover(&track).unwrap()),
            Some((600, 600))
        );

        let again = fix_all(std::slice::from_ref(&track), 600, &|_, _, _| {});
        assert_eq!(
            again.unchanged, 1,
            "{ext}: повторный прогон ничего не меняет"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fixes_cover_size_in_real_m4a() {
        fixes_cover_size_end_to_end("m4a", ["-c:a", "aac"]);
    }

    #[test]
    fn fixes_cover_size_in_real_mp3() {
        fixes_cover_size_end_to_end("mp3", ["-c:a", "libmp3lame"]);
    }
}
