use std::cmp::Ordering;
use std::collections::HashMap;

use unicode_casefold::UnicodeCaseFold;
use unicode_normalization::UnicodeNormalization;

use super::db::{MHIP, MHIT, MHOD, MHOD_TITLE, MHSD, MHYP};

const SORT_TITLE: u32 = 3;
const SORT_ALBUM: u32 = 4;
const SORT_ARTIST: u32 = 5;
const SORT_GENRE: u32 = 7;
const SORT_COMPOSER: u32 = 18;
const SORT_ORDER: [u32; 5] = [
    SORT_TITLE,
    SORT_ARTIST,
    SORT_ALBUM,
    SORT_GENRE,
    SORT_COMPOSER,
];

const MHOD_SORT_ARTIST: u32 = 23;
const MHOD_SORT_TITLE: u32 = 27;
const MHOD_SORT_ALBUM: u32 = 28;
const MHOD_SORT_COMPOSER: u32 = 30;
const MHOD_LIBPLAYLISTINDEX: u32 = 52;
const MHOD_LIBPLAYLISTJUMPTABLE: u32 = 53;
const MHOD_HEADER_LEN: usize = 24;

#[derive(Clone, Debug, Default)]
struct SortEntry {
    title: String,
    artist: String,
    album: String,
    genre: String,
    composer: String,
    sort_title: String,
    sort_artist: String,
    sort_album: String,
    sort_composer: String,
    track_number: u32,
    cd_number: u32,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct CollateKey(Vec<(u32, u8)>, String);

type JumpEntry = (u16, u32, u32);
type SortIndex = (u32, Vec<usize>, Vec<JumpEntry>);

#[derive(Clone, Debug)]
struct Row {
    index: usize,
    keys: [CollateKey; 5],
    letters: [u16; 5],
    cd_number: u32,
    track_number: u32,
}

pub fn missing_indexes(root: &super::db::Record) -> bool {
    master_playlists(root).into_iter().any(|playlist| {
        let members = playlist
            .children
            .iter()
            .filter(|child| child.is(MHIP))
            .count();
        members > 0
            && !playlist
                .children
                .iter()
                .any(|child| child.is(MHOD) && child.mhod_type() == Some(MHOD_LIBPLAYLISTINDEX))
    })
}

pub fn rebuild(root: &mut super::db::Record) {
    let tracks = track_entries(root);
    for playlist in master_playlists_mut(root) {
        playlist.children.retain(|child| {
            !(child.is(MHOD)
                && matches!(
                    child.mhod_type(),
                    Some(MHOD_LIBPLAYLISTINDEX | MHOD_LIBPLAYLISTJUMPTABLE)
                ))
        });
        let entries: Vec<SortEntry> = playlist
            .children
            .iter()
            .filter(|child| child.is(MHIP))
            .filter_map(|child| child.u32_at(0x18))
            .map(|track_id| tracks.get(&track_id).cloned().unwrap_or_default())
            .collect();
        if entries.is_empty() {
            continue;
        }
        let insert_at = playlist
            .children
            .iter()
            .position(|child| child.is(MHIP))
            .unwrap_or(playlist.children.len());
        for (sort_type, positions, jumps) in build_indexes(&entries) {
            for (cursor, mhod) in (insert_at..).zip([
                raw_mhod(MHOD_LIBPLAYLISTINDEX, mhod52_body(sort_type, &positions)),
                raw_mhod(MHOD_LIBPLAYLISTJUMPTABLE, mhod53_body(sort_type, &jumps)),
            ]) {
                playlist.children.insert(cursor, mhod);
            }
        }
    }
}

fn master_playlists(root: &super::db::Record) -> Vec<&super::db::Record> {
    root.children
        .iter()
        .filter(|section| section.is(MHSD) && matches!(section.mhsd_type(), Some(2 | 3)))
        .flat_map(|section| section.children.first().into_iter())
        .flat_map(|list| list.children.iter())
        .filter(|playlist| playlist.is(MHYP) && playlist.u8_at(0x14) == Some(1))
        .collect()
}

fn master_playlists_mut(root: &mut super::db::Record) -> Vec<&mut super::db::Record> {
    root.children
        .iter_mut()
        .filter(|section| section.is(MHSD) && matches!(section.mhsd_type(), Some(2 | 3)))
        .flat_map(|section| section.children.first_mut().into_iter())
        .flat_map(|list| list.children.iter_mut())
        .filter(|playlist| playlist.is(MHYP) && playlist.u8_at(0x14) == Some(1))
        .collect()
}

fn track_entries(root: &super::db::Record) -> HashMap<u32, SortEntry> {
    let mut entries = HashMap::new();
    for section in root
        .children
        .iter()
        .filter(|section| section.is(MHSD) && section.mhsd_type() == Some(1))
    {
        for list in section
            .children
            .iter()
            .filter(|child| child.is(super::db::MHLT))
        {
            for track in list.children.iter().filter(|child| child.is(MHIT)) {
                let Some(track_id) = track.u32_at(0x10) else {
                    continue;
                };
                let string = |mhod_type| track.mhod_string(mhod_type).unwrap_or_default();
                entries.insert(
                    track_id,
                    SortEntry {
                        title: string(MHOD_TITLE),
                        artist: string(super::db::MHOD_ARTIST),
                        album: string(super::db::MHOD_ALBUM),
                        genre: string(super::db::MHOD_GENRE),
                        composer: string(super::db::MHOD_COMPOSER),
                        sort_title: string(MHOD_SORT_TITLE),
                        sort_artist: string(MHOD_SORT_ARTIST),
                        sort_album: string(MHOD_SORT_ALBUM),
                        sort_composer: string(MHOD_SORT_COMPOSER),
                        track_number: track.u32_at(0x2C).unwrap_or(0),
                        cd_number: track.u32_at(0x5C).unwrap_or(0),
                    },
                );
            }
        }
    }
    entries
}

fn build_indexes(entries: &[SortEntry]) -> Vec<SortIndex> {
    let rows: Vec<Row> = entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let fields = sort_fields(entry);
            let keys = std::array::from_fn(|index| collate_key(&fields[index]));
            let letters = std::array::from_fn(|index| jump_letter(&fields[index]));
            Row {
                index,
                keys,
                letters,
                cd_number: entry.cd_number,
                track_number: entry.track_number,
            }
        })
        .collect();
    let mut ordered: Vec<usize> = (0..rows.len()).rev().collect();
    let mut result = Vec::with_capacity(SORT_ORDER.len());
    for (sort_type, field) in SORT_ORDER.into_iter().zip([0usize, 1, 2, 3, 4]) {
        ordered.sort_by(|left, right| compare_rows(&rows[*left], &rows[*right], sort_type));
        let mut jumps: Vec<JumpEntry> = Vec::new();
        for (position, row_index) in ordered.iter().enumerate() {
            let letter = rows[*row_index].letters[field];
            if jumps.last().map(|jump| jump.0) == Some(letter) {
                jumps.last_mut().unwrap().2 += 1;
            } else {
                jumps.push((letter, position as u32, 1));
            }
        }
        result.push((
            sort_type,
            ordered.iter().map(|index| rows[*index].index).collect(),
            jumps,
        ));
    }
    result
}

