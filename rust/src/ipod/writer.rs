//! Запись iTunesDB — порт `pygpod/db/writer.py` + создание новых треков.
//!
//! Записи пишутся из сохранённых байтов (`Record::raw`), поэтому неизвестные поля и
//! выравнивание не меняются. Пересчитываются только длины и счётчики, которые зависят
//! от числа дочерних записей: `mhbd.total_len/num_children`, `mhsd.total_len`,
//! `mhlt/mhlp/mhla/mhli` — количество записей, `mhit/mhii`, `mhyp` — счётчики MHOD/MHIP.
//!
//! Новый трек строится из заголовка существующего трека того же устройства: так
//! сохраняются аппаратные константы nano 2G, а персональные поля (id, пути, размеры,
//! времена, счётчики прослушиваний, обложки) обнуляются и заполняются заново.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::i18n::t;

use super::db::{
    Database, MHBD, MHIA, MHII, MHIP, MHIT, MHLA, MHLI, MHLP, MHLT, MHOD, MHOD_ALBUM,
    MHOD_ALBUMARTIST, MHOD_ARTIST, MHOD_COMMENT, MHOD_COMPOSER, MHOD_FILETYPE, MHOD_GENRE,
    MHOD_GROUPING, MHOD_PATH, MHOD_TITLE, MHSD, MHYP, Record,
};

/// Секунды между 1904-01-01 (эпоха Mac) и 1970-01-01.
const MAC_EPOCH_OFFSET: u64 = 2_082_844_800;
/// Длина заголовка MHOD по умолчанию (как в pygpod).
const MHOD_HEADER_LEN: u32 = 24;
/// Длина заголовка MHIP по умолчанию.
const MHIP_HEADER_LEN: u32 = 76;
/// Длина заголовка MHIT для нового трека в пустой базе (как `DEFAULT_MHIT_HEADER_LEN` в pygpod).
const BLANK_MHIT_HEADER_LEN: u32 = 584;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrackEdits {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub albumartist: Option<String>,
    pub genre: Option<String>,
    pub year: Option<u32>,
    pub track_number: Option<u32>,
}

/// Что нужно для добавления трека в базу.
#[derive(Debug, Clone, Default)]
pub struct NewTrack {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub albumartist: String,
    pub genre: String,
    pub composer: String,
    pub comment: String,
    pub grouping: String,
    pub year: u32,
    pub track_number: u32,
    pub total_tracks: u32,
    pub cd_number: u32,
    pub total_cds: u32,
    pub duration_ms: u32,
    pub file_size: u32,
    pub bitrate: u32,
    pub sample_rate: u32,
    /// Путь в виде `:iPod_Control:Music:F03:file.m4a`.
    pub ipod_path: String,
}

/// Сериализует базу целиком. При найденных повреждениях запись запрещена.
pub fn write_database(db: &Database) -> Result<Vec<u8>, String> {
    if !db.damage.is_empty() {
        return Err(format!(
            "{} {}",
            t(
                "база повреждена, запись запрещена:",
                "database is damaged, writing is refused:"
            ),
            db.damage.join("; ")
        ));
    }
    let mut root = db.root.clone();
    if db.sort_dirty || super::sort::missing_indexes(&root) {
        super::sort::rebuild(&mut root);
    }
    Ok(write_record(&root))
}

fn write_record(record: &Record) -> Vec<u8> {
    match &record.magic {
        magic if magic == MHOD => {
            let mut header = record.header().to_vec();
            let total_len = record.raw.len() as u32;
            put_u32(&mut header, 8, total_len);
            let mut out = header;
            let body = record.header_len as usize;
            out.extend_from_slice(record.raw.get(body..).unwrap_or(&[]));
            out
        }
        magic if magic == MHBD => {
            let children = write_children(record);
            let mut header = record.header().to_vec();
            let total_len = (header.len() + children.len()) as u32;
            put_u32(&mut header, 8, total_len);
            put_u32(&mut header, 0x14, record.children.len() as u32);
            concat(header, children)
        }
        magic if magic == MHSD => {
            if record.children.is_empty() {
                return record.raw.clone();
            }
            let children = write_children(record);
            let mut header = record.header().to_vec();
            let total_len = (header.len() + children.len()) as u32;
            put_u32(&mut header, 8, total_len);
            concat(header, children)
        }
        magic if magic == MHLT || magic == MHLP || magic == MHLA || magic == MHLI => {
            let children = write_children(record);
            let mut header = record.header().to_vec();
            put_u32(&mut header, 8, record.children.len() as u32);
            concat(header, children)
        }
        magic if magic == MHYP => {
            let children = write_children(record);
            let mhod_count = record
                .children
                .iter()
                .filter(|child| child.is(MHOD))
                .count() as u32;
            let mhip_count = record
                .children
                .iter()
                .filter(|child| child.is(MHIP))
                .count() as u32;
            let mut header = record.header().to_vec();
            put_u32(&mut header, 0x0C, mhod_count);
            put_u32(&mut header, 0x10, mhip_count);
            let total_len = (header.len() + children.len()) as u32;
            put_u32(&mut header, 8, total_len);
            concat(header, children)
        }
        magic if magic == MHIT || magic == MHIP || magic == MHIA || magic == MHII => {
            let children = write_children(record);
            let mhod_count = record
                .children
                .iter()
                .filter(|child| child.is(MHOD))
                .count() as u32;
            let mut header = record.header().to_vec();
            put_u32(&mut header, 0x0C, mhod_count);
            let total_len = (header.len() + children.len()) as u32;
            put_u32(&mut header, 8, total_len);
            concat(header, children)
        }
        _ => record.raw.clone(),
    }
}

