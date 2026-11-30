//! ArtworkDB и кадры `.ithmb` — порт `pygpod/db/artwork_parser.py`,
//! `db/artwork_writer.py`, `model/artwork_manager.py` (часть, нужная nano 2G).
//!
//! Устройство (эталон — `ArtworkDB` на 998 обложек):
//! `mhfd` (132) → `mhsd` (96) типов 1/2/3 → `mhli`/`mhla`/`mhlf`;
//! `mhli` содержит `mhii` (152), `mhii` — обёртки `mhod` типа 2 вокруг `mhni` (76);
//! `mhni` хранит формат, смещение и размер кадра в `F<формат>_1.ithmb` плюс `mhod` типа 3
//! с именем файла. nano 2G пишет форматы 1031 (42×42) и 1027 (100×100), RGB565 LE,
//! в порядке 1031 → 1027.
//!
//! Кадры в `.ithmb` лежат подряд фиксированными блоками (`ширина*высота*2`), поэтому новый
//! кадр дописывается в конец файла, а ArtworkDB получает его смещение.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use image::imageops::FilterType;
use image::{DynamicImage, GenericImageView};

use super::db::{Database, MHIT, MHSD, Record};
use crate::i18n::t;

pub const MHFD: &[u8; 4] = b"mhfd";
pub const MHLI: &[u8; 4] = b"mhli";
pub const MHLF: &[u8; 4] = b"mhlf";
pub const MHII: &[u8; 4] = b"mhii";
pub const MHNI: &[u8; 4] = b"mhni";
pub const MHIF: &[u8; 4] = b"mhif";
pub const MHLA_ART: &[u8; 4] = b"mhla";
const ARTWORK_MHOD: &[u8; 4] = b"mhod";

#[cfg(test)]
const MHFD_HEADER_LEN: usize = 132;
#[cfg(test)]
const MHSD_HEADER_LEN: usize = 96;
#[cfg(test)]
const LIST_HEADER_LEN: usize = 92;
const MHII_HEADER_LEN: usize = 152;
const MHNI_HEADER_LEN: usize = 76;
const MHOD_HEADER_LEN: usize = 24;
const MHIF_HEADER_LEN: usize = 124;

/// Один кадр обложки в `.ithmb`.
#[derive(Debug, Clone, PartialEq)]
pub struct Thumb {
    pub format_id: u32,
    pub offset: u32,
    pub size: u32,
    pub width: u16,
    pub height: u16,
    pub horizontal_padding: u16,
    pub vertical_padding: u16,
    /// Имя файла без ведущего двоеточия, например `F1027_1.ithmb`.
    pub file: String,
}

/// Обложка одного трека.
#[derive(Debug, Clone, PartialEq)]
pub struct Image {
    pub image_id: u32,
    pub song_id: u64,
    pub source_size: u32,
    pub thumbs: Vec<Thumb>,
}

/// Формат кадра: блок `width*height*2` байт RGB565 LE.
#[derive(Debug, Clone, Copy)]
pub struct ArtworkFormat {
    pub id: u32,
    pub width: u16,
    pub height: u16,
}

/// Форматы обложек nano 2G в том порядке, в котором их пишет iTunes.
pub const NANO_COVER_FORMATS: [ArtworkFormat; 2] = [
    ArtworkFormat {
        id: 1031,
        width: 42,
        height: 42,
    },
    ArtworkFormat {
        id: 1027,
        width: 100,
        height: 100,
    },
];

impl ArtworkFormat {
    pub fn slot_size(&self) -> u32 {
        self.width as u32 * self.height as u32 * 2
    }
}

/// Разобранный ArtworkDB вместе с содержимым `.ithmb`, которое нужно дописать.
pub struct ArtworkDb {
    pub root: Record,
    pub images: Vec<Image>,
    pub damage: Vec<String>,
    pub next_id: u32,
    /// Полное содержимое изменённых `.ithmb` (имя файла → байты).
    pub ithmb: BTreeMap<String, Vec<u8>>,
    dir: PathBuf,
}

impl ArtworkDb {
    pub fn open(artwork_dir: &Path) -> Result<ArtworkDb, String> {
        let path = artwork_dir.join("ArtworkDB");
        let data = std::fs::read(&path).map_err(|ex| format!("{}: {ex}", path.display()))?;
        let mut db = ArtworkDb::from_bytes(&data)?;
        db.dir = artwork_dir.to_path_buf();
        Ok(db)
    }

