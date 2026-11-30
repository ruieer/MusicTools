//! Скачивание: yt-dlp берёт дорожку, ffmpeg перекодирует и вшивает обложку.

use std::path::Path;

use crate::env;
use crate::job::Job;
use crate::settings::Config;

/// Аргументы yt-dlp для выбранного формата и папки музыки.
pub fn ytdlp_args(cfg: &Config, music_dir: &Path, urls: &[String]) -> Vec<String> {
    let (codec, kbps) = cfg.preset();
    let mut args: Vec<String> = vec![
        "--newline".into(),
        "--no-playlist".into(),
        "--ignore-errors".into(),
        "-x".into(),
        "--audio-format".into(),
        codec.into(),
        "--audio-quality".into(),
        format!("{kbps}K"),
        "--embed-thumbnail".into(),
        "--convert-thumbnails".into(),
        "jpg".into(),
        "--add-metadata".into(),
        "-o".into(),
        music_dir
            .join("%(artist,uploader)s - %(title)s.%(ext)s")
            .to_string_lossy()
            .to_string(),
    ];
    args.extend(urls.iter().cloned());
    args
}

/// Запуск скачивания; `None`, если yt-dlp не найден.
pub fn start(cfg: &Config, app_dir: &Path, urls: &[String]) -> Option<Job> {
    let exe = env::which("yt-dlp")?;
    let args = ytdlp_args(cfg, &cfg.music_dir(app_dir), urls);
    Some(Job::spawn(
        &exe.to_string_lossy(),
        args,
        app_dir.to_path_buf(),
    ))
}