fn write_children(record: &Record) -> Vec<u8> {
    let mut out = Vec::new();
    for child in &record.children {
        out.extend_from_slice(&write_record(child));
    }
    out
}

fn concat(header: Vec<u8>, body: Vec<u8>) -> Vec<u8> {
    let mut out = header;
    out.extend_from_slice(&body);
    out
}

fn put_u16(buf: &mut [u8], offset: usize, value: u16) {
    if let Some(slot) = buf.get_mut(offset..offset + 2) {
        slot.copy_from_slice(&value.to_le_bytes());
    }
}

fn put_u32(buf: &mut [u8], offset: usize, value: u32) {
    if let Some(slot) = buf.get_mut(offset..offset + 4) {
        slot.copy_from_slice(&value.to_le_bytes());
    }
}

fn put_u64(buf: &mut [u8], offset: usize, value: u64) {
    if let Some(slot) = buf.get_mut(offset..offset + 8) {
        slot.copy_from_slice(&value.to_le_bytes());
    }
}

/// Текущее время в эпохе Mac (как в базе iPod).
pub fn now_mac() -> u32 {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    (seconds + MAC_EPOCH_OFFSET) as u32
}

/// Что появилось в базе после добавления трека.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AddedTrack {
    pub dbid: u64,
    pub track_id: u32,
}

/// Добавляет трек в базу и в главный плейлист.
pub fn add_track(db: &mut Database, track: &NewTrack) -> Result<AddedTrack, String> {
    if track.ipod_path.is_empty() {
        return Err(t(
            "пустой путь трека на iPod",
            "track path on the iPod is empty",
        )
        .to_string());
    }
    let dbid = new_dbid(db);
    let track_id = db.tracks.iter().map(|t| t.track_id).max().unwrap_or(0) + 1;

    // Пустая база (свежий iPod после восстановления) не содержит треков, поэтому
    // заголовок MHIT собирается с нуля — как `_create_mhit` в pygpod.
    let template = {
        let mhlt = find_mhlt(&db.root).ok_or(t(
            "в базе нет списка треков mhlt",
            "the database has no mhlt track list",
        ))?;
        mhlt.children
            .first()
            .cloned()
            .unwrap_or_else(blank_mhit_template)
    };

    let mhit = new_mhit(&template, track, track_id, dbid);
    {
        let mhlt = find_mhlt_mut(&mut db.root).ok_or(t(
            "в базе нет списка треков mhlt",
            "the database has no mhlt track list",
        ))?;
        mhlt.children.push(mhit);
    }
    add_to_master_playlist(&mut db.root, track_id)?;
    db.sort_dirty = true;
    db.tracks.push(super::db::Track {
        dbid,
        track_id,
        title: Some(track.title.clone()),
        artist: Some(track.artist.clone()),
        album: Some(track.album.clone()),
        albumartist: Some(track.albumartist.clone()),
        genre: Some(track.genre.clone()),
        composer: Some(track.composer.clone()),
        comment: Some(track.comment.clone()),
        grouping: Some(track.grouping.clone()),
        filetype: Some(file_type_name(&track.ipod_path).to_string()),
        ipod_path: Some(track.ipod_path.clone()),
        year: track.year,
        track_number: track.track_number,
        total_tracks: track.total_tracks,
        cd_number: track.cd_number,
        total_cds: track.total_cds,
        file_size: track.file_size,
        duration_ms: track.duration_ms,
        bitrate: track.bitrate,
        sample_rate: track.sample_rate,
        media_type: 1,
        artwork_count: 0,
        artwork_size: 0,
        has_artwork: 0,
        header_len: template.header_len,
    });
    Ok(AddedTrack { dbid, track_id })
}

