//! Пути приложения и окружение — соответствуют Python-версии (src/core/env.py).
//!
//! config.json, music, report.csv лежат рядом с exe. `tools/bin` и `bin` идут
//! раньше системного PATH, поэтому обновлённые ffmpeg/yt-dlp перекрывают встроенные.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Папка программы: рядом с exe; при `cargo run` — корень репозитория.
pub fn app_dir() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("."));
    let dir = exe.parent().unwrap_or(Path::new(".")).to_path_buf();
    let name = dir.file_name().and_then(OsStr::to_str).unwrap_or("");
    let under_target = matches!(name, "debug" | "release")
        && dir
            .parent()
            .and_then(|p| p.file_name())
            .and_then(OsStr::to_str)
            == Some("target");
    if under_target {
        // rust/target/debug/music_tools.exe -> корень репозитория
        if let Some(root) = dir.ancestors().nth(3) {
            return root.to_path_buf();
        }
    }
    dir
}

/// Вызывать один раз при старте, до запуска внешних программ.
pub fn setup() -> PathBuf {
    let app = app_dir();
    let mut dirs: Vec<PathBuf> = Vec::new();
    for candidate in [app.join("tools").join("bin"), app.join("bin")] {
        if candidate.is_dir() {
            dirs.push(candidate);
        }
    }
    if let Some(bundled) = crate::bundled::tool_dir() {
        dirs.push(bundled);
    }
    if !dirs.is_empty() {
        let mut parts: Vec<PathBuf> = dirs;
        if let Some(existing) = std::env::var_os("PATH") {
            parts.extend(std::env::split_paths(&existing));
        }
        if let Ok(joined) = std::env::join_paths(parts) {
            // SAFETY: вызывается в начале main, до старта рабочих потоков.
            unsafe { std::env::set_var("PATH", joined) };
        }
    }
    let _ = std::env::set_current_dir(&app);
    app
}

/// Поиск исполняемого файла в PATH (аналог shutil.which).
pub fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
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
    None
}

/// Command без чёрного окна консоли у дочерних процессов (ffmpeg, yt-dlp).
pub fn command(program: impl AsRef<OsStr>) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}