    pub fn from_bytes(data: &[u8]) -> Result<ArtworkDb, String> {
        if data.len() < 12 || &data[0..4] != MHFD {
            return Err(t(
                "не ArtworkDB: ожидался mhfd",
                "not an ArtworkDB: expected mhfd",
            )
            .to_string());
        }
        let header_len = u32_at(data, 4).ok_or(t("нет header_len", "no header_len"))? as usize;
        let total_len = u32_at(data, 8).ok_or(t("нет total_len", "no total_len"))? as usize;
        if header_len < 0x14 || total_len < header_len || total_len > data.len() {
            return Err(format!(
                "{}: header_len={header_len}, total_len={total_len}, {} {}",
                t("некорректный mhfd", "broken mhfd"),
                t("файл", "file"),
                data.len()
            ));
        }
        let mut parser = ArtworkParser {
            data,
            damage: Vec::new(),
        };
        let root = parser.record(0, total_len, MHFD).ok_or(t(
            "не разобран заголовок mhfd",
            "mhfd header was not parsed",
        ))?;
        let images = collect_images(&root);
        let next_id = root.u32_at(0x1C).unwrap_or(1).max(
            images
                .iter()
                .map(|image| image.image_id + 1)
                .max()
                .unwrap_or(1),
        );
        Ok(ArtworkDb {
            root,
            images,
            damage: parser.damage,
            next_id,
            ithmb: BTreeMap::new(),
            dir: PathBuf::new(),
        })
    }

    /// Пустая ArtworkDB с тремя секциями, как её создаёт iTunes.
    #[cfg(test)]
    pub fn create_empty() -> ArtworkDb {
        let mut header = vec![0u8; MHFD_HEADER_LEN];
        header[0..4].copy_from_slice(MHFD);
        put_u32(&mut header, 4, MHFD_HEADER_LEN as u32);
        put_u32(&mut header, 0x10, 2);
        put_u32(&mut header, 0x1C, 1);
        header[0x30] = 2;
        let mut root = record_from_header(MHFD, header);
        for (section_type, magic) in [(1u32, MHLI), (2, MHLA_ART), (3, MHLF)] {
            let mut section = new_header(MHSD, MHSD_HEADER_LEN);
            put_u32(&mut section.raw, 0x0C, section_type);
            section.children.push(list_record(magic));
            root.children.push(section);
        }
        ArtworkDb {
            root,
            images: Vec::new(),
            damage: Vec::new(),
            next_id: 1,
            ithmb: BTreeMap::new(),
            dir: PathBuf::new(),
        }
    }

    /// Добавляет обложку треку и возвращает `image_id`.
    pub fn add_image(&mut self, song_id: u64, art: &[u8]) -> Result<u32, String> {
        if !self.damage.is_empty() {
            return Err(format!(
                "{} {}",
                t(
                    "ArtworkDB повреждена, запись запрещена:",
                    "ArtworkDB is damaged, writing is refused:"
                ),
                self.damage.join("; ")
            ));
        }
        let source = image::load_from_memory(art).map_err(|ex| {
            format!(
                "{}: {ex}",
                t("обложка не читается", "cover art cannot be read")
            )
        })?;
        let image_id = self.next_id;
        let mut thumbs = Vec::new();
        let mut mhni_records = Vec::new();
        for format in NANO_COVER_FORMATS {
            let rendered = render_slot(&source, format.width as u32, format.height as u32);
            let file = format!("F{}_1.ithmb", format.id);
            let content = self
                .ithmb
                .entry(file.clone())
                .or_insert_with(|| std::fs::read(self.dir.join(&file)).unwrap_or_default());
            let offset = content.len() as u32;
            content.extend_from_slice(&rendered.data);
            thumbs.push(Thumb {
                format_id: format.id,
                offset,
                size: format.slot_size(),
                width: format.width,
                height: format.height,
                horizontal_padding: 0,
                vertical_padding: 0,
                file: file.clone(),
            });
            mhni_records.push(new_mhni(MhniSpec {
                format_id: format.id,
                offset,
                size: format.slot_size(),
                width: rendered.width + rendered.horizontal_padding,
                height: rendered.height + rendered.vertical_padding,
                horizontal_padding: rendered.horizontal_padding,
                vertical_padding: rendered.vertical_padding,
                file: file.clone(),
            }));
        }
        let mhii = new_mhii(image_id, song_id, art.len() as u32, mhni_records);
        let list = self.list_mut(1).ok_or(t(
            "в ArtworkDB нет списка изображений mhli",
            "ArtworkDB has no mhli image list",
        ))?;
        list.children.push(mhii);
        self.update_file_list();
        self.next_id += 1;
        put_u32(&mut self.root.raw, 0x1C, self.next_id);
        self.images.push(Image {
            image_id,
            song_id,
            source_size: art.len() as u32,
            thumbs,
        });
        Ok(image_id)
    }

