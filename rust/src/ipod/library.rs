use std::path::Path;

use super::artwork::ArtworkDb;
use super::db::Database;
use super::transfer::{self, Options};
use super::txn;
use super::writer::{self, TrackEdits};
use crate::i18n::t;

#[derive(Debug, Clone, Default)]
pub struct TrackInfo {
    pub dbid: u64,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub albumartist: String,
    pub genre: String,
    pub year: u32,
    pub track_number: u32,
    pub duration_secs: u64,
    pub size: u32,
    pub path: String,
}

pub fn list_tracks(root: &Path) -> Result<Vec<TrackInfo>, String> {
    let db = open_database(root)?;
    Ok(db.tracks.iter().map(TrackInfo::from_track).collect())
}

pub fn edit_tracks(
    root: &Path,
    dbids: &[u64],
    edits: &TrackEdits,
    options: &Options,
    log: &mut dyn FnMut(&str),
) -> Result<usize, String> {
    if dbids.is_empty() || edits == &TrackEdits::default() {
        return Ok(0);
    }
    ensure_root(root)?;
    transfer::prepare_device(root, options, log)?;
    let mut db = open_database(root)?;
    for dbid in dbids {
        if !db.tracks.iter().any(|track| track.dbid == *dbid) {
            return Err(t(
                "Часть треков уже нет в базе — обновите список",
                "Some tracks are no longer in the database — refresh the list",
            )
            .to_string());
        }
    }
    let backup = txn::backup_databases(root)?;
    log(&format!(
        "{}: {}",
        t("Резервная копия базы", "Database backup"),
        backup.display()
    ));
    let result = (|| -> Result<usize, String> {
        for dbid in dbids {
            writer::edit_track(&mut db, *dbid, edits)?;
        }
        let bytes = writer::write_database(&db)?;
        txn::save_databases(root, &bytes, None)?;
        let verified = open_database(root)?;
        for dbid in dbids {
            let track = verified
                .tracks
                .iter()
                .find(|track| track.dbid == *dbid)
                .ok_or_else(|| {
                    format!(
                        "{} dbid={dbid}",
                        t("трек исчез после записи", "track disappeared after writing")
                    )
                })?;
            verify_edits(track, edits)?;
        }
        Ok(dbids.len())
    })();
    match result {
        Ok(count) => Ok(count),
        Err(error) => {
            txn::restore_backup(&backup, root).map_err(|restore| {
                format!(
                    "{error}; {}: {restore}",
                    t(
                        "восстановление из копии тоже не удалось",
                        "restoring from the backup also failed"
                    )
                )
            })?;
            Err(error)
        }
    }
}

pub fn delete_tracks(
    root: &Path,
    dbids: &[u64],
    options: &Options,
    log: &mut dyn FnMut(&str),
) -> Result<usize, String> {
    if dbids.is_empty() {
        return Ok(0);
    }
    ensure_root(root)?;
    transfer::prepare_device(root, options, log)?;
    let mut db = open_database(root)?;
    let backup = txn::backup_databases(root)?;
    log(&format!(
        "{}: {}",
        t("Резервная копия базы", "Database backup"),
        backup.display()
    ));
    let mut artwork = ArtworkDb::open(&root.join(txn::ARTWORK_DIR)).ok();
    let result = (|| -> Result<Vec<super::db::Track>, String> {
        let removed = writer::remove_tracks(&mut db, dbids)?;
        if let Some(artwork) = artwork.as_mut() {
            for track in &removed {
                artwork.remove_image(track.dbid)?;
            }
        }
        let bytes = writer::write_database(&db)?;
        txn::save_databases(root, &bytes, artwork.as_ref())?;
        let verified = open_database(root)?;
        if dbids
            .iter()
            .any(|dbid| verified.tracks.iter().any(|track| track.dbid == *dbid))
        {
            return Err(t(
                "Не удалось удалить выбранные треки из базы",
                "Could not delete the selected tracks from the database",
            )
            .to_string());
        }
        Ok(removed)
    })();
    let removed = match result {
        Ok(removed) => removed,
        Err(error) => {
            txn::restore_backup(&backup, root).map_err(|restore| {
                format!(
                    "{error}; {}: {restore}",
                    t(
                        "восстановление из копии тоже не удалось",
                        "restoring from the backup also failed"
                    )
                )
            })?;
            return Err(error);
        }
    };

    let mut failures = Vec::new();
    for track in &removed {
        let Some(ipod_path) = &track.ipod_path else {
            continue;
        };
        let path = transfer::ipod_path_to_os(root, ipod_path);
        if !path.starts_with(root) {
            failures.push(format!(
                "{}: {}",
                path.display(),
                t("путь вне устройства", "path is outside the device")
            ));
            continue;
        }
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => failures.push(format!("{}: {error}", path.display())),
        }
    }
    if failures.is_empty() {
        Ok(removed.len())
    } else {
        Err(format!(
            "{}: {}",
            t(
                "База обновлена, но часть файлов не удалена",
                "Database updated, but some files were not deleted"
            ),
            failures.join("; ")
        ))
    }
}