pub fn edit_track(db: &mut Database, dbid: u64, edits: &TrackEdits) -> Result<(), String> {
    if edits.title.as_ref().is_some_and(|title| title.is_empty()) {
        return Err(t("Название не может быть пустым", "the title cannot be empty").to_string());
    }
    let mhlt = find_mhlt_mut(&mut db.root).ok_or(t(
        "в базе нет списка треков mhlt",
        "the database has no mhlt track list",
    ))?;
    let mhit = mhlt
        .children
        .iter_mut()
        .find(|child| child.is(MHIT) && child.u64_at(0x70) == Some(dbid))
        .ok_or_else(|| {
            format!(
                "{} dbid={dbid} {}",
                t("трек", "track"),
                t("не найден в iTunesDB", "was not found in iTunesDB"),
            )
        })?;
    for (mhod_type, value) in [
        (MHOD_TITLE, &edits.title),
        (MHOD_ARTIST, &edits.artist),
        (MHOD_ALBUM, &edits.album),
        (MHOD_ALBUMARTIST, &edits.albumartist),
        (MHOD_GENRE, &edits.genre),
    ] {
        if let Some(value) = value {
            set_string_mhod(mhit, mhod_type, value);
        }
    }
    if let Some(year) = edits.year {
        put_u32(&mut mhit.raw, 0x34, year);
    }
    if let Some(track_number) = edits.track_number {
        put_u32(&mut mhit.raw, 0x2C, track_number);
    }
    if let Some(track) = db.tracks.iter_mut().find(|track| track.dbid == dbid) {
        if let Some(value) = &edits.title {
            track.title = Some(value.clone());
        }
        if let Some(value) = &edits.artist {
            track.artist = Some(value.clone());
        }
        if let Some(value) = &edits.album {
            track.album = Some(value.clone());
        }
        if let Some(value) = &edits.albumartist {
            track.albumartist = Some(value.clone());
        }
        if let Some(value) = &edits.genre {
            track.genre = Some(value.clone());
        }
        if let Some(value) = edits.year {
            track.year = value;
        }
        if let Some(value) = edits.track_number {
            track.track_number = value;
        }
    }
    if (edits.album.is_some() || edits.albumartist.is_some() || edits.artist.is_some())
        && let Some(track) = db.tracks.iter().find(|track| track.dbid == dbid).cloned()
    {
        let album_id = ensure_album(
            db,
            &track.album.unwrap_or_default(),
            &track.albumartist.unwrap_or_default(),
        );
        let artist_id = ensure_artist(db, &track.artist.unwrap_or_default());
        set_track_groups(db, dbid, album_id, artist_id);
    }
    db.sort_dirty = true;
    Ok(())
}

pub fn remove_tracks(db: &mut Database, dbids: &[u64]) -> Result<Vec<super::db::Track>, String> {
    let wanted: std::collections::HashSet<u64> = dbids.iter().copied().collect();
    let removed: Vec<_> = db
        .tracks
        .iter()
        .filter(|track| wanted.contains(&track.dbid))
        .cloned()
        .collect();
    if removed.len() != wanted.len() {
        return Err(t(
            "Часть треков уже нет в базе — обновите список",
            "some tracks are no longer in the database — refresh the list",
        )
        .to_string());
    }
    let track_ids: std::collections::HashSet<u32> =
        removed.iter().map(|track| track.track_id).collect();
    let mhlt = find_mhlt_mut(&mut db.root).ok_or(t(
        "в базе нет списка треков mhlt",
        "the database has no mhlt track list",
    ))?;
    mhlt.children.retain(|child| {
        !(child.is(MHIT)
            && child
                .u64_at(0x70)
                .is_some_and(|dbid| wanted.contains(&dbid)))
    });
    let album_ids: std::collections::HashSet<u32> = mhlt
        .children
        .iter()
        .filter_map(|child| child.u32_at(0x120))
        .collect();
    let artist_ids: std::collections::HashSet<u32> = mhlt
        .children
        .iter()
        .filter_map(|child| child.u32_at(0x1E0))
        .collect();
    for (section_type, used) in [(4u32, album_ids), (8, artist_ids)] {
        if let Some(list) = section_list_mut(&mut db.root, section_type) {
            list.children.retain(|item| {
                item.u32_at(0x10)
                    .is_some_and(|id| id == 0 || used.contains(&id))
            });
        }
    }
    remove_playlist_members(&mut db.root, &track_ids);
    db.tracks.retain(|track| !wanted.contains(&track.dbid));
    db.sort_dirty = true;
    Ok(removed)
}

fn set_string_mhod(record: &mut Record, mhod_type: u32, value: &str) {
    record
        .children
        .retain(|child| child.mhod_type() != Some(mhod_type));
    if !value.is_empty() {
        record.children.push(string_mhod(mhod_type, value));
    }
}

fn remove_playlist_members(record: &mut Record, track_ids: &std::collections::HashSet<u32>) {
    record.children.retain(|child| {
        !(child.is(MHIP)
            && child
                .u32_at(0x18)
                .is_some_and(|track_id| track_ids.contains(&track_id)))
    });
    for child in &mut record.children {
        remove_playlist_members(child, track_ids);
    }
}

fn find_mhlt(root: &Record) -> Option<&Record> {
    root.children
        .iter()
        .filter(|section| section.is(MHSD) && section.mhsd_type() == Some(1))
        .flat_map(|section| section.children.iter())
        .find(|child| child.is(MHLT))
}

pub(crate) fn find_mhlt_mut(root: &mut Record) -> Option<&mut Record> {
    root.children
        .iter_mut()
        .filter(|section| section.is(MHSD) && section.mhsd_type() == Some(1))
        .flat_map(|section| section.children.iter_mut())
        .find(|child| child.is(MHLT))
}

fn add_to_master_playlist(root: &mut Record, track_id: u32) -> Result<(), String> {
    let playlist = root
        .children
        .iter_mut()
        .filter(|section| section.is(MHSD) && section.mhsd_type() == Some(2))
        .flat_map(|section| section.children.iter_mut())
        .filter(|child| child.is(MHLP))
        .flat_map(|list| list.children.iter_mut())
        .find(|playlist| playlist.is(MHYP) && playlist.u8_at(0x14) == Some(1))
        .ok_or(t(
            "в базе нет главного плейлиста",
            "the database has no master playlist",
        ))?;
    let position = playlist
        .children
        .iter()
        .filter(|child| child.is(MHIP))
        .count() as u32;
    playlist.children.push(new_mhip(track_id, position));
    Ok(())
}

