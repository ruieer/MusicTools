#[cfg(not(debug_assertions))]
use std::path::Path;
use std::path::PathBuf;

#[cfg(not(debug_assertions))]
const FFMPEG: &[u8] = include_bytes!("../../bin/ffmpeg.exe");
#[cfg(not(debug_assertions))]
const FFPROBE: &[u8] = include_bytes!("../../bin/ffprobe.exe");
#[cfg(not(debug_assertions))]
const YTDLP: &[u8] = include_bytes!("../../bin/yt-dlp.exe");

#[cfg(debug_assertions)]
pub fn tool_dir() -> Option<PathBuf> {
    None
}

#[cfg(not(debug_assertions))]
pub fn tool_dir() -> Option<PathBuf> {
    let dir = std::env::temp_dir()
        .join("MusicTools")
        .join("bundled-tools")
        .join(env!("CARGO_PKG_VERSION"));
    for (name, bytes) in [
        ("ffmpeg.exe", FFMPEG),
        ("ffprobe.exe", FFPROBE),
        ("yt-dlp.exe", YTDLP),
    ] {
        write_tool(&dir.join(name), bytes);
    }
    Some(dir)
}

#[cfg(not(debug_assertions))]
fn write_tool(path: &Path, bytes: &[u8]) {
    if std::fs::metadata(path).is_ok_and(|meta| meta.len() == bytes.len() as u64) {
        return;
    }
    let Some(parent) = path.parent() else { return };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    let temporary = path.with_extension("exe.tmp");
    if std::fs::write(&temporary, bytes).is_err() {
        return;
    }
    if path.exists() && std::fs::remove_file(path).is_err() {
        let _ = std::fs::remove_file(&temporary);
        return;
    }
    let _ = std::fs::rename(temporary, path);
}