fn sort_fields(entry: &SortEntry) -> [String; 5] {
    let artist = if !entry.sort_artist.is_empty() {
        entry.sort_artist.clone()
    } else if entry
        .artist
        .as_bytes()
        .get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"the "))
    {
        format!("{}, The{}", &entry.artist[4..], "\u{1}".repeat(5))
    } else {
        entry.artist.clone()
    };
    [
        if entry.sort_title.is_empty() {
            entry.title.clone()
        } else {
            entry.sort_title.clone()
        },
        artist,
        if entry.sort_album.is_empty() {
            entry.album.clone()
        } else {
            entry.sort_album.clone()
        },
        entry.genre.clone(),
        if entry.sort_composer.is_empty() {
            entry.composer.clone()
        } else {
            entry.sort_composer.clone()
        },
    ]
}

fn compare_rows(left: &Row, right: &Row, sort_type: u32) -> Ordering {
    let mut order = match sort_type {
        SORT_TITLE => left.keys[0].cmp(&right.keys[0]),
        SORT_ARTIST => left.keys[1]
            .cmp(&right.keys[1])
            .then_with(|| left.keys[2].cmp(&right.keys[2])),
        SORT_ALBUM => left.keys[2].cmp(&right.keys[2]),
        SORT_GENRE => left.keys[3]
            .cmp(&right.keys[3])
            .then_with(|| left.keys[1].cmp(&right.keys[1]))
            .then_with(|| left.keys[2].cmp(&right.keys[2])),
        SORT_COMPOSER => left.keys[4]
            .cmp(&right.keys[4])
            .then_with(|| left.keys[2].cmp(&right.keys[2])),
        _ => Ordering::Equal,
    };
    if matches!(
        sort_type,
        SORT_ARTIST | SORT_ALBUM | SORT_GENRE | SORT_COMPOSER
    ) {
        order = order
            .then_with(|| left.cd_number.cmp(&right.cd_number))
            .then_with(|| left.track_number.cmp(&right.track_number))
            .then_with(|| left.keys[0].cmp(&right.keys[0]));
    }
    order
}