/// Новый элемент плейлиста: MHOD типа 100 с номером позиции.
pub(crate) fn new_mhip(track_id: u32, position: u32) -> Record {
    let mut header = vec![0u8; MHIP_HEADER_LEN as usize];
    header[0..4].copy_from_slice(MHIP);
    put_u32(&mut header, 4, MHIP_HEADER_LEN);
    put_u32(&mut header, 0x0C, 1);
    put_u32(&mut header, 0x18, track_id);

    let mut body = vec![0u8; 20];
    put_u32(&mut body, 0, position);
    let mut mhod_header = vec![0u8; MHOD_HEADER_LEN as usize];
    mhod_header[0..4].copy_from_slice(MHOD);
    put_u32(&mut mhod_header, 4, MHOD_HEADER_LEN);
    put_u32(&mut mhod_header, 0x0C, 100);
    let mut mhod_raw = mhod_header;
    mhod_raw.extend_from_slice(&body);
    let mhod_len = mhod_raw.len() as u32;
    put_u32(&mut mhod_raw, 8, mhod_len);
    let order_mhod = Record {
        magic: *MHOD,
        header_len: MHOD_HEADER_LEN,
        total_len: mhod_raw.len() as u32,
        raw: mhod_raw,
        children: Vec::new(),
    };

    let total_len = MHIP_HEADER_LEN + order_mhod.total_len;
    put_u32(&mut header, 8, total_len);
    Record {
        magic: *MHIP,
        header_len: MHIP_HEADER_LEN,
        total_len,
        raw: header,
        children: vec![order_mhod],
    }
}

/// Шаблон MHIT для базы без треков: пустой заголовок с константами pygpod.
fn blank_mhit_template() -> Record {
    let mut header = vec![0u8; BLANK_MHIT_HEADER_LEN as usize];
    header[0..4].copy_from_slice(MHIT);
    put_u32(&mut header, 4, BLANK_MHIT_HEADER_LEN);
    put_u16(&mut header, 0x7E, 0xFFFF); // unk_0x7e
    put_u16(&mut header, 0x90, 12); // unk_0x90
    // unk_0x134: шесть байтов 0x80 (как пишет pygpod)
    if let Some(slot) = header.get_mut(0x134..0x13A) {
        slot.fill(0x80);
    }
    put_u32(&mut header, 0x168, 1); // unk_0x168
    Record {
        magic: *MHIT,
        header_len: BLANK_MHIT_HEADER_LEN,
        total_len: BLANK_MHIT_HEADER_LEN,
        raw: header,
        children: Vec::new(),
    }
}

/// Новый mhit: заголовок берётся у трека-шаблона, поля трека обнуляются и заполняются.
fn new_mhit(template: &Record, track: &NewTrack, track_id: u32, dbid: u64) -> Record {
    let header_len = template.header_len as usize;
    let mut header = template.header().to_vec();
    header.resize(header_len, 0);
    let now = now_mac();

    // Поля, которые у каждого трека свои.
    put_u32(&mut header, 0x10, track_id);
    put_u32(&mut header, 0x14, 1); // visible
    header[0x18..0x1C].copy_from_slice(&file_type_marker(&track.ipod_path));
    header[0x1C] = 0; // type1: аудио
    header[0x1D] = 0; // type2: не видео
    header[0x1E] = 0; // не сборник
    header[0x1F] = 0; // рейтинг
    put_u32(&mut header, 0x20, now); // time_modified
    put_u32(&mut header, 0x24, track.file_size);
    put_u32(&mut header, 0x28, track.duration_ms);
    put_u32(&mut header, 0x2C, track.track_number);
    put_u32(&mut header, 0x30, track.total_tracks);
    put_u32(&mut header, 0x34, track.year);
    put_u32(&mut header, 0x38, track.bitrate);
    let sample_rate = if track.sample_rate == 0 {
        44100
    } else {
        track.sample_rate
    };
    // Сэмплрейт хранится в старших 16 битах (как пишет iTunes).
    put_u32(&mut header, 0x3C, sample_rate << 16);
    put_u32(&mut header, 0x40, 0); // volume
    put_u32(&mut header, 0x44, 0); // start_time
    put_u32(&mut header, 0x48, 0); // stop_time
    put_u32(&mut header, 0x4C, 0); // soundcheck
    put_u32(&mut header, 0x50, 0); // play_count
    put_u32(&mut header, 0x54, 0); // play_count2
    put_u32(&mut header, 0x58, 0); // time_played
    put_u32(&mut header, 0x5C, track.cd_number);
    put_u32(&mut header, 0x60, track.total_cds);
    put_u32(&mut header, 0x64, 0); // drm_userid
    put_u32(&mut header, 0x68, now); // time_added
    put_u32(&mut header, 0x6C, 0); // bookmark_time
    put_u64(&mut header, 0x70, dbid);
    put_u32(&mut header, 0x7C, 0); // artwork_count
    put_u32(&mut header, 0x80, 0); // artwork_size
    put_u32(&mut header, 0x84, 0);
    put_u32(&mut header, 0x88, (sample_rate as f32).to_bits()); // samplerate_float
    put_u32(&mut header, 0x8C, 0); // time_released
    put_u32(&mut header, 0x94, 0);
    put_u32(&mut header, 0x98, 0);
    put_u32(&mut header, 0xA4, 0); // has_artwork и флаги
    put_u64(&mut header, 0xA8, dbid); // dbid2
    if header_len >= 0xB3 {
        header[0xB0] = 0; // lyrics_flag
        header[0xB1] = 0; // movie_flag
        header[0xB2] = 0x02; // mark_unplayed
    }
    put_u32(&mut header, 0xB4, 0);
    put_u32(&mut header, 0xB8, 0); // pregap
    put_u64(&mut header, 0xBC, 0); // sample_count
    put_u32(&mut header, 0xC4, 0);
    put_u32(&mut header, 0xC8, 0); // postgap
    put_u32(&mut header, 0xCC, 0);
    put_u32(&mut header, 0xD0, 1); // media_type: аудио
    put_u32(&mut header, 0xD4, 0); // season
    put_u32(&mut header, 0xD8, 0); // episode
    put_u32(&mut header, 0xF4, 0);
    put_u32(&mut header, 0xF8, 0); // gapless_data
    put_u32(&mut header, 0x100, 0); // gapless flags
    put_u32(&mut header, 0x160, 0); // mhii_link

    let filetype = file_type_name(&track.ipod_path);
    let strings: [(u32, &str); 10] = [
        (MHOD_TITLE, &track.title),
        (MHOD_ARTIST, &track.artist),
        (MHOD_ALBUM, &track.album),
        (MHOD_GENRE, &track.genre),
        (MHOD_FILETYPE, filetype),
        (MHOD_COMMENT, &track.comment),
        (MHOD_COMPOSER, &track.composer),
        (MHOD_PATH, &track.ipod_path),
        (MHOD_ALBUMARTIST, &track.albumartist),
        (MHOD_GROUPING, &track.grouping),
    ];
    let mut children = Vec::new();
    for (mhod_type, value) in strings {
        if !value.is_empty() {
            children.push(string_mhod(mhod_type, value));
        }
    }

    Record {
        magic: *MHIT,
        header_len: header_len as u32,
        total_len: 0,
        raw: header,
        children,
    }
}

