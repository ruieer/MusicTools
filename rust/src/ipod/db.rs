//! Чтение iTunesDB — порт `pygpod/db/parser.py` (только чтение).
//!
//! Каждая запись хранится как есть (`raw`), поэтому неизвестные поля и выравнивание
//! не теряются — это понадобится писателю для побайтового round-trip.
//!
//! Раскладка (nano 2G, БД 1012 треков с реального устройства):
//! `mhbd → mhsd(1|2|3|4|8) → mhlt→mhit→mhod`, `mhlp→mhyp→mhod+mhip`,
//! `mhla→mhia`, `mhli→mhii`. У списков (`mhlt/mhlp/mhla/mhli`) поле по смещению 8 —
//! это количество записей, а не длина.

use std::path::Path;

use crate::i18n::t;

pub const MHBD: &[u8; 4] = b"mhbd";
pub const MHSD: &[u8; 4] = b"mhsd";
pub const MHLT: &[u8; 4] = b"mhlt";
pub const MHIT: &[u8; 4] = b"mhit";
pub const MHOD: &[u8; 4] = b"mhod";
pub const MHLP: &[u8; 4] = b"mhlp";
pub const MHYP: &[u8; 4] = b"mhyp";
pub const MHIP: &[u8; 4] = b"mhip";
pub const MHLA: &[u8; 4] = b"mhla";
pub const MHIA: &[u8; 4] = b"mhia";
pub const MHLI: &[u8; 4] = b"mhli";
pub const MHII: &[u8; 4] = b"mhii";

/// Типы MHOD, которые содержит обычный трек (как в pygpod).
pub const MHOD_TITLE: u32 = 1;
pub const MHOD_PATH: u32 = 2;
pub const MHOD_ALBUM: u32 = 3;
pub const MHOD_ARTIST: u32 = 4;
pub const MHOD_GENRE: u32 = 5;
pub const MHOD_FILETYPE: u32 = 6;
pub const MHOD_COMMENT: u32 = 8;
pub const MHOD_COMPOSER: u32 = 12;
pub const MHOD_GROUPING: u32 = 13;
pub const MHOD_ALBUMARTIST: u32 = 22;

const URL_MHOD_TYPES: [u32; 2] = [15, 16];

/// Узел базы: заголовок записи + разобранные дочерние записи.
#[derive(Debug, Clone)]
pub struct Record {
    pub magic: [u8; 4],
    pub header_len: u32,
    pub total_len: u32,
    /// Байты записи целиком (заголовок + тело), как в файле.
    pub raw: Vec<u8>,
    pub children: Vec<Record>,
}

impl Record {
    pub fn header(&self) -> &[u8] {
        let end = (self.header_len as usize).min(self.raw.len());
        &self.raw[..end]
    }

    pub fn u8_at(&self, offset: usize) -> Option<u8> {
        self.header().get(offset).copied()
    }

