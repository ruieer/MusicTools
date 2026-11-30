//! Чтение и запись обычных полей тега (аналог mutagen-части audio_io.py).

use std::path::Path;

use lofty::config::WriteOptions;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::prelude::Accessor;
use lofty::read_from_path;
use lofty::tag::Tag;
use lofty::tag::items::Timestamp;

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Fields {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub year: Option<u32>,
    pub genre: Option<String>,
}

pub fn read(path: &Path) -> Option<Fields> {
    let tagged = read_from_path(path).ok()?;
    let tag = tagged.primary_tag().or_else(|| tagged.first_tag())?;
    Some(Fields {
        title: tag.title().map(|value| value.to_string()),
        artist: tag.artist().map(|value| value.to_string()),
        album: tag.album().map(|value| value.to_string()),
        year: tag.date().map(|date| u32::from(date.year)),
        genre: tag.genre().map(|value| value.to_string()),
    })
}

pub fn write(path: &Path, fields: &Fields) -> Result<(), String> {
    let mut tagged = read_from_path(path).map_err(|ex| ex.to_string())?;
    if tagged.primary_tag().is_none() && tagged.first_tag().is_none() {
        let tag_type = tagged.file_type().primary_tag_type();
        tagged.insert_tag(Tag::new(tag_type));
    }
    let tag = match tagged.primary_tag_mut() {
        Some(tag) => tag,
        None => tagged
            .first_tag_mut()
            .ok_or_else(|| "в файле нет тега".to_string())?,
    };
    if let Some(value) = &fields.title {
        tag.set_title(value.clone());
    }
    if let Some(value) = &fields.artist {
        tag.set_artist(value.clone());
    }
    if let Some(value) = &fields.album {
        tag.set_album(value.clone());
    }
    if let Some(year) = fields.year {
        tag.set_date(Timestamp {
            year: u16::try_from(year).unwrap_or(0),
            ..Timestamp::default()
        });
    }
    if let Some(value) = &fields.genre {
        tag.set_genre(value.clone());
    }
    tagged
        .save_to_path(path, WriteOptions::default())
        .map_err(|ex| ex.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Тег переживает запись и чтение на реальном m4a.
    #[test]
    fn writes_and_reads_tags_in_m4a() {
        crate::env::setup();
        let Some(ffmpeg) = crate::env::which("ffmpeg") else {
            eprintln!("ffmpeg не найден — тест пропущен");
            return;
        };
        let dir = std::env::temp_dir().join(format!("mt_rs_tags_{}", std::process::id()));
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

        let fields = Fields {
            title: Some("Tender Sugar".into()),
            artist: Some("Akira Yamaoka".into()),
            album: Some("Silent Hill 4".into()),
            year: Some(2004),
            genre: Some("Soundtrack".into()),
        };
        write(&track, &fields).expect("записано");
        assert_eq!(read(&track), Some(fields));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
