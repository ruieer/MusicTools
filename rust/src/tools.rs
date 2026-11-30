//! Проверка инструментов перед запуском (аналог core/tools.py, только бинарники).

use crate::env;
use crate::i18n::Lang;

/// (найден и работает, строка версии) для ffmpeg/ffprobe.
pub fn bin_version(name: &str) -> (bool, String) {
    let Some(exe) = env::which(name) else {
        return (false, "не найден — положите в bin или в PATH".to_string());
    };
    let mut cmd = env::command(exe);
    cmd.arg("-version")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let child = match cmd.spawn() {
        Ok(child) => child,
        Err(ex) => return (false, format!("найден, но не запускается ({ex})")),
    };
    let Ok(output) = child.wait_with_output() else {
        return (false, "найден, но не запускается".to_string());
    };
    if !output.status.success() {
        return (false, "найден, но не запускается".to_string());
    }
    let text = String::from_utf8_lossy(&output.stdout).to_string()
        + &String::from_utf8_lossy(&output.stderr);
    let version = text
        .split_whitespace()
        .skip_while(|word| *word != "version")
        .nth(1)
        .unwrap_or("ok")
        .trim_end_matches(',')
        .to_string();
    (true, version)
}

/// Готовый отчёт для лога.
pub fn report(lang: Lang) -> String {
    let ru = lang.is_ru();
    let mut lines: Vec<String> = Vec::new();
    lines.push(if ru {
        "Проверка инструментов перед запуском:".to_string()
    } else {
        "Tools check:".to_string()
    });

    let mut missing: Vec<&str> = Vec::new();
    for (name, why) in [
        (
            "ffmpeg",
            if ru {
                "перекодировка, громкость, обложки"
            } else {
                "conversion, gain, covers"
            },
        ),
        (
            "ffprobe",
            if ru {
                "длительность и параметры трека"
            } else {
                "track duration and streams"
            },
        ),
    ] {
        let (ok, ver) = bin_version(name);
        let status = match (ok, ru) {
            (true, true) => "есть",
            (true, false) => "ok",
            (false, true) => "нет",
            (false, false) => "missing",
        };
        lines.push(format!("  [{status:^7}] {name:<8} {ver:<28} — {why}"));
        if !ok {
            missing.push(name);
        }
    }

    let ytdlp = env::which("yt-dlp");
    let (ok, ver) = match &ytdlp {
        Some(_) => {
            let mut cmd = env::command(ytdlp.clone().unwrap());
            cmd.arg("--version");
            match cmd.output() {
                Ok(out) if out.status.success() => (
                    true,
                    String::from_utf8_lossy(&out.stdout).trim().to_string(),
                ),
                _ => (
                    false,
                    if ru {
                        "не запускается".to_string()
                    } else {
                        "does not run".to_string()
                    },
                ),
            }
        }
        None => (
            false,
            if ru {
                "не найден".to_string()
            } else {
                "not found".to_string()
            },
        ),
    };
    let status = match (ok, ru) {
        (true, true) => "есть",
        (true, false) => "ok",
        (false, true) => "нет",
        (false, false) => "missing",
    };
    lines.push(format!(
        "  [{status:^7}] {:<8} {ver:<28} — {}",
        "yt-dlp",
        if ru {
            "скачивание с YouTube/SoundCloud"
        } else {
            "YouTube/SoundCloud download"
        }
    ));
    if !ok {
        missing.push("yt-dlp");
    }

    lines.push(String::new());
    if missing.is_empty() {
        lines.push(if ru {
            "Все инструменты найдены — можно работать.".to_string()
        } else {
            "All tools found — ready.".to_string()
        });
    } else {
        lines.push(if ru {
            format!(
                "Внимание: недоступно — {}. Часть функций работать не будет.",
                missing.join(", ")
            )
        } else {
            format!(
                "Warning: missing — {}. Some features will not work.",
                missing.join(", ")
            )
        });
    }
    for line in &lines {
        println!("{line}");
    }
    lines.join("\n") + "\n"
}