/// Строковый MHOD в UTF-16LE — так их пишет iTunes и pygpod по умолчанию.
pub(crate) fn string_mhod(mhod_type: u32, text: &str) -> Record {
    let mut body = Vec::with_capacity(16 + text.len() * 2);
    body.extend_from_slice(&0u32.to_le_bytes()); // кодировка: UTF-16LE
    // длина — в байтах UTF-16, а не UTF-8 (для кириллицы они различаются вдвое)
    let units: Vec<u16> = text.encode_utf16().collect();
    body.extend_from_slice(&(units.len() as u32 * 2).to_le_bytes());
    body.extend_from_slice(&1u32.to_le_bytes());
    body.extend_from_slice(&0u32.to_le_bytes());
    for unit in units {
        body.extend_from_slice(&unit.to_le_bytes());
    }

    let mut raw = vec![0u8; MHOD_HEADER_LEN as usize];
    raw[0..4].copy_from_slice(MHOD);
    put_u32(&mut raw, 4, MHOD_HEADER_LEN);
    put_u32(&mut raw, 0x0C, mhod_type);
    raw.extend_from_slice(&body);
    let total_len = raw.len() as u32;
    put_u32(&mut raw, 8, total_len);

    Record {
        magic: *MHOD,
        header_len: MHOD_HEADER_LEN,
        total_len: raw.len() as u32,
        raw,
        children: Vec::new(),
    }
}

fn file_type_marker(path: &str) -> [u8; 4] {
    let extension = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match extension.as_str() {
        "mp3" => *b" 3PM",
        "m4a" | "m4b" | "aac" => *b" A4M",
        "wav" => *b" VAW",
        "aif" | "aiff" => *b"FFIA",
        _ => *b" A4M",
    }
}

fn file_type_name(path: &str) -> &'static str {
    let extension = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match extension.as_str() {
        "mp3" => "MPEG audio file",
        "wav" => "WAV audio file",
        "aif" | "aiff" => "AIFF audio file",
        _ => "AAC audio file",
    }
}

fn new_dbid(db: &Database) -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(1);
    let mut candidate = nanos ^ 0x9E37_79B9_7F4A_7C15;
    while candidate == 0 || db.tracks.iter().any(|track| track.dbid == candidate) {
        candidate = candidate.wrapping_add(0x9E37_79B9_7F4A_7C15).max(1);
    }
    candidate
}

/// Плейлист с таким именем; создаётся в секциях 2 и 3, если его ещё нет.
pub fn ensure_playlist(db: &mut Database, name: &str) -> Result<u64, String> {
    if let Some(id) = playlist_id_by_name(&db.root, name) {
        return Ok(id);
    }
    let playlist_id = db
        .playlists
        .iter()
        .map(|playlist| playlist.playlist_id)
        .max()
        .unwrap_or(0)
        + 1;
    let mut header = vec![0u8; 108];
    header[0..4].copy_from_slice(MHYP);
    put_u32(&mut header, 4, 108);
    header[0x14] = 0; // обычный плейлист
    put_u32(&mut header, 0x18, now_mac());
    put_u64(&mut header, 0x1C, playlist_id);
    let mut playlist = Record {
        magic: *MHYP,
        header_len: 108,
        total_len: 0,
        raw: header,
        children: vec![string_mhod(MHOD_TITLE, name), playlist_prefs_mhod()],
    };
    playlist.total_len = 108 + playlist.children.iter().map(|c| c.total_len).sum::<u32>();

    append_playlist(&mut db.root, 2, playlist.clone())?;
    let _ = append_playlist(&mut db.root, 3, playlist);
    db.playlists.push(super::db::Playlist {
        name: Some(name.to_string()),
        playlist_id,
        playlist_type: 0,
        track_ids: Vec::new(),
    });
    Ok(playlist_id)
}

