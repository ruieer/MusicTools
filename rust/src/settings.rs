//! Настройки в config.json рядом с программой — тот же файл, что у Python-версии.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const COVER_SIZES: [u32; 3] = [500, 600, 1000];
pub const DEFAULT_COVER_SIZE: u32 = 600;
pub const AUDIO_PRESETS: [&str; 6] = [
    "m4a_128", "m4a_192", "m4a_256", "mp3_128", "mp3_192", "mp3_256",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Пусто — папка music рядом с программой.
    pub music_dir: String,
    pub spotify_client_id: String,
    pub spotify_client_secret: String,
    pub lastfm_api_key: String,
    #[serde(rename = "accent_color")]
    pub accent_color: String,
    pub audio_preset: String,
    pub cover_size: u32,
    /// en / ru / auto
    pub language: String,
    /// Шаблон имени файла: {artist}, {title}, {album}, {year}, {genre}
    pub rename_template: String,
    /// Целевая громкость в LUFS для loudnorm.
    pub gain_target: f64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            music_dir: String::new(),
            spotify_client_id: String::new(),
            spotify_client_secret: String::new(),
            lastfm_api_key: String::new(),
            accent_color: "#3b82f6".to_string(),
            audio_preset: "m4a_128".to_string(),
            cover_size: DEFAULT_COVER_SIZE,
            language: "en".to_string(),
            rename_template: "{artist} - {title}".to_string(),
            gain_target: crate::gain::DEFAULT_TARGET,
        }
    }
}

impl Config {
    pub fn load(app_dir: &Path) -> Self {
        std::fs::read_to_string(app_dir.join("config.json"))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, app_dir: &Path) -> std::io::Result<()> {
        let text = serde_json::to_string_pretty(self)
            .map_err(|ex| std::io::Error::other(ex.to_string()))?;
        std::fs::write(app_dir.join("config.json"), text + "\n")
    }

    /// Сторона обложки: только 500 / 600 / 1000, иначе значение по умолчанию.
    pub fn cover_size(&self) -> u32 {
        if COVER_SIZES.contains(&self.cover_size) {
            self.cover_size
        } else {
            DEFAULT_COVER_SIZE
        }
    }

    /// Целевая громкость: разумный диапазон, иначе значение по умолчанию.
    pub fn gain_target(&self) -> f64 {
        if (-40.0..=-5.0).contains(&self.gain_target) {
            self.gain_target
        } else {
            crate::gain::DEFAULT_TARGET
        }
    }

    /// "m4a_192" -> ("m4a", "192"); мусор приводится к m4a_128, как в Python-версии.
    pub fn preset(&self) -> (&'static str, &'static str) {
        let raw = self.audio_preset.trim().to_lowercase();
        let (codec, kbps) = raw.split_once('_').unwrap_or((raw.as_str(), ""));
        let codec = match codec {
            "mp3" => "mp3",
            _ => "m4a",
        };
        let kbps = match kbps {
            "192" => "192",
            "256" => "256",
            _ => "128",
        };
        (codec, kbps)
    }

    /// Ключи API: сначала config.json, затем переменные окружения (как в Python-версии).
    pub fn meta_keys(&self) -> crate::meta::Keys {
        crate::meta::Keys {
            spotify_id: env_or("SPOTIFY_CLIENT_ID", &self.spotify_client_id),
            spotify_secret: env_or("SPOTIFY_CLIENT_SECRET", &self.spotify_client_secret),
            lastfm: env_or("LASTFM_API_KEY", &self.lastfm_api_key),
        }
    }

    pub fn music_dir(&self, app_dir: &Path) -> PathBuf {
        let raw = self.music_dir.trim();
        if raw.is_empty() {
            app_dir.join("music")
        } else {
            PathBuf::from(raw)
        }
    }
}

fn env_or(name: &str, value: &str) -> String {
    let trimmed = value.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    std::env::var(name).unwrap_or_default().trim().to_string()
}

/// Подпись пресета для интерфейса: "M4A 192 кбит/с".
pub fn preset_label(preset: &str, ru: bool) -> String {
    let raw = preset.trim().to_lowercase();
    let (codec, kbps) = raw.split_once('_').unwrap_or((raw.as_str(), ""));
    let codec = match codec {
        "mp3" => "MP3",
        _ => "M4A",
    };
    let kbps = match kbps {
        "192" => "192",
        "256" => "256",
        _ => "128",
    };
    if ru {
        format!("{codec} {kbps} кбит/с")
    } else {
        format!("{codec} {kbps} kbps")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_size_is_validated() {
        let mut cfg = Config::default();
        assert_eq!(cfg.cover_size(), 600);
        cfg.cover_size = 1000;
        assert_eq!(cfg.cover_size(), 1000);
        cfg.cover_size = 700;
        assert_eq!(cfg.cover_size(), 600, "чужой размер -> 600");
    }

    #[test]
    fn preset_is_normalised() {
        let mut cfg = Config::default();
        assert_eq!(cfg.preset(), ("m4a", "128"));
        cfg.audio_preset = "mp3_256".into();
        assert_eq!(cfg.preset(), ("mp3", "256"));
        cfg.audio_preset = "FLAC_999".into();
        assert_eq!(cfg.preset(), ("m4a", "128"));
    }

    #[test]
    fn empty_music_dir_is_next_to_app() {
        let cfg = Config::default();
        let app = std::path::Path::new("C:/Apps/MusicTools");
        assert_eq!(cfg.music_dir(app), app.join("music"));
    }
}