    /// Удаляет обложку трека и перепаковывает используемые `.ithmb` без пустых кадров.
    pub fn remove_image(&mut self, song_id: u64) -> Result<bool, String> {
        if !self.damage.is_empty() {
            return Err(format!(
                "{} {}",
                t(
                    "ArtworkDB повреждена, запись запрещена:",
                    "ArtworkDB is damaged, writing is refused:"
                ),
                self.damage.join("; ")
            ));
        }
        let Some(removed) = self.images.iter().find(|image| image.song_id == song_id) else {
            return Ok(false);
        };
        let removed_id = removed.image_id;
        let files: std::collections::BTreeSet<String> = self
            .images
            .iter()
            .flat_map(|image| image.thumbs.iter().map(|thumb| thumb.file.clone()))
            .collect();
        for file in &files {
            if !self.ithmb.contains_key(file) {
                self.ithmb.insert(
                    file.clone(),
                    std::fs::read(self.dir.join(file)).unwrap_or_default(),
                );
            }
        }

        let mut rebuilt: BTreeMap<String, Vec<u8>> =
            files.into_iter().map(|file| (file, Vec::new())).collect();
        let mut remaining = Vec::with_capacity(self.images.len().saturating_sub(1));
        for image in &self.images {
            if image.image_id == removed_id {
                continue;
            }
            let mut thumbs = Vec::with_capacity(image.thumbs.len());
            for thumb in &image.thumbs {
                let data = self.read_thumb(thumb)?;
                let content = rebuilt.entry(thumb.file.clone()).or_default();
                let offset = content.len() as u32;
                content.extend_from_slice(&data);
                let mut updated = thumb.clone();
                updated.offset = offset;
                thumbs.push(updated);
            }
            remaining.push(Image {
                image_id: image.image_id,
                song_id: image.song_id,
                source_size: image.source_size,
                thumbs,
            });
        }

        let Some(list) = self.list_mut(1) else {
            return Err(t(
                "в ArtworkDB нет списка изображений mhli",
                "ArtworkDB has no mhli image list",
            )
            .to_string());
        };
        list.children
            .retain(|child| !(child.is(MHII) && child.u32_at(0x10) == Some(removed_id)));
        for mhii in list.children.iter_mut().filter(|child| child.is(MHII)) {
            let image_id = mhii.u32_at(0x10).unwrap_or(0);
            if let Some(image) = remaining.iter().find(|image| image.image_id == image_id) {
                for thumb in &image.thumbs {
                    update_mhni_offset(mhii, thumb);
                }
            }
        }
        self.images = remaining;
        self.ithmb = rebuilt;
        self.update_file_list();
        Ok(true)
    }

    /// Содержимое ArtworkDB.
    pub fn to_bytes(&self) -> Result<Vec<u8>, String> {
        if !self.damage.is_empty() {
            return Err(format!(
                "{} {}",
                t(
                    "ArtworkDB повреждена, запись запрещена:",
                    "ArtworkDB is damaged, writing is refused:"
                ),
                self.damage.join("; ")
            ));
        }
        Ok(write_record(&self.root))
    }

    /// Пишет ArtworkDB и изменённые `.ithmb` в папку `iPod_Control/Artwork`.
    #[cfg(test)]
    pub fn save(&self, artwork_dir: &Path) -> Result<(), String> {
        std::fs::create_dir_all(artwork_dir)
            .map_err(|ex| format!("{}: {ex}", artwork_dir.display()))?;
        std::fs::write(artwork_dir.join("ArtworkDB"), self.to_bytes()?)
            .map_err(|ex| format!("ArtworkDB: {ex}"))?;
        for (name, data) in &self.ithmb {
            std::fs::write(artwork_dir.join(name), data).map_err(|ex| format!("{name}: {ex}"))?;
        }
        Ok(())
    }

    /// Кадр обложки из `.ithmb`.
    pub fn read_thumb(&self, thumb: &Thumb) -> Result<Vec<u8>, String> {
        let data = match self.ithmb.get(&thumb.file) {
            Some(data) => data.clone(),
            None => std::fs::read(self.dir.join(&thumb.file))
                .map_err(|ex| format!("{}: {ex}", thumb.file))?,
        };
        let start = thumb.offset as usize;
        let end = start + thumb.size as usize;
        data.get(start..end)
            .map(|slice| slice.to_vec())
            .ok_or_else(|| {
                format!(
                    "{} {} {} {}",
                    t("кадр", "frame"),
                    thumb.offset,
                    t("выходит за файл", "is outside file"),
                    thumb.file,
                )
            })
    }

    fn list_mut(&mut self, section_type: u32) -> Option<&mut Record> {
        self.root
            .children
            .iter_mut()
            .find(|section| section.is(MHSD) && section.u32_at(0x0C) == Some(section_type))
            .and_then(|section| section.children.first_mut())
    }

    /// Пересобирает `mhlf`: по записи на каждый формат nano 2G.
    fn update_file_list(&mut self) {
        let Some(list) = self.list_mut(3) else {
            return;
        };
        list.children = NANO_COVER_FORMATS
            .iter()
            .map(|format| new_mhif(format.id, format.slot_size()))
            .collect();
    }
}