fn collate_key(text: &str) -> CollateKey {
    let start = text
        .char_indices()
        .find(|(_, ch)| ch.is_alphanumeric())
        .map_or(text.len(), |(index, _)| index);
    let mut key = Vec::new();
    for ch in text[start..].case_fold() {
        let special = match ch {
            'ґ' => Some(('г', 1)),
            'ё' => Some(('е', 1)),
            'є' => Some(('е', 2)),
            'і' => Some(('и', 1)),
            'ї' => Some(('и', 2)),
            'ў' => Some(('у', 1)),
            _ => None,
        };
        if let Some((base, rank)) = special {
            key.push((base as u32, rank));
            continue;
        }
        let decomposed: String = ch.nfkd().collect();
        if decomposed.chars().count() > 1
            && let Some(first) = decomposed.chars().next().filter(|ch| ch.is_ascii())
        {
            key.push((first as u32, 1));
            continue;
        }
        key.push((ch as u32, 0));
    }
    CollateKey(key, text.to_string())
}

fn jump_letter(text: &str) -> u16 {
    if let Some(ch) = text.chars().find(|ch| ch.is_alphanumeric()) {
        if !ch.is_alphabetic() {
            return b'0' as u16;
        }
        let mut upper = ch.to_uppercase();
        let cp = match (upper.next(), upper.next()) {
            (Some(first), None) => first as u32,
            _ => ch as u32,
        };
        return if cp > 0xffff {
            (0xd800 + ((cp - 0x10000) >> 10)) as u16
        } else {
            cp as u16
        };
    }
    b'0' as u16
}

fn raw_mhod(mhod_type: u32, body: Vec<u8>) -> super::db::Record {
    let total_len = MHOD_HEADER_LEN + body.len();
    let mut raw = Vec::with_capacity(total_len);
    raw.extend_from_slice(MHOD);
    raw.extend_from_slice(&(MHOD_HEADER_LEN as u32).to_le_bytes());
    raw.extend_from_slice(&(total_len as u32).to_le_bytes());
    raw.extend_from_slice(&mhod_type.to_le_bytes());
    raw.resize(MHOD_HEADER_LEN, 0);
    raw.extend_from_slice(&body);
    super::db::Record {
        magic: *MHOD,
        header_len: MHOD_HEADER_LEN as u32,
        total_len: total_len as u32,
        raw,
        children: Vec::new(),
    }
}

fn mhod52_body(sort_type: u32, positions: &[usize]) -> Vec<u8> {
    let mut body = vec![0u8; 48 + 4 * positions.len()];
    body[0..4].copy_from_slice(&sort_type.to_le_bytes());
    body[4..8].copy_from_slice(&(positions.len() as u32).to_le_bytes());
    for (index, position) in positions.iter().enumerate() {
        let offset = 48 + 4 * index;
        body[offset..offset + 4].copy_from_slice(&(*position as u32).to_le_bytes());
    }
    body
}

fn mhod53_body(sort_type: u32, jumps: &[(u16, u32, u32)]) -> Vec<u8> {
    let mut body = vec![0u8; 16 + 12 * jumps.len()];
    body[0..4].copy_from_slice(&sort_type.to_le_bytes());
    body[4..8].copy_from_slice(&(jumps.len() as u32).to_le_bytes());
    for (index, (letter, start, count)) in jumps.iter().enumerate() {
        let offset = 16 + 12 * index;
        body[offset..offset + 2].copy_from_slice(&letter.to_le_bytes());
        body[offset + 4..offset + 8].copy_from_slice(&start.to_le_bytes());
        body[offset + 8..offset + 12].copy_from_slice(&count.to_le_bytes());
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collation_and_jump_letters_match_pygpod_rules() {
        assert!(collate_key("(Live) Song").0 < collate_key("Zebra").0);
        assert!(collate_key("eclair").0 < collate_key("Éclair").0);
        assert_eq!(jump_letter("(Live) Song"), b'L' as u16);
        assert_eq!(jump_letter("123 Song"), b'0' as u16);
        assert_eq!(jump_letter("😀 Song"), b'S' as u16);
    }

    #[test]
    fn cyrillic_artist_is_sorted_without_byte_slice_panics() {
        let entries = vec![
            SortEntry {
                title: "Песня".into(),
                artist: "Акира Ямаока".into(),
                ..Default::default()
            },
            SortEntry {
                title: "Song".into(),
                artist: "The Artist".into(),
                ..Default::default()
            },
        ];
        assert_eq!(build_indexes(&entries).len(), 5);
    }

    #[test]
    fn indexes_cover_all_members_and_jump_counts() {
        let entries = vec![
            SortEntry {
                title: "Zebra".into(),
                artist: "B".into(),
                ..Default::default()
            },
            SortEntry {
                title: "Alpha".into(),
                artist: "The A".into(),
                ..Default::default()
            },
            SortEntry {
                title: "123".into(),
                artist: "9".into(),
                ..Default::default()
            },
        ];
        let indexes = build_indexes(&entries);
        assert_eq!(indexes.len(), 5);
        for (_, positions, jumps) in indexes {
            assert_eq!(positions.len(), entries.len());
            assert_eq!(
                jumps.iter().map(|jump| jump.2).sum::<u32>(),
                entries.len() as u32
            );
        }
    }
}
