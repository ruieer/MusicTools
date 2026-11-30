//! Громкость: измерение по EBU R128 и нормализация через ffmpeg loudnorm.
//!
//! Замер — один проход `loudnorm=print_format=json` без перекодирования.
//! Нормализация — второй проход с измеренными значениями (linear=true), затем
//! возврат тегов и обложки; оригинал кладётся в gain_backup.

use std::path::{Path, PathBuf};

use crate::covers;
use crate::env;
use crate::i18n::Lang;
use crate::job::{Event, Job};
use crate::tags;

pub const DEFAULT_TARGET: f64 = -14.0;
pub const TRUE_PEAK: f64 = -1.5;
pub const LRA: f64 = 11.0;
/// Если громкость уже близка к цели — файл не перекодируется.
pub const TOLERANCE_LU: f64 = 0.5;
const MIN_KBPS: u32 = 128;
const MAX_KBPS: u32 = 320;
const DEFAULT_KBPS: u32 = 256;
pub const BACKUP_DIR: &str = "gain_backup";

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Loudness {
    /// Интегральная громкость, LUFS (отрицательная).
    pub integrated: f64,
    /// Истинный пик, dBTP.
    pub true_peak: f64,
    /// Диапазон громкости, LU.
    pub range: f64,
}

impl Loudness {
    /// Насколько громкость отличается от цели, LU.
    pub fn deviation(&self, target: f64) -> f64 {
        self.integrated - target
    }

    pub fn line(&self, target: f64) -> String {
        format!(
            "{:+.1} LUFS (цель {target:+.1}), пик {:+.1} dBTP, диапазон {:.1} LU",
            self.integrated, self.true_peak, self.range
        )
    }
}

fn parse_measure(stderr: &str) -> Result<Loudness, String> {
    let start = stderr
        .rfind("{\n")
        .or_else(|| stderr.rfind('{'))
        .ok_or_else(|| "ffmpeg не вернул замер".to_string())?;
    let tail = &stderr[start..];
    let end = tail
        .find('}')
        .ok_or_else(|| "незаконченный JSON".to_string())?;
    let json: serde_json::Value =
        serde_json::from_str(&tail[..=end]).map_err(|ex| format!("замер не разобран: {ex}"))?;
    let number = |key: &str| -> Option<f64> { json[key].as_str().and_then(|v| v.parse().ok()) };
    // "-inf" тоже разбирается как f64, поэтому конечность проверяем отдельно
    let integrated = number("input_i")
        .filter(|value| value.is_finite())
        .ok_or_else(|| "нет input_i (тишина?)".to_string())?;
    Ok(Loudness {
        integrated,
        true_peak: number("input_tp").unwrap_or(f64::NAN),
        range: number("input_lra").unwrap_or(f64::NAN),
    })
}

/// Замер громкости без изменения файла.
pub fn analyze(path: &Path) -> Result<Loudness, String> {
    let ffmpeg = env::which("ffmpeg").ok_or_else(|| "ffmpeg не найден".to_string())?;
    let output = env::command(ffmpeg)
        .args(["-hide_banner", "-nostats", "-i"])
        .arg(path)
        .args([
            "-map",
            "0:a:0",
            "-af",
            "loudnorm=I=-16:TP=-1.5:LRA=11:print_format=json",
            "-f",
            "null",
            "-",
        ])
        .output()
        .map_err(|ex| ex.to_string())?;
    parse_measure(&String::from_utf8_lossy(&output.stderr))
}

fn bitrate_kbps(path: &Path) -> u32 {
    let Some(ffprobe) = env::which("ffprobe") else {
        return DEFAULT_KBPS;
    };
    let output = env::command(ffprobe)
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=bit_rate",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(path)
        .output();
    let raw = output
        .ok()
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .unwrap_or_default();
    match raw.parse::<u64>() {
        Ok(bits) if bits > 0 => ((bits / 1000) as u32).clamp(MIN_KBPS, MAX_KBPS),
        _ => DEFAULT_KBPS,
    }
}

fn codec_args(path: &Path, kbps: u32) -> Vec<String> {
    let bitrate = format!("{kbps}k");
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_lowercase)
        .as_deref()
    {
        Some("mp3") => vec!["-c:a".into(), "libmp3lame".into(), "-b:a".into(), bitrate],
        _ => vec![
            "-c:a".into(),
            "aac".into(),
            "-b:a".into(),
            bitrate,
            "-movflags".into(),
            "+faststart".into(),
        ],
    }
}