/// Прописывает в `mhit` ссылку на обложку (count/size/has_artwork/mhii_link).
pub fn set_track_artwork(
    db: &mut Database,
    dbid: u64,
    image_id: u32,
    artwork_size: u32,
) -> Result<(), String> {
    let mhlt = crate::ipod::writer::find_mhlt_mut(&mut db.root).ok_or(t(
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
    put_u16(&mut mhit.raw, 0x7C, 1);
    put_u32(&mut mhit.raw, 0x80, artwork_size);
    if mhit.raw.len() > 0xA4 {
        mhit.raw[0xA4] = 1;
    }
    put_u32(&mut mhit.raw, 0x160, image_id);
    if let Some(track) = db.tracks.iter_mut().find(|track| track.dbid == dbid) {
        track.artwork_count = 1;
        track.artwork_size = artwork_size;
        track.has_artwork = 1;
    }
    Ok(())
}

fn update_mhni_offset(record: &mut Record, thumb: &Thumb) {
    if record.is(MHNI) && record.u32_at(0x10) == Some(thumb.format_id) {
        put_u32(&mut record.raw, 0x14, thumb.offset);
    }
    for child in &mut record.children {
        update_mhni_offset(child, thumb);
    }
}

/// Кадр в слоте: картинка вписывается с сохранением пропорций и центрируется на чёрном.
struct Rendered {
    data: Vec<u8>,
    width: u16,
    height: u16,
    horizontal_padding: u16,
    vertical_padding: u16,
}

fn render_slot(source: &DynamicImage, slot_width: u32, slot_height: u32) -> Rendered {
    let (source_width, source_height) = source.dimensions();
    let scale =
        (slot_width as f32 / source_width as f32).min(slot_height as f32 / source_height as f32);
    let width = ((source_width as f32 * scale).round() as u32).clamp(1, slot_width);
    let height = ((source_height as f32 * scale).round() as u32).clamp(1, slot_height);
    let resized = source
        .resize_exact(width, height, FilterType::Lanczos3)
        .to_rgb8();
    let horizontal_padding = (slot_width - width) / 2;
    let vertical_padding = (slot_height - height) / 2;

    let mut data = vec![0u8; (slot_width * slot_height * 2) as usize];
    for (x, y, pixel) in resized.enumerate_pixels() {
        let slot_x = x + horizontal_padding;
        let slot_y = y + vertical_padding;
        let value =
            ((pixel[0] as u16 >> 3) << 11) | ((pixel[1] as u16 >> 2) << 5) | (pixel[2] as u16 >> 3);
        let offset = ((slot_y * slot_width + slot_x) * 2) as usize;
        data[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
    }
    Rendered {
        data,
        width: width as u16,
        height: height as u16,
        horizontal_padding: horizontal_padding as u16,
        vertical_padding: vertical_padding as u16,
    }
}

/// RGB565 LE → RGB888 (для проверок и показа обложек).
#[cfg(test)]
pub fn rgb565_to_rgb(data: &[u8], width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((width * height * 3) as usize);
    for chunk in data
        .as_chunks::<2>()
        .0
        .iter()
        .take((width * height) as usize)
    {
        let value = u16::from_le_bytes([chunk[0], chunk[1]]);
        let r = ((value >> 11) & 0x1F) as u8;
        let g = ((value >> 5) & 0x3F) as u8;
        let b = (value & 0x1F) as u8;
        out.push((r << 3) | (r >> 2));
        out.push((g << 2) | (g >> 4));
        out.push((b << 3) | (b >> 2));
    }
    out
}

struct ArtworkParser<'a> {
    data: &'a [u8],
    damage: Vec<String>,
}

impl ArtworkParser<'_> {
    fn damage(&mut self, what: &str, offset: usize) {
        self.damage.push(format!(
            "{what} {} {offset}: {}",
            t("по смещению", "at offset"),
            t("разобрано не всё", "not fully parsed"),
        ));
    }

    fn record(&mut self, offset: usize, parent_end: usize, magic: &[u8; 4]) -> Option<Record> {
        let header_len = u32_at(self.data, offset + 4)? as usize;
        let is_list = magic == MHLI || magic == MHLF || magic == MHLA_ART;
        let count = if is_list {
            u32_at(self.data, offset + 8)? as usize
        } else {
            0
        };
        let total_len = if is_list {
            0
        } else {
            u32_at(self.data, offset + 8)? as usize
        };
        if header_len < 12 || (!is_list && total_len < header_len) {
            self.damage(t("запись", "record"), offset);
            return None;
        }
        let limit = parent_end.min(self.data.len());
        if !is_list && offset + total_len > limit {
            self.damage(t("запись", "record"), offset);
            return None;
        }
        let mut record = Record {
            magic: *magic,
            header_len: header_len as u32,
            total_len: total_len as u32,
            raw: Vec::new(),
            children: Vec::new(),
        };
        if is_list {
            let end = offset + header_len;
            let mut pos = end;
            for index in 0..count {
                let child = match self.child_magic(pos) {
                    Some(child_magic) => self.record(pos, limit, &child_magic),
                    None => None,
                };
                let Some(child) = child else {
                    self.damage(
                        &format!(
                            "{} ({} {index} {} {count})",
                            t("список", "list"),
                            t("разобрано", "parsed"),
                            t("из", "of"),
                        ),
                        pos,
                    );
                    break;
                };
                pos += child.total_len as usize;
                record.children.push(child);
            }
            record.total_len = (header_len
                + record
                    .children
                    .iter()
                    .map(|c| c.total_len as usize)
                    .sum::<usize>()) as u32;
            record.raw =
                self.data[offset..(offset + record.total_len as usize).min(limit)].to_vec();
        } else {
            let end = offset + total_len;
            record.raw = self.data[offset..end].to_vec();
            let children = match &record.magic {
                m if m == MHFD || m == MHSD => self.children_of_section(offset, header_len, end),
                m if m == MHII => self.children_of(mhii_child_magic, offset, header_len, end),
                m if m == MHNI => {
                    self.children_of(|magic| magic == ARTWORK_MHOD, offset, header_len, end)
                }
                m if m == ARTWORK_MHOD => {
                    self.children_of(|magic| magic == MHNI, offset, header_len, end)
                }
                _ => Vec::new(),
            };
            record.children = children;
        }
        Some(record)
    }

    fn child_magic(&self, pos: usize) -> Option<[u8; 4]> {
        self.data.get(pos..pos + 4)?.try_into().ok()
    }

    fn children_of_section(&mut self, offset: usize, header_len: usize, end: usize) -> Vec<Record> {
        let mut out = Vec::new();
        let mut pos = offset + header_len;
        while pos + 12 <= end {
            let Some(magic) = self.child_magic(pos) else {
                break;
            };
            if magic != *MHSD && magic != *MHLI && magic != *MHLF && magic != *MHLA_ART {
                break;
            }
            let Some(child) = self.record(pos, end, &magic) else {
                break;
            };
            pos += child.total_len as usize;
            out.push(child);
        }
        out
    }

    fn children_of(
        &mut self,
        accept: fn(&[u8; 4]) -> bool,
        offset: usize,
        header_len: usize,
        end: usize,
    ) -> Vec<Record> {
        let mut out = Vec::new();
        let mut pos = offset + header_len;
        while pos + 12 <= end {
            let Some(magic) = self.child_magic(pos) else {
                break;
            };
            if !accept(&magic) {
                break;
            }
            let Some(child) = self.record(pos, end, &magic) else {
                break;
            };
            pos += child.total_len as usize;
            out.push(child);
        }
        out
    }
}

fn mhii_child_magic(magic: &[u8; 4]) -> bool {
    magic == MHNI || magic == ARTWORK_MHOD
}

fn collect_images(root: &Record) -> Vec<Image> {
    let mut images = Vec::new();
    for section in &root.children {
        if section.u32_at(0x0C) != Some(1) {
            continue;
        }
        for list in &section.children {
            for mhii in &list.children {
                if !mhii.is(MHII) {
                    continue;
                }
                let image_id = mhii.u32_at(0x10).unwrap_or(0);
                let song_id = mhii.u64_at(0x14).unwrap_or(0);
                let source_size = mhii.u32_at(0x30).unwrap_or(0);
                let mut thumbs = Vec::new();
                for child in &mhii.children {
                    let candidates: Vec<&Record> = if child.is(MHNI) {
                        vec![child]
                    } else {
                        child.children.iter().filter(|c| c.is(MHNI)).collect()
                    };
                    for mhni in candidates {
                        thumbs.push(Thumb {
                            format_id: mhni.u32_at(0x10).unwrap_or(0),
                            offset: mhni.u32_at(0x14).unwrap_or(0),
                            size: mhni.u32_at(0x18).unwrap_or(0),
                            width: mhni.u16_at(0x22).unwrap_or(0),
                            height: mhni.u16_at(0x20).unwrap_or(0),
                            horizontal_padding: mhni.u16_at(0x1E).unwrap_or(0),
                            vertical_padding: mhni.u16_at(0x1C).unwrap_or(0),
                            file: mhni
                                .children
                                .iter()
                                .filter(|child| child.is(ARTWORK_MHOD))
                                .find_map(mhod_string)
                                .map(|name| name.trim_start_matches(':').to_string())
                                .unwrap_or_else(|| {
                                    format!("F{}_1.ithmb", mhni.u32_at(0x10).unwrap_or(0))
                                }),
                        });
                    }
                }
                images.push(Image {
                    image_id,
                    song_id,
                    source_size,
                    thumbs,
                });
            }
        }
    }
    images
}

/// Строка из MHOD обложек: длина(4), кодировка(4), неизвестно(4), UTF-16LE/UTF-8.
fn mhod_string(record: &Record) -> Option<String> {
    let body = record.raw.get(record.header_len as usize..)?;
    if body.len() < 12 {
        return None;
    }
    let length = u32::from_le_bytes([body[0], body[1], body[2], body[3]]) as usize;
    let encoding = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
    let data = body.get(12..12 + length)?;
    Some(if encoding == 2 {
        let units: Vec<u16> = data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(data).to_string()
    })
}

fn write_record(record: &Record) -> Vec<u8> {
    let is_list = record.is(MHLI) || record.is(MHLF) || record.is(MHLA_ART);
    if record.children.is_empty() && !is_list {
        return record.raw.clone();
    }
    let mut header = record.header().to_vec();
    let mut body = Vec::new();
    for child in &record.children {
        body.extend_from_slice(&write_record(child));
    }
    match &record.magic {
        magic if magic == MHFD => {
            let total_len = (header.len() + body.len()) as u32;
            put_u32(&mut header, 8, total_len);
            put_u32(&mut header, 0x14, record.children.len() as u32);
        }
        magic if magic == MHLI || magic == MHLF || magic == MHLA_ART => {
            put_u32(&mut header, 8, record.children.len() as u32);
        }
        _ => {
            let total_len = (header.len() + body.len()) as u32;
            put_u32(&mut header, 8, total_len);
            // У mhod по 0x0C лежит тип, а не счётчик — его не трогаем.
            if record.is(MHII) || record.is(MHNI) {
                put_u32(&mut header, 0x0C, record.children.len() as u32);
            }
        }
    }
    header.extend_from_slice(&body);
    header
}

fn new_header(magic: &[u8; 4], header_len: usize) -> Record {
    let mut header = vec![0u8; header_len];
    header[0..4].copy_from_slice(magic);
    put_u32(&mut header, 4, header_len as u32);
    record_from_header(magic, header)
}

fn record_from_header(magic: &[u8; 4], header: Vec<u8>) -> Record {
    Record {
        magic: *magic,
        header_len: header.len() as u32,
        total_len: header.len() as u32,
        raw: header,
        children: Vec::new(),
    }
}

#[cfg(test)]
fn list_record(magic: &[u8; 4]) -> Record {
    new_header(magic, LIST_HEADER_LEN)
}

fn new_mhii(image_id: u32, song_id: u64, source_size: u32, mhni: Vec<Record>) -> Record {
    let mut record = new_header(MHII, MHII_HEADER_LEN);
    put_u32(&mut record.raw, 0x0C, mhni.len() as u32);
    put_u32(&mut record.raw, 0x10, image_id);
    put_u64(&mut record.raw, 0x14, song_id);
    put_u32(&mut record.raw, 0x30, source_size);
    for thumb in mhni {
        let mut wrapper = new_header(ARTWORK_MHOD, MHOD_HEADER_LEN);
        put_u16(&mut wrapper.raw, 0x0C, 2);
        wrapper.children.push(thumb);
        record.children.push(wrapper);
    }
    record
}

struct MhniSpec {
    format_id: u32,
    offset: u32,
    size: u32,
    width: u16,
    height: u16,
    horizontal_padding: u16,
    vertical_padding: u16,
    file: String,
}

fn new_mhni(spec: MhniSpec) -> Record {
    let mut record = new_header(MHNI, MHNI_HEADER_LEN);
    put_u32(&mut record.raw, 0x0C, 1);
    put_u32(&mut record.raw, 0x10, spec.format_id);
    put_u32(&mut record.raw, 0x14, spec.offset);
    put_u32(&mut record.raw, 0x18, spec.size);
    put_u16(&mut record.raw, 0x1C, spec.vertical_padding);
    put_u16(&mut record.raw, 0x1E, spec.horizontal_padding);
    put_u16(&mut record.raw, 0x20, spec.height);
    put_u16(&mut record.raw, 0x22, spec.width);
    record
        .children
        .push(filename_mhod(&format!(":{}", spec.file)));
    record
}

fn filename_mhod(name: &str) -> Record {
    let units: Vec<u16> = name.encode_utf16().collect();
    let name_len = units.len() * 2;
    let pad = (4 - (MHOD_HEADER_LEN + 12 + name_len) % 4) % 4;
    let mut body = vec![0u8; 12 + name_len + pad];
    put_u32(&mut body, 0, name_len as u32);
    put_u32(&mut body, 4, 2);
    for (index, unit) in units.iter().enumerate() {
        body[12 + index * 2..14 + index * 2].copy_from_slice(&unit.to_le_bytes());
    }
    let mut header = vec![0u8; MHOD_HEADER_LEN];
    header[0..4].copy_from_slice(ARTWORK_MHOD);
    put_u32(&mut header, 4, MHOD_HEADER_LEN as u32);
    put_u32(&mut header, 8, (MHOD_HEADER_LEN + body.len()) as u32);
    put_u16(&mut header, 0x0C, 3);
    header[0x0F] = pad as u8;
    header.extend_from_slice(&body);
    record_from_header(ARTWORK_MHOD, header)
}

fn new_mhif(format_id: u32, size: u32) -> Record {
    let mut record = new_header(MHIF, MHIF_HEADER_LEN);
    put_u32(&mut record.raw, 8, MHIF_HEADER_LEN as u32);
    put_u32(&mut record.raw, 0x10, format_id);
    put_u32(&mut record.raw, 0x14, size);
    record
}

fn u32_at(data: &[u8], offset: usize) -> Option<u32> {
    let bytes = data.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn artwork_dir() -> Option<PathBuf> {
        std::env::var_os("MT_ARTWORK_DIR").map(PathBuf::from)
    }

    /// JPEG с горизонтальным градиентом красного.
    fn gradient_jpeg(width: u32, height: u32) -> Vec<u8> {
        let mut source = image::RgbImage::new(width, height);
        for (x, _y, pixel) in source.enumerate_pixels_mut() {
            *pixel = image::Rgb([(x * 255 / (width - 1)) as u8, 40, 200]);
        }
        let mut jpeg = Vec::new();
        image::DynamicImage::ImageRgb8(source)
            .write_to(
                &mut std::io::Cursor::new(&mut jpeg),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        jpeg
    }

    #[test]
    fn removing_image_repacks_thumbnails() {
        let mut db = ArtworkDb::create_empty();
        let first = gradient_jpeg(300, 300);
        let second = gradient_jpeg(200, 200);
        db.add_image(1, &first).unwrap();
        db.add_image(2, &second).unwrap();
        assert!(db.remove_image(1).unwrap());
        assert_eq!(db.images.len(), 1);
        assert_eq!(db.images[0].song_id, 2);
        for format in NANO_COVER_FORMATS {
            let file = format!("F{}_1.ithmb", format.id);
            assert_eq!(db.ithmb[&file].len(), format.slot_size() as usize);
        }
        assert!(db.images[0].thumbs.iter().all(|thumb| thumb.offset == 0));
        let bytes = db.to_bytes().unwrap();
        assert!(ArtworkDb::from_bytes(&bytes).unwrap().damage.is_empty());
    }

    /// Дописывание кадра в настоящий `F1027_1.ithmb` и рост ArtworkDB.
    #[test]
    #[ignore]
    fn appends_image_to_real_artworkdb() {
        let (Some(source), Some(out)) = (
            std::env::var_os("MT_ARTWORK_DIR").map(PathBuf::from),
            std::env::var_os("MT_OUT_DIR").map(PathBuf::from),
        ) else {
            eprintln!("MT_ARTWORK_DIR/MT_OUT_DIR не заданы — тест пропущен");
            return;
        };
        let out = out.join("append");
        std::fs::create_dir_all(&out).unwrap();
        let database = if source.join("ArtworkDB").is_file() {
            source.join("ArtworkDB")
        } else {
            source.parent().unwrap().join("ArtworkDB")
        };
        std::fs::copy(&database, out.join("ArtworkDB")).unwrap();
        for entry in std::fs::read_dir(&source).unwrap() {
            let entry = entry.unwrap();
            if entry.path().extension().is_some_and(|ext| ext == "ithmb") {
                std::fs::copy(entry.path(), out.join(entry.file_name())).unwrap();
            }
        }

        let mut db = ArtworkDb::open(&out).expect("ArtworkDB разобрана");
        let before = db.images.len();
        let image_id = db.add_image(777, &gradient_jpeg(300, 300)).unwrap();
        assert_eq!(db.images.len(), before + 1);
        assert_eq!(image_id, before as u32 + 1);
        let last = db.images.last().unwrap();
        for thumb in &last.thumbs {
            assert_eq!(
                thumb.offset,
                before as u32 * thumb.size,
                "кадр формата {} должен лечь в конец файла",
                thumb.format_id
            );
        }
        db.save(&out).expect("ArtworkDB записана");
        println!(
            "обложек было {before}, стало {} → {}",
            db.images.len(),
            out.display()
        );
    }

    #[test]
    fn rejects_foreign_file() {
        assert!(ArtworkDb::from_bytes(b"nope").is_err());
    }

    #[test]
    fn empty_database_has_three_sections() {
        let db = ArtworkDb::create_empty();
        assert_eq!(db.root.children.len(), 3);
        let bytes = db.to_bytes().unwrap();
        let reparsed = ArtworkDb::from_bytes(&bytes).unwrap();
        assert!(reparsed.damage.is_empty());
        assert_eq!(reparsed.images.len(), 0);
    }

    #[test]
    fn rgb565_roundtrip_pixel() {
        let value: u16 = (31 << 11) | (63 << 5) | 31;
        let rgb = rgb565_to_rgb(&value.to_le_bytes(), 1, 1);
        assert_eq!(rgb, vec![255, 255, 255]);
    }

    /// Реальный ArtworkDB с iPod: разбор и побайтовая пересборка.
    #[test]
    #[ignore]
    fn real_artworkdb_round_trip() {
        let Some(dir) = artwork_dir() else {
            eprintln!("MT_ARTWORK_DIR не задан — тест пропущен");
            return;
        };
        // В резервной копии ArtworkDB лежит рядом с папкой Artwork, а на iPod — внутри.
        let database_path = if dir.join("ArtworkDB").is_file() {
            dir.join("ArtworkDB")
        } else {
            dir.parent().unwrap().join("ArtworkDB")
        };
        let original = std::fs::read(&database_path).unwrap();
        let mut db = ArtworkDb::from_bytes(&original).expect("ArtworkDB разобрана");
        db.dir = dir.clone();
        assert!(db.damage.is_empty(), "{:?}", db.damage);
        assert!(db.images.len() > 900, "изображений {}", db.images.len());
        let first = &db.images[0];
        assert_eq!(first.thumbs.len(), 2);
        assert_eq!(first.thumbs[0].format_id, 1031);
        assert_eq!(first.thumbs[1].format_id, 1027);
        assert_eq!(first.thumbs[0].file, "F1031_1.ithmb");
        let thumb = db.read_thumb(&first.thumbs[0]).expect("кадр прочитан");
        assert_eq!(thumb.len(), 42 * 42 * 2);
        let rgb = rgb565_to_rgb(&thumb, 42, 42);
        assert!(rgb.iter().any(|value| *value != 0), "кадр не пустой");

        let written = db.to_bytes().expect("ArtworkDB собрана");
        assert_eq!(written.len(), original.len(), "длина отличается");
        if let Some(index) = written.iter().zip(&original).position(|(a, b)| a != b) {
            panic!(
                "первое расхождение по смещению {index:#x}: {:#04x} против {:#04x}",
                written[index], original[index]
            );
        }
    }

    /// Новая обложка пишется в `MT_OUT_DIR` для проверки через pygpod.
    #[test]
    #[ignore]
    fn adds_image_and_writes_artworkdb() {
        let Some(out) = std::env::var_os("MT_OUT_DIR").map(PathBuf::from) else {
            eprintln!("MT_OUT_DIR не задан — тест пропущен");
            return;
        };
        std::fs::create_dir_all(&out).unwrap();
        let mut db = ArtworkDb::create_empty();
        let image_id = db
            .add_image(42, &gradient_jpeg(640, 480))
            .expect("обложка добавлена");
        assert_eq!(image_id, 1);
        assert_eq!(db.images.len(), 1);
        db.save(&out).expect("ArtworkDB записана");
        println!("обложка id={image_id} → {}", out.display());
    }

    /// Трек с обложкой целиком: iTunesDB + ArtworkDB в `MT_OUT_DIR`.
    #[test]
    #[ignore]
    fn adds_track_with_artwork() {
        let (Ok(db_path), Some(out)) = (
            std::env::var("MT_ITUNESDB"),
            std::env::var_os("MT_OUT_DIR").map(PathBuf::from),
        ) else {
            eprintln!("MT_ITUNESDB/MT_OUT_DIR не заданы — тест пропущен");
            return;
        };
        std::fs::create_dir_all(&out).unwrap();
        let mut db = Database::open(Path::new(&db_path)).expect("iTunesDB разобрана");
        let track = crate::ipod::writer::NewTrack {
            title: "Обложка MusicTools".to_string(),
            artist: "MusicTools".to_string(),
            album: "Проверка обложек".to_string(),
            genre: "Test".to_string(),
            year: 2026,
            track_number: 1,
            total_tracks: 1,
            duration_ms: 100_000,
            file_size: 2_000_000,
            bitrate: 256,
            sample_rate: 44100,
            ipod_path: ":iPod_Control:Music:F05:MCOVER.m4a".to_string(),
            ..Default::default()
        };
        let dbid = crate::ipod::writer::add_track(&mut db, &track)
            .expect("трек добавлен")
            .dbid;

        let jpeg = gradient_jpeg(300, 300);

        let mut art = ArtworkDb::create_empty();
        let image_id = art.add_image(dbid, &jpeg).expect("обложка добавлена");
        set_track_artwork(&mut db, dbid, image_id, jpeg.len() as u32).expect("ссылка прописана");

        std::fs::write(
            out.join("iTunesDB"),
            crate::ipod::writer::write_database(&db).unwrap(),
        )
        .unwrap();
        art.save(&out).expect("ArtworkDB записана");
        println!("dbid={dbid} image_id={image_id} → {}", out.display());
    }
}