/// Добавляет трек в плейлист (и в его копию в секции 3).
pub fn add_track_to_playlist(
    db: &mut Database,
    playlist_id: u64,
    track_id: u32,
) -> Result<(), String> {
    let playlist = find_playlist_mut(&mut db.root, 2, playlist_id).ok_or_else(|| {
        format!(
            "{} {playlist_id} {}",
            t("плейлист", "playlist"),
            t("не найден", "was not found"),
        )
    })?;
    let position = playlist
        .children
        .iter()
        .filter(|child| child.is(MHIP))
        .count() as u32;
    playlist.children.push(new_mhip(track_id, position));
    if let Some(mirror) = find_playlist_mut(&mut db.root, 3, playlist_id) {
        let position = mirror
            .children
            .iter()
            .filter(|child| child.is(MHIP))
            .count() as u32;
        mirror.children.push(new_mhip(track_id, position));
    }
    Ok(())
}

/// `album_id` альбома (создаёт запись в списке альбомов секции 4).
pub fn ensure_album(db: &mut Database, album: &str, album_artist: &str) -> u32 {
    if album.is_empty() {
        return 0;
    }
    let Some(list) = section_list_mut(&mut db.root, 4) else {
        return 0;
    };
    let mut next_id = 1;
    for item in &list.children {
        let id = item.u32_at(0x10).unwrap_or(0);
        next_id = next_id.max(id + 1);
        if item.mhod_string(200).as_deref() == Some(album)
            && item.mhod_string(201).unwrap_or_default() == album_artist
        {
            return id;
        }
    }
    let mut header = vec![0u8; 88];
    header[0..4].copy_from_slice(MHIA);
    put_u32(&mut header, 4, 88);
    put_u32(&mut header, 0x10, next_id);
    put_u32(&mut header, 0x1C, 2);
    let mut item = Record {
        magic: *MHIA,
        header_len: 88,
        total_len: 88,
        raw: header,
        children: vec![string_mhod(200, album)],
    };
    if !album_artist.is_empty() {
        item.children.push(string_mhod(201, album_artist));
    }
    item.total_len = 88
        + item
            .children
            .iter()
            .map(|child| child.total_len)
            .sum::<u32>();
    list.children.push(item);
    next_id
}

/// `artist_id` исполнителя (создаёт запись в списке исполнителей секции 8).
pub fn ensure_artist(db: &mut Database, artist: &str) -> u32 {
    if artist.is_empty() {
        return 0;
    }
    let Some(list) = section_list_mut(&mut db.root, 8) else {
        return 0;
    };
    let mut next_id = 1;
    for item in &list.children {
        let id = item.u32_at(0x10).unwrap_or(0);
        next_id = next_id.max(id + 1);
        if item.mhod_string(300).as_deref() == Some(artist) {
            return id;
        }
    }
    let mut header = vec![0u8; 80];
    header[0..4].copy_from_slice(MHII);
    put_u32(&mut header, 4, 80);
    put_u32(&mut header, 0x10, next_id);
    put_u32(&mut header, 0x1C, 2);
    let mut item = Record {
        magic: *MHII,
        header_len: 80,
        total_len: 80,
        raw: header,
        children: vec![string_mhod(300, artist)],
    };
    item.total_len = 80
        + item
            .children
            .iter()
            .map(|child| child.total_len)
            .sum::<u32>();
    list.children.push(item);
    next_id
}

/// Прописывает треку ссылки на альбом (0x120) и исполнителя (0x1E0).
pub fn set_track_groups(db: &mut Database, dbid: u64, album_id: u32, artist_id: u32) {
    let Some(mhlt) = find_mhlt_mut(&mut db.root) else {
        return;
    };
    let Some(mhit) = mhlt
        .children
        .iter_mut()
        .find(|child| child.is(MHIT) && child.u64_at(0x70) == Some(dbid))
    else {
        return;
    };
    put_u32(&mut mhit.raw, 0x120, album_id);
    put_u32(&mut mhit.raw, 0x1E0, artist_id);
}

fn playlist_id_by_name(root: &Record, name: &str) -> Option<u64> {
    let section = root
        .children
        .iter()
        .find(|section| section.is(MHSD) && section.mhsd_type() == Some(2))?;
    section
        .children
        .iter()
        .flat_map(|list| list.children.iter())
        .find(|playlist| {
            playlist.is(MHYP) && playlist.mhod_string(MHOD_TITLE).as_deref() == Some(name)
        })
        .and_then(|playlist| playlist.u64_at(0x1C))
}