fn ensure_root(root: &Path) -> Result<(), String> {
    if transfer::is_ipod_root(root) {
        Ok(())
    } else {
        Err(format!(
            "{}: {}",
            root.display(),
            t("iPod не найден", "iPod not found")
        ))
    }
}

fn open_database(root: &Path) -> Result<Database, String> {
    let db = Database::open(&root.join("iPod_Control/iTunes/iTunesDB"))?;
    if !db.damage.is_empty() {
        return Err(format!(
            "{}: {}",
            t("iTunesDB повреждена", "iTunesDB is damaged"),
            db.damage.join("; ")
        ));
    }
    Ok(db)
}

fn verify_edits(track: &super::db::Track, edits: &TrackEdits) -> Result<(), String> {
    if let Some(value) = &edits.title
        && track.title.as_deref().unwrap_or_default() != value
    {
        return Err(t("название не записалось", "title was not written").into());
    }
    if let Some(value) = &edits.artist
        && track.artist.as_deref().unwrap_or_default() != value
    {
        return Err(t("исполнитель не записался", "artist was not written").into());
    }
    if let Some(value) = &edits.album
        && track.album.as_deref().unwrap_or_default() != value
    {
        return Err(t("альбом не записался", "album was not written").into());
    }
    if let Some(value) = &edits.albumartist
        && track.albumartist.as_deref().unwrap_or_default() != value
    {
        return Err(t(
            "исполнитель альбома не записался",
            "album artist was not written",
        )
        .into());
    }
    if let Some(value) = &edits.genre
        && track.genre.as_deref().unwrap_or_default() != value
    {
        return Err(t("жанр не записался", "genre was not written").into());
    }
    if let Some(value) = edits.year
        && track.year != value
    {
        return Err(t("год не записался", "year was not written").into());
    }
    if let Some(value) = edits.track_number
        && track.track_number != value
    {
        return Err(t("номер трека не записался", "track number was not written").into());
    }
    Ok(())
}

impl TrackInfo {
    fn from_track(track: &super::db::Track) -> Self {
        Self {
            dbid: track.dbid,
            title: track.title.clone().unwrap_or_default(),
            artist: track.artist.clone().unwrap_or_default(),
            album: track.album.clone().unwrap_or_default(),
            albumartist: track.albumartist.clone().unwrap_or_default(),
            genre: track.genre.clone().unwrap_or_default(),
            year: track.year,
            track_number: track.track_number,
            duration_secs: u64::from(track.duration_ms) / 1000,
            size: track.file_size,
            path: track.ipod_path.clone().unwrap_or_default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn track_info_formats_duration() {
        let track = super::super::db::Track {
            duration_ms: 123_456,
            ..Default::default()
        };
        assert_eq!(TrackInfo::from_track(&track).duration_secs, 123);
    }

    #[test]
    #[ignore]
    fn edits_and_deletes_on_real_database_copy() {
        let Some(source) = std::env::var_os("MT_ITUNESDB") else {
            return;
        };
        let root = std::env::temp_dir().join(format!("mt_library_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("iPod_Control/iTunes")).unwrap();
        std::fs::create_dir_all(root.join("iPod_Control/Music/F00")).unwrap();
        std::fs::create_dir_all(root.join("iPod_Control/Device")).unwrap();
        std::fs::write(
            root.join("iPod_Control/Device/SysInfo"),
            "Model: iPod nano\nModelNumStr: xA477\n",
        )
        .unwrap();
        std::fs::copy(
            std::path::PathBuf::from(source),
            root.join("iPod_Control/iTunes/iTunesDB"),
        )
        .unwrap();
        let dbid = list_tracks(&root).unwrap()[0].dbid;
        let edits = TrackEdits {
            title: Some("Edited by Rust".into()),
            ..Default::default()
        };
        edit_tracks(&root, &[dbid], &edits, &Options::default(), &mut |_| {}).unwrap();
        let edited = list_tracks(&root)
            .unwrap()
            .into_iter()
            .find(|track| track.dbid == dbid)
            .unwrap();
        assert_eq!(edited.title, "Edited by Rust");
        delete_tracks(&root, &[dbid], &Options::default(), &mut |_| {}).unwrap();
        assert!(
            list_tracks(&root)
                .unwrap()
                .iter()
                .all(|track| track.dbid != dbid)
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn empty_edit_is_noop() {
        let root = Path::new("not-an-ipod");
        assert_eq!(
            edit_tracks(
                root,
                &[],
                &TrackEdits::default(),
                &Options::default(),
                &mut |_| {}
            )
            .unwrap(),
            0
        );
    }
}