    pub fn u16_at(&self, offset: usize) -> Option<u16> {
        let bytes = self.header().get(offset..offset + 2)?;
        Some(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    pub fn u32_at(&self, offset: usize) -> Option<u32> {
        let bytes = self.header().get(offset..offset + 4)?;
        Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    pub fn u64_at(&self, offset: usize) -> Option<u64> {
        let bytes = self.header().get(offset..offset + 8)?;
        let mut buf = [0u8; 8];
        buf.copy_from_slice(bytes);
        Some(u64::from_le_bytes(buf))
    }

    pub fn is(&self, magic: &[u8; 4]) -> bool {
        &self.magic == magic
    }

    pub fn mhod_type(&self) -> Option<u32> {
        if self.is(MHOD) {
            self.u32_at(0x0C)
        } else {
            None
        }
    }

    pub fn mhsd_type(&self) -> Option<u32> {
        if self.is(MHSD) {
            self.u32_at(0x0C)
        } else {
            None
        }
    }

    pub fn mhod(&self, mhod_type: u32) -> Option<&Record> {
        self.children
            .iter()
            .find(|child| child.mhod_type() == Some(mhod_type))
    }

    pub fn mhod_string(&self, mhod_type: u32) -> Option<String> {
        self.mhod(mhod_type).and_then(Record::string_value)
    }

    /// Строка из MHOD: тело после заголовка, с подзаголовком кодировки.
    pub fn string_value(&self) -> Option<String> {
        let mhod_type = self.mhod_type()?;
        let body = self.raw.get(self.header_len as usize..)?;
        if body.len() >= 16 {
            let encoding = u32::from_le_bytes([body[0], body[1], body[2], body[3]]);
            let length = u32::from_le_bytes([body[4], body[5], body[6], body[7]]) as usize;
            if encoding <= 2 && length <= body.len().saturating_sub(16) {
                return Some(decode_string(&body[16..16 + length], encoding));
            }
        }
        // URL-записи (15/16) обычно хранят UTF-8 сразу после заголовка, без подзаголовка
        if URL_MHOD_TYPES.contains(&mhod_type) {
            return Some(String::from_utf8_lossy(body).to_string());
        }
        Some(String::new())
    }
}

fn decode_string(data: &[u8], encoding: u32) -> String {
    if encoding == 2 {
        String::from_utf8_lossy(data).to_string()
    } else {
        let mut units = Vec::with_capacity(data.len() / 2);
        for pair in data.as_chunks::<2>().0 {
            units.push(u16::from_le_bytes([pair[0], pair[1]]));
        }
        String::from_utf16_lossy(&units)
    }
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Track {
    pub dbid: u64,
    pub track_id: u32,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub albumartist: Option<String>,
    pub genre: Option<String>,
    pub composer: Option<String>,
    pub comment: Option<String>,
    pub grouping: Option<String>,
    pub filetype: Option<String>,
    pub ipod_path: Option<String>,
    pub year: u32,
    pub track_number: u32,
    pub total_tracks: u32,
    pub cd_number: u32,
    pub total_cds: u32,
    pub file_size: u32,
    /// Длительность в миллисекундах (mhit `tracklen`).
    pub duration_ms: u32,
    pub bitrate: u32,
    pub sample_rate: u32,
    pub media_type: u32,
    pub artwork_count: u16,
    pub artwork_size: u32,
    pub has_artwork: u8,
    pub header_len: u32,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Playlist {
    pub name: Option<String>,
    pub playlist_id: u64,
    pub playlist_type: u8,
    pub track_ids: Vec<u32>,
}

#[derive(Debug, Clone)]
pub struct Database {
    pub db_version: u32,
    pub platform: u16,
    pub tracks: Vec<Track>,
    pub playlists: Vec<Playlist>,
    /// Некритичные проблемы разбора; при непустом списке запись запрещена.
    pub damage: Vec<String>,
    pub root: Record,
    pub sort_dirty: bool,
}

impl Database {
    pub fn open(path: &Path) -> Result<Database, String> {
        let data = std::fs::read(path).map_err(|ex| format!("{}: {ex}", path.display()))?;
        Database::from_bytes(&data)
    }

    pub fn from_bytes(data: &[u8]) -> Result<Database, String> {
        if data.len() < 12 {
            return Err(t(
                "слишком короткий файл для iTunesDB",
                "file is too short for an iTunesDB",
            )
            .to_string());
        }
        if &data[0..4] != MHBD {
            return Err(format!(
                "{} {:?}",
                t(
                    "не iTunesDB: ожидался mhbd, получено",
                    "not an iTunesDB: expected mhbd, got",
                ),
                String::from_utf8_lossy(&data[0..4])
            ));
        }
        let mut parser = Parser {
            data,
            damage: Vec::new(),
        };
        let root = parser.record(0, data.len()).ok_or_else(|| {
            t("не разобран заголовок mhbd", "mhbd header was not parsed").to_string()
        })?;

        let db_version = root.u32_at(0x10).unwrap_or(0);
        let platform = root.u16_at(0x20).unwrap_or(0);
        let mut tracks = Vec::new();
        let mut playlists = Vec::new();
        for section in &root.children {
            match section.mhsd_type() {
                Some(1) => {
                    if let Some(list) = section.children.iter().find(|child| child.is(MHLT)) {
                        tracks.extend(list.children.iter().map(track_from_record));
                    }
                }
                Some(2) => {
                    if let Some(list) = section.children.iter().find(|child| child.is(MHLP)) {
                        playlists.extend(list.children.iter().map(playlist_from_record));
                    }
                }
                _ => {}
            }
        }
        Ok(Database {
            db_version,
            platform,
            tracks,
            playlists,
            damage: parser.damage,
            root,
            sort_dirty: false,
        })
    }

    /// Главный плейлист (в нём iPod показывает всю библиотеку).
    #[cfg(test)]
    pub fn master_playlist(&self) -> Option<&Playlist> {
        self.playlists
            .iter()
            .find(|playlist| playlist.playlist_type == 1)
    }
}

fn track_from_record(record: &Record) -> Track {
    let s = |mhod_type: u32| record.mhod_string(mhod_type);
    Track {
        dbid: record.u64_at(0x70).unwrap_or(0),
        track_id: record.u32_at(0x10).unwrap_or(0),
        title: s(MHOD_TITLE),
        artist: s(MHOD_ARTIST),
        album: s(MHOD_ALBUM),
        albumartist: s(MHOD_ALBUMARTIST),
        genre: s(MHOD_GENRE),
        composer: s(MHOD_COMPOSER),
        comment: s(MHOD_COMMENT),
        grouping: s(MHOD_GROUPING),
        filetype: s(MHOD_FILETYPE),
        ipod_path: s(MHOD_PATH),
        year: record.u32_at(0x34).unwrap_or(0),
        track_number: record.u32_at(0x2C).unwrap_or(0),
        total_tracks: record.u32_at(0x30).unwrap_or(0),
        cd_number: record.u32_at(0x5C).unwrap_or(0),
        total_cds: record.u32_at(0x60).unwrap_or(0),
        file_size: record.u32_at(0x24).unwrap_or(0),
        duration_ms: record.u32_at(0x28).unwrap_or(0),
        bitrate: record.u32_at(0x38).unwrap_or(0),
        sample_rate: record.u32_at(0x3C).unwrap_or(0),
        media_type: record.u32_at(0xD0).unwrap_or(0),
        artwork_count: record.u16_at(0x7C).unwrap_or(0),
        artwork_size: record.u32_at(0x80).unwrap_or(0),
        has_artwork: record.u8_at(0xA4).unwrap_or(0),
        header_len: record.header_len,
    }
}

fn playlist_from_record(record: &Record) -> Playlist {
    Playlist {
        name: record.mhod_string(MHOD_TITLE),
        playlist_id: record.u64_at(0x1C).unwrap_or(0),
        playlist_type: record.u8_at(0x14).unwrap_or(0),
        track_ids: record
            .children
            .iter()
            .filter(|child| child.is(MHIP))
            .filter_map(|child| child.u32_at(0x18))
            .collect(),
    }
}

struct Parser<'a> {
    data: &'a [u8],
    damage: Vec<String>,
}

impl Parser<'_> {
    fn damage(&mut self, what: &str, offset: usize, detail: &str) {
        self.damage.push(format!(
            "{what} {} {offset}: {detail}, {}",
            t("по смещению", "at offset"),
            t("разобрано не всё", "not fully parsed"),
        ));
    }

    fn u32(&self, offset: usize) -> Option<u32> {
        let bytes = self.data.get(offset..offset + 4)?;
        Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn list_record(magic: &[u8; 4]) -> bool {
        matches!(magic, MHLT | MHLP | MHLA | MHLI)
    }

    fn record(&mut self, offset: usize, parent_end: usize) -> Option<Record> {
        let magic: [u8; 4] = self.data.get(offset..offset + 4)?.try_into().ok()?;
        let header_len = self.u32(offset + 4)?;
        let is_list = Self::list_record(&magic);
        let count = if is_list { self.u32(offset + 8)? } else { 0 };
        let total_len = if is_list { 0 } else { self.u32(offset + 8)? };

        if header_len < 12 || (!is_list && total_len < header_len) {
            self.damage(
                t("запись", "record"),
                offset,
                &format!("header_len={header_len}, total_len={total_len}"),
            );
            return None;
        }
        let limit = parent_end.min(self.data.len());
        if !is_list && (offset + total_len as usize) > limit {
            self.damage(
                t("запись", "record"),
                offset,
                &format!(
                    "{} {total_len} {} {limit}",
                    t("длина", "length"),
                    t("выходит за границу", "exceeds limit"),
                ),
            );
            return None;
        }

        let mut record = Record {
            magic,
            header_len,
            total_len,
            raw: Vec::new(),
            children: Vec::new(),
        };
        if is_list {
            self.list_children(&mut record, offset, count, limit);
            let body: u32 = record.children.iter().map(|child| child.total_len).sum();
            record.total_len = record.header_len + body;
            let end = (offset + record.total_len as usize).min(limit);
            record.raw = self.data[offset..end].to_vec();
        } else {
            let end = offset + total_len as usize;
            record.raw = self.data[offset..end].to_vec();
            match &record.magic {
                m if m == MHBD => self.sections(&mut record, offset, end),
                m if m == MHSD => self.section_children(&mut record, offset, end),
                m if m == MHYP => self.playlist_children(&mut record, offset, end),
                m if m == MHIT || m == MHIP || m == MHIA || m == MHII => {
                    self.mhod_children(&mut record, offset, end)
                }
                _ => {}
            }
        }
        Some(record)
    }

    /// mhbd: секции mhsd до конца базы.
    fn sections(&mut self, record: &mut Record, offset: usize, end: usize) {
        let mut pos = offset + record.header_len as usize;
        while pos < end {
            if self.data.get(pos..pos + 4) != Some(MHSD.as_slice()) {
                self.damage(
                    t("секция", "section"),
                    pos,
                    t("ожидался mhsd", "expected mhsd"),
                );
                break;
            }
            let Some(child) = self.record(pos, end) else {
                break;
            };
            pos += child.total_len as usize;
            record.children.push(child);
        }
    }

    fn section_children(&mut self, record: &mut Record, offset: usize, end: usize) {
        let mhsd_type = record.u32_at(0x0C).unwrap_or(0);
        let expected: Option<&[u8; 4]> = match mhsd_type {
            1 => Some(MHLT),
            2 | 3 => Some(MHLP),
            4 => Some(MHLA),
            8 => Some(MHLI),
            _ => None,
        };
        let Some(expected) = expected else {
            return;
        };
        let pos = offset + record.header_len as usize;
        if self.data.get(pos..pos + 4) == Some(expected.as_slice())
            && let Some(child) = self.record(pos, end)
        {
            record.children.push(child);
        }
    }

    fn list_children(&mut self, record: &mut Record, offset: usize, count: u32, end: usize) {
        let expected: &[u8; 4] = match &record.magic {
            m if m == MHLT => MHIT,
            m if m == MHLP => MHYP,
            m if m == MHLA => MHIA,
            _ => MHII,
        };
        let mut pos = offset + record.header_len as usize;
        for index in 0..count {
            match self.data.get(pos..pos + 4) {
                Some(magic) if magic == expected.as_slice() => {}
                _ => {
                    self.damage(
                        t("список", "list"),
                        pos,
                        &format!(
                            "{} {index} {} {count} {}",
                            t("разобрано", "parsed"),
                            t("из", "of"),
                            t("записей", "records"),
                        ),
                    );
                    break;
                }
            }
            let Some(child) = self.record(pos, end) else {
                break;
            };
            pos += child.total_len as usize;
            record.children.push(child);
        }
    }

    fn mhod_children(&mut self, record: &mut Record, offset: usize, end: usize) {
        let count = record.u32_at(0x0C).unwrap_or(0);
        let mut pos = offset + record.header_len as usize;
        for _ in 0..count {
            if pos + 12 > end || self.data.get(pos..pos + 4) != Some(MHOD.as_slice()) {
                self.damage(
                    t("список MHOD", "MHOD list"),
                    pos,
                    t("ожидался mhod", "expected mhod"),
                );
                break;
            }
            let Some(child) = self.record(pos, end) else {
                break;
            };
            pos += child.total_len as usize;
            record.children.push(child);
        }
    }

    fn playlist_children(&mut self, record: &mut Record, offset: usize, end: usize) {
        let mhod_count = record.u32_at(0x0C).unwrap_or(0);
        let mhip_count = record.u32_at(0x10).unwrap_or(0);
        let mut pos = offset + record.header_len as usize;
        for _ in 0..mhod_count {
            if self.data.get(pos..pos + 4) != Some(MHOD.as_slice()) {
                self.damage(
                    t("плейлист MHOD", "playlist MHOD"),
                    pos,
                    t("ожидался mhod", "expected mhod"),
                );
                pos = end;
                break;
            }
            let Some(child) = self.record(pos, end) else {
                pos = end;
                break;
            };
            pos += child.total_len as usize;
            record.children.push(child);
        }
        for index in 0..mhip_count {
            if pos + 12 > end || self.data.get(pos..pos + 4) != Some(MHIP.as_slice()) {
                self.damage(
                    t("плейлист", "playlist"),
                    pos,
                    &format!(
                        "{} {index} {} {mhip_count}",
                        t("элементов", "items"),
                        t("из", "of"),
                    ),
                );
                break;
            }
            let Some(child) = self.record(pos, end) else {
                break;
            };
            pos += child.total_len as usize;
            record.children.push(child);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_foreign_file() {
        let error = Database::from_bytes(b"not a database at all").unwrap_err();
        assert!(error.contains("не iTunesDB"), "{error}");
    }

    #[test]
    fn decodes_utf16_string() {
        // "AB" в UTF-16LE с подзаголовком кодировки
        let mut body = Vec::new();
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&4u32.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&[0x41, 0x00, 0x42, 0x00]);
        let mut raw = Vec::new();
        raw.extend_from_slice(MHOD);
        raw.extend_from_slice(&24u32.to_le_bytes());
        raw.extend_from_slice(&(24u32 + body.len() as u32).to_le_bytes());
        raw.extend_from_slice(&1u32.to_le_bytes());
        raw.extend_from_slice(&[0u8; 8]);
        raw.extend_from_slice(&body);
        let record = Record {
            magic: *MHOD,
            header_len: 24,
            total_len: raw.len() as u32,
            raw,
            children: Vec::new(),
        };
        assert_eq!(record.string_value().as_deref(), Some("AB"));
    }

    /// Реальная база с iPod: путь задаётся `MT_ITUNESDB`, иначе тест пропускается.
    #[test]
    #[ignore]
    fn reads_real_itunesdb() {
        let path = match std::env::var("MT_ITUNESDB") {
            Ok(path) => path,
            Err(_) => {
                eprintln!("MT_ITUNESDB не задан — тест пропущен");
                return;
            }
        };
        let db = Database::open(Path::new(&path)).expect("база разобрана");
        assert!(db.damage.is_empty(), "повреждений нет: {:?}", db.damage);
        assert!(db.tracks.len() > 900, "треков {}", db.tracks.len());
        assert!(db.db_version > 0, "версия базы {}", db.db_version);
        let master = db.master_playlist().expect("есть главный плейлист");
        assert!(master.name.is_some());
        println!(
            "треков {}, плейлистов {}, версия {}",
            db.tracks.len(),
            db.playlists.len(),
            db.db_version
        );
    }

    /// Сверка с дампом pygpod: `MT_ITUNESDB` и `MT_ORACLE_JSON` (см. `ipod_oracle.py`).
    #[test]
    #[ignore]
    fn matches_pygpod_oracle() {
        #[derive(serde::Deserialize)]
        struct Oracle {
            db_version: u32,
            platform: u16,
            tracks: Vec<OracleTrack>,
            playlists: Vec<OraclePlaylist>,
        }

        #[derive(serde::Deserialize)]
        struct OracleTrack {
            dbid: u64,
            track_id: u32,
            title: Option<String>,
            artist: Option<String>,
            album: Option<String>,
            albumartist: Option<String>,
            genre: Option<String>,
            composer: Option<String>,
            comment: Option<String>,
            grouping: Option<String>,
            filetype: Option<String>,
            ipod_path: Option<String>,
            year: u32,
            track_number: u32,
            total_tracks: u32,
            cd_number: u32,
            total_cds: u32,
            file_size: u32,
            duration_ms: u32,
            bitrate: u32,
            sample_rate: u32,
            media_type: u32,
            artwork_count: u16,
            artwork_size: u32,
            has_artwork: u8,
        }

        #[derive(serde::Deserialize)]
        struct OraclePlaylist {
            name: Option<String>,
            playlist_id: u64,
            playlist_type: u8,
            track_ids: Vec<u32>,
        }

        let (Ok(db_path), Ok(oracle_path)) = (
            std::env::var("MT_ITUNESDB"),
            std::env::var("MT_ORACLE_JSON"),
        ) else {
            eprintln!("MT_ITUNESDB/MT_ORACLE_JSON не заданы — тест пропущен");
            return;
        };
        let oracle: Oracle =
            serde_json::from_str(&std::fs::read_to_string(&oracle_path).expect("дамп прочитан"))
                .expect("дамп разобран");
        let db = Database::open(Path::new(&db_path)).expect("база разобрана");

        assert!(db.damage.is_empty(), "повреждений нет: {:?}", db.damage);
        assert_eq!(db.db_version, oracle.db_version, "версия базы");
        assert_eq!(db.platform, oracle.platform, "платформа");
        assert_eq!(db.tracks.len(), oracle.tracks.len(), "число треков");

        for (index, (got, want)) in db.tracks.iter().zip(&oracle.tracks).enumerate() {
            let expected = Track {
                dbid: want.dbid,
                track_id: want.track_id,
                title: want.title.clone(),
                artist: want.artist.clone(),
                album: want.album.clone(),
                albumartist: want.albumartist.clone(),
                genre: want.genre.clone(),
                composer: want.composer.clone(),
                comment: want.comment.clone(),
                grouping: want.grouping.clone(),
                filetype: want.filetype.clone(),
                ipod_path: want.ipod_path.clone(),
                year: want.year,
                track_number: want.track_number,
                total_tracks: want.total_tracks,
                cd_number: want.cd_number,
                total_cds: want.total_cds,
                file_size: want.file_size,
                duration_ms: want.duration_ms,
                bitrate: want.bitrate,
                sample_rate: want.sample_rate,
                media_type: want.media_type,
                artwork_count: want.artwork_count,
                artwork_size: want.artwork_size,
                has_artwork: want.has_artwork,
                header_len: got.header_len,
            };
            assert_eq!(got, &expected, "трек №{index}");
        }

        assert_eq!(
            db.playlists.len(),
            oracle.playlists.len(),
            "число плейлистов"
        );
        for (index, (got, want)) in db.playlists.iter().zip(&oracle.playlists).enumerate() {
            let expected = Playlist {
                name: want.name.clone(),
                playlist_id: want.playlist_id,
                playlist_type: want.playlist_type,
                track_ids: want.track_ids.clone(),
            };
            assert_eq!(got, &expected, "плейлист №{index}");
        }
        println!(
            "сверено с pygpod: {} треков, {} плейлистов",
            db.tracks.len(),
            db.playlists.len()
        );
    }
}