fn append_playlist(root: &mut Record, section_type: u32, playlist: Record) -> Result<(), String> {
    let section = root
        .children
        .iter_mut()
        .find(|section| section.is(MHSD) && section.mhsd_type() == Some(section_type))
        .ok_or_else(|| {
            format!(
                "{} {section_type}",
                t(
                    "в базе нет секции плейлистов",
                    "the database has no playlist section"
                ),
            )
        })?;
    let list = section
        .children
        .iter_mut()
        .find(|child| child.is(MHLP))
        .ok_or_else(|| {
            format!(
                "{} {section_type} {}",
                t("в секции", "in section"),
                t("нет списка mhlp", "there is no mhlp list"),
            )
        })?;
    list.children.push(playlist);
    Ok(())
}

fn find_playlist_mut(
    root: &mut Record,
    section_type: u32,
    playlist_id: u64,
) -> Option<&mut Record> {
    root.children
        .iter_mut()
        .find(|section| section.is(MHSD) && section.mhsd_type() == Some(section_type))?
        .children
        .iter_mut()
        .find(|child| child.is(MHLP))?
        .children
        .iter_mut()
        .find(|playlist| playlist.is(MHYP) && playlist.u64_at(0x1C) == Some(playlist_id))
}

fn section_list_mut(root: &mut Record, section_type: u32) -> Option<&mut Record> {
    root.children
        .iter_mut()
        .find(|section| section.is(MHSD) && section.mhsd_type() == Some(section_type))?
        .children
        .first_mut()
}