/// Нормализация к цели: `Ok(true)` — файл перекодирован, `Ok(false)` — уже в норме.
pub fn normalize(path: &Path, target: f64) -> Result<bool, String> {
    let measured = analyze(path)?;
    if measured.deviation(target).abs() < TOLERANCE_LU {
        return Ok(false);
    }
    let ffmpeg = env::which("ffmpeg").ok_or_else(|| "ffmpeg не найден".to_string())?;
    let temp = path.with_file_name(format!(
        "{}__gain.{}",
        path.file_stem()
            .map(|stem| stem.to_string_lossy().to_string())
            .unwrap_or_default(),
        path.extension()
            .map(|ext| ext.to_string_lossy().to_string())
            .unwrap_or_default()
    ));
    let filter = format!(
        "loudnorm=I={target}:TP={TRUE_PEAK}:LRA={LRA}:measured_I={}:measured_TP={}:measured_LRA={}:linear=true",
        measured.integrated, measured.true_peak, measured.range
    );
    let kbps = bitrate_kbps(path);
    let status = env::command(ffmpeg)
        .args(["-y", "-hide_banner", "-loglevel", "error", "-i"])
        .arg(path)
        .args(["-map", "0:a:0", "-vn", "-af", &filter])
        .args(codec_args(path, kbps))
        .arg(&temp)
        .status()
        .map_err(|ex| ex.to_string())?;
    if !status.success() || !temp.exists() {
        let _ = std::fs::remove_file(&temp);
        return Err("ffmpeg не смог перекодировать".to_string());
    }

    // теги и обложка переносятся как есть
    let restore = (|| -> Result<(), String> {
        if let Some(fields) = tags::read(path) {
            tags::write(&temp, &fields)?;
        }
        if let Some(cover) = covers::load_cover(path) {
            covers::save_cover(&temp, cover)?;
        }
        Ok(())
    })();
    if let Err(ex) = restore {
        let _ = std::fs::remove_file(&temp);
        return Err(format!("теги не перенеслись: {ex}"));
    }

    // оригинал — в резервную копию, только самый первый вариант
    if let Some(dir) = path.parent() {
        let backup_dir = dir.join(BACKUP_DIR);
        let backup = backup_dir.join(
            path.file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_default(),
        );
        if !backup.exists() {
            std::fs::create_dir_all(&backup_dir)
                .map_err(|ex| format!("не создана папка резервной копии: {ex}"))?;
            std::fs::copy(path, &backup)
                .map_err(|ex| format!("не создана резервная копия: {ex}"))?;
        }
    }

    std::fs::rename(&temp, path).map_err(|ex| {
        let _ = std::fs::remove_file(&temp);
        ex.to_string()
    })?;
    Ok(true)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GainMode {
    /// Только замер, файлы не меняются.
    Check,
    /// Привести к цели.
    Normalize,
}

pub fn gain_job(dir: PathBuf, target: f64, mode: GainMode, lang: Lang) -> Job {
    let ru = lang.is_ru();
    Job::work(move |tx| {
        let files = covers::list_audio(&dir);
        let total = files.len();
        let action = match (mode, ru) {
            (GainMode::Check, true) => "Проверка громкости",
            (GainMode::Check, false) => "Loudness check",
            (GainMode::Normalize, true) => "Нормализация громкости",
            (GainMode::Normalize, false) => "Loudness normalisation",
        };
        let _ = tx.send(Event::Line(format!(
            "{action}: {total} {}, {target:+.1} LUFS",
            if ru { "файлов" } else { "files" }
        )));
        if total == 0 {
            return 0;
        }
        let mut changed = 0;
        let mut already = 0;
        let mut errors = 0;
        for (index, path) in files.iter().enumerate() {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_default();
            match analyze(path) {
                Ok(loudness) => match mode {
                    GainMode::Check => {
                        let deviation = loudness.deviation(target);
                        let verdict = if deviation.abs() < TOLERANCE_LU {
                            if ru { "в норме" } else { "ok" }
                        } else if deviation > 0.0 {
                            if ru {
                                "громче цели"
                            } else {
                                "louder than target"
                            }
                        } else if ru {
                            "тише цели"
                        } else {
                            "quieter than target"
                        };
                        let _ = tx.send(Event::Line(format!(
                            "[{}/{total}] {name}: {} — {verdict}",
                            index + 1,
                            loudness.line(target)
                        )));
                    }
                    GainMode::Normalize => match normalize(path, target) {
                        Ok(true) => {
                            changed += 1;
                            let _ = tx.send(Event::Line(format!(
                                "[{}/{total}] {name}: {:+.1} → {target:+.1} LUFS",
                                index + 1,
                                loudness.integrated
                            )));
                        }
                        Ok(false) => {
                            already += 1;
                            let _ = tx.send(Event::Line(format!(
                                "[{}/{total}] {name}: {}",
                                index + 1,
                                if ru {
                                    "уже в норме"
                                } else {
                                    "already ok"
                                }
                            )));
                        }
                        Err(ex) => {
                            errors += 1;
                            let _ = tx.send(Event::Line(format!(
                                "[{}/{total}] {}: {name} ({ex})",
                                index + 1,
                                if ru { "ошибка" } else { "error" }
                            )));
                        }
                    },
                },
                Err(ex) => {
                    errors += 1;
                    let _ = tx.send(Event::Line(format!(
                        "[{}/{total}] {}: {name} ({ex})",
                        index + 1,
                        if ru {
                            "не измерено"
                        } else {
                            "not measured"
                        }
                    )));
                }
            }
        }
        let summary = match (mode, ru) {
            (GainMode::Check, true) => format!(
                "Измерено: {}, не удалось: {errors}",
                total.saturating_sub(errors)
            ),
            (GainMode::Check, false) => format!(
                "Measured: {}, failed: {errors}",
                total.saturating_sub(errors)
            ),
            (GainMode::Normalize, true) => format!(
                "Перекодировано: {changed}, уже в норме: {already}, ошибок: {errors}. Оригиналы: {BACKUP_DIR}/"
            ),
            (GainMode::Normalize, false) => format!(
                "Re-encoded: {changed}, already ok: {already}, errors: {errors}. Originals: {BACKUP_DIR}/"
            ),
        };
        let _ = tx.send(Event::Line(summary));
        if errors > 0 { 1 } else { 0 }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_loudnorm_json() {
        let stderr = "some ffmpeg noise\n[Parsed_loudnorm_0 @ 000] \n{\n\t\"input_i\" : \"-9.42\",\n\t\"input_tp\" : \"-0.11\",\n\t\"input_lra\" : \"5.20\",\n\t\"input_thresh\" : \"-19.70\",\n\t\"output_i\" : \"-16.02\"\n}\n";
        let measured = parse_measure(stderr).expect("замер разобран");
        assert_eq!(measured.integrated, -9.42);
        assert_eq!(measured.true_peak, -0.11);
        assert_eq!(measured.range, 5.2);
    }

    #[test]
    fn silence_is_an_error() {
        let stderr = "{\n\t\"input_i\" : \"-inf\",\n\t\"input_tp\" : \"-inf\"\n}\n";
        assert!(parse_measure(stderr).is_err());
    }

    #[test]
    fn deviation_counts_from_target() {
        let measured = Loudness {
            integrated: -9.0,
            true_peak: -0.5,
            range: 5.0,
        };
        assert!((measured.deviation(-14.0) - 5.0).abs() < 1e-9);
    }

    /// Сквозной прогон на реальном файле: измерение и нормализация.
    #[test]
    fn normalises_real_m4a() {
        crate::env::setup();
        let Some(ffmpeg) = crate::env::which("ffmpeg") else {
            eprintln!("ffmpeg не найден — тест пропущен");
            return;
        };
        let dir = std::env::temp_dir().join(format!("mt_rs_gain_{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let track = dir.join("quiet.m4a");
        // тихий тон: -30 дБ, громкость заведомо ниже цели
        let status = crate::env::command(&ffmpeg)
            .args([
                "-y",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=2",
                "-af",
                "volume=-30dB",
                "-c:a",
                "aac",
            ])
            .arg(&track)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .expect("ffmpeg");
        assert!(status.success());

        let before = analyze(&track).expect("замер до");
        assert!(before.integrated < -20.0, "тихий файл: {before:?}");

        let changed = normalize(&track, -14.0).expect("нормализовано");
        assert!(changed, "файл перекодирован");
        let after = analyze(&track).expect("замер после");
        assert!(
            (after.integrated + 14.0).abs() < 2.0,
            "громкость у цели: {after:?}"
        );
        assert!(
            dir.join(BACKUP_DIR).join("quiet.m4a").exists(),
            "оригинал сохранён"
        );
        let again = normalize(&track, -14.0).expect("повторный прогон");
        assert!(!again, "повторно не перекодируется");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