/// Настройки вида плейлиста (MHOD типа 100, 624 байта) — как в libgpod/iTunes.
fn playlist_prefs_mhod() -> Record {
    let mut body = vec![0u8; 624];
    put_u32(&mut body, 16, 0x0001_0084);
    put_u32(&mut body, 20, 5);
    put_u32(&mut body, 24, 9);
    put_u32(&mut body, 28, 3);
    for (index, (field, width, flags)) in [
        (1u16, 0x12u16, 0u32),
        (2, 0xC8, 0),
        (13, 0x3C, 0),
        (4, 0x7D, 0),
        (3, 0x7D, 0),
        (8, 0x64, 0),
        (23, 0x64, 1),
        (20, 0x50, 1),
        (21, 0x7D, 1),
    ]
    .iter()
    .enumerate()
    {
        let offset = 32 + index * 16;
        if let Some(slot) = body.get_mut(offset..offset + 2) {
            slot.copy_from_slice(&field.to_le_bytes());
        }
        if let Some(slot) = body.get_mut(offset + 2..offset + 4) {
            slot.copy_from_slice(&width.to_le_bytes());
        }
        put_u32(&mut body, offset + 4, *flags);
    }
    let mut header = vec![0u8; 24];
    header[0..4].copy_from_slice(MHOD);
    put_u32(&mut header, 4, 24);
    put_u32(&mut header, 8, 24 + 624);
    put_u32(&mut header, 0x0C, 100);
    header.extend_from_slice(&body);
    Record {
        magic: *MHOD,
        header_len: 24,
        total_len: 24 + 624,
        raw: header,
        children: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn real_db() -> Option<Database> {
        let path = std::env::var("MT_ITUNESDB").ok()?;
        Some(Database::open(Path::new(&path)).expect("база разобрана"))
    }

    /// База без изменений должна собраться байт в байт.
    #[test]
    #[ignore]
    fn round_trip_is_byte_identical() {
        let Some(db) = real_db() else {
            eprintln!("MT_ITUNESDB не задан — тест пропущен");
            return;
        };
        let path = std::env::var("MT_ITUNESDB").unwrap();
        let original = std::fs::read(&path).unwrap();
        let written = write_database(&db).unwrap();
        assert_eq!(
            written.len(),
            original.len(),
            "длина пересобранной базы отличается"
        );
        if let Some(index) = written.iter().zip(&original).position(|(a, b)| a != b) {
            panic!(
                "первое расхождение по смещению {index:#x}: {:#04x} против {:#04x}",
                written[index], original[index]
            );
        }
    }

    #[test]
    #[ignore]
    fn adding_track_rebuilds_sort_indexes() {
        let Some(mut db) = real_db() else {
            eprintln!("MT_ITUNESDB не задан — тест пропущен");
            return;
        };
        let track = NewTrack {
            title: "Sort Index Test".into(),
            artist: "MusicTools".into(),
            album: "Tests".into(),
            duration_ms: 1000,
            file_size: 100,
            bitrate: 128_000,
            sample_rate: 48_000,
            ipod_path: ":iPod_Control:Music:F00:SORT.m4a".into(),
            ..Default::default()
        };
        add_track(&mut db, &track).expect("трек добавлен");
        let written = write_database(&db).expect("база собрана");
        let reparsed = Database::from_bytes(&written).expect("база перечитана");
        let mut checked = false;
        for section in reparsed
            .root
            .children
            .iter()
            .filter(|section| section.mhsd_type() == Some(2))
        {
            let Some(list) = section.children.first() else {
                continue;
            };
            for playlist in list
                .children
                .iter()
                .filter(|playlist| playlist.is(MHYP) && playlist.u8_at(0x14) == Some(1))
            {
                let members = playlist
                    .children
                    .iter()
                    .filter(|child| child.is(MHIP))
                    .count();
                let index = playlist
                    .children
                    .iter()
                    .find(|child| child.mhod_type() == Some(52))
                    .expect("MHOD 52");
                let body = index
                    .raw
                    .get(index.header_len as usize..)
                    .expect("тело MHOD 52");
                let count = u32::from_le_bytes(body[4..8].try_into().unwrap()) as usize;
                assert_eq!(
                    count, members,
                    "индекс покрывает всех членов главного плейлиста"
                );
                checked = true;
            }
        }
        assert!(checked, "найден главный плейлист");
    }

    /// Добавленный трек пишется в файл `MT_OUT_DB` для проверки через pygpod.
    #[test]
    #[ignore]
    fn adds_track_and_writes_database() {
        let Some(mut db) = real_db() else {
            eprintln!("MT_ITUNESDB не задан — тест пропущен");
            return;
        };
        let Some(out) = std::env::var("MT_OUT_DB").ok() else {
            eprintln!("MT_OUT_DB не задан — тест пропущен");
            return;
        };
        let track = NewTrack {
            title: "Тест MusicTools".to_string(),
            artist: "MusicTools".to_string(),
            album: "Проверка базы".to_string(),
            albumartist: "MusicTools".to_string(),
            genre: "Test".to_string(),
            year: 2026,
            track_number: 7,
            total_tracks: 12,
            duration_ms: 123_456,
            file_size: 1_234_567,
            bitrate: 256,
            sample_rate: 44100,
            ipod_path: ":iPod_Control:Music:F03:MTEST.m4a".to_string(),
            ..Default::default()
        };
        let dbid = add_track(&mut db, &track).expect("трек добавлен").dbid;
        assert!(db.tracks.iter().any(|t| t.dbid == dbid));
        let written = write_database(&db).expect("база собрана");
        std::fs::write(&out, &written).expect("база записана");

        let reparsed = Database::from_bytes(&written).expect("своя же база читается");
        assert!(reparsed.damage.is_empty(), "{:?}", reparsed.damage);
        let found = reparsed
            .tracks
            .iter()
            .find(|t| t.dbid == dbid)
            .expect("новый трек на месте");
        assert_eq!(found.title.as_deref(), Some("Тест MusicTools"));
        assert_eq!(found.duration_ms, 123_456);
        assert_eq!(found.file_size, 1_234_567);
        let master = reparsed.master_playlist().expect("главный плейлист");
        assert!(
            master.track_ids.contains(&found.track_id),
            "трек попал в главный плейлист"
        );
        println!(
            "добавлен dbid {dbid}, треков {} → {out}",
            reparsed.tracks.len()
        );
    }

    fn empty_record(magic: &[u8; 4], header_len: usize) -> Record {
        let mut raw = vec![0u8; header_len];
        raw[0..4].copy_from_slice(magic);
        put_u32(&mut raw, 4, header_len as u32);
        Record {
            magic: *magic,
            header_len: header_len as u32,
            total_len: header_len as u32,
            raw,
            children: Vec::new(),
        }
    }

    /// В пустой базе нет трека-шаблона — первый трек должен создаваться с нуля.
    #[test]
    fn adds_first_track_to_empty_database() {
        let mut mhbd = empty_record(MHBD, 0x68);
        put_u32(&mut mhbd.raw, 0x10, 0x19);
        put_u16(&mut mhbd.raw, 0x20, 2);

        let mut tracks_section = empty_record(MHSD, 0x60);
        put_u32(&mut tracks_section.raw, 0x0C, 1);
        tracks_section.children.push(empty_record(MHLT, 0x60));

        let mut playlist_section = empty_record(MHSD, 0x60);
        put_u32(&mut playlist_section.raw, 0x0C, 2);
        let mut mhlp = empty_record(MHLP, 0x60);
        let mut master = empty_record(MHYP, 0x184);
        master.raw[0x14] = 1;
        put_u32(&mut master.raw, 0x1C, 1);
        mhlp.children.push(master);
        playlist_section.children.push(mhlp);

        mhbd.children.push(tracks_section);
        mhbd.children.push(playlist_section);

        let mut db = Database {
            db_version: 0x19,
            platform: 2,
            tracks: Vec::new(),
            playlists: Vec::new(),
            damage: Vec::new(),
            root: mhbd,
            sort_dirty: false,
        };
        let track = NewTrack {
            title: "Первый трек".into(),
            artist: "MusicTools".into(),
            duration_ms: 2000,
            file_size: 2048,
            bitrate: 256_000,
            sample_rate: 44100,
            ipod_path: ":iPod_Control:Music:F00:FIRST.m4a".into(),
            ..Default::default()
        };
        let added = add_track(&mut db, &track).expect("трек добавлен в пустую базу");
        assert_eq!(added.track_id, 1);

        let written = write_database(&db).expect("база собрана");
        let reparsed = Database::from_bytes(&written).expect("база перечитана");
        assert!(reparsed.damage.is_empty(), "{:?}", reparsed.damage);
        assert_eq!(reparsed.tracks.len(), 1);
        assert_eq!(reparsed.tracks[0].title.as_deref(), Some("Первый трек"));
        assert!(
            reparsed
                .master_playlist()
                .expect("главный плейлист")
                .track_ids
                .contains(&added.track_id),
            "трек попал в главный плейлист"
        );
    }
}
