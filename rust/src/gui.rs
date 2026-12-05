mod download_screen;
mod ipod_screen;
mod library_screen;
mod overview_screen;
mod settings_screen;
mod widgets;

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke};

use crate::covers;
use crate::download as downloader;
use crate::env;
use crate::i18n::{Labels, Lang, labels};
use crate::ipod;
use crate::job::{Event, Job};
use crate::meta;
use crate::rename;
use crate::retag;
use crate::settings::Config;
use crate::tags;

use widgets::{ACCENT, ACCENT_SOFT, BG, BORDER, CARD, Icon, MUTED, SIDEBAR, TEXT};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Overview,
    Download,
    Library,
    Ipod,
    IpodLibrary,
    Settings,
}

pub struct App {
    app_dir: PathBuf,
    cfg: Config,
    lang: Lang,
    labels: Labels,
    tab: Tab,
    log: String,
    job: Option<Job>,
    status: String,
    links: String,
    download_started: Option<SystemTime>,
    download_total: usize,
    download_done: usize,
    download_skipped: usize,
    download_errors: usize,
    files: Vec<PathBuf>,
    files_loaded: bool,
    file_selected: Option<usize>,
    /// Файлы локальной библиотеки, отмеченные для передачи на iPod.
    file_marked: Vec<PathBuf>,
    local_title: String,
    local_artist: String,
    local_album: String,
    local_genre: String,
    local_year: String,
    logo: Option<egui::TextureHandle>,
    cover_texture: Option<egui::TextureHandle>,
    cover_texture_path: Option<PathBuf>,
    rename_plan: Option<rename::RenamePlan>,
    candidates: Vec<meta::Candidate>,
    candidate_selected: Option<usize>,
    candidates_rx: Option<std::sync::mpsc::Receiver<(Vec<meta::Candidate>, Vec<String>)>>,
    candidates_busy: bool,
    ipod_devices: Vec<ipod::transfer::Device>,
    ipod_selected: usize,
    ipod_playlist: String,
    ipod_artwork: bool,
    ipod_assume: bool,
    ipod_allow_other: bool,
    ipod_textures: std::collections::HashMap<&'static str, egui::TextureHandle>,
    library_tracks: Vec<ipod::library::TrackInfo>,
    library_rx: Option<std::sync::mpsc::Receiver<Result<Vec<ipod::library::TrackInfo>, String>>>,
    library_loading: bool,
    library_selected: Option<u64>,
    library_marked: Vec<u64>,
    library_filter: String,
    library_title: String,
    library_artist: String,
    library_album: String,
    library_albumartist: String,
    library_genre: String,
    library_year: String,
    library_track: String,
    library_delete_confirm: bool,
}

fn texture_from_bytes(
    ctx: &egui::Context,
    name: &str,
    bytes: &[u8],
) -> Option<egui::TextureHandle> {
    let image = image::load_from_memory(bytes).ok()?;
    let rgba = image.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    let pixels = rgba.into_raw();
    Some(ctx.load_texture(
        name.to_string(),
        egui::ColorImage::from_rgba_unmultiplied(size, &pixels),
        egui::TextureOptions::LINEAR,
    ))
}

/// Встроенный nano 2G плюс картинки из `assets` (рядом с программой, в `rust/assets`
/// или в соседнем каталоге) — их можно добавить, не пересобирая код.
fn load_ipod_textures(
    ctx: &egui::Context,
    app_dir: &std::path::Path,
) -> std::collections::HashMap<&'static str, egui::TextureHandle> {
    let mut textures = std::collections::HashMap::new();
    if let Some(texture) = texture_from_bytes(
        ctx,
        "ipod_nano2g",
        include_bytes!("../assets/ipod_nano2g.png"),
    ) {
        textures.insert("ipod_nano2g.png", texture);
    }
    let optional = [
        "ipod_classic.png",
        "ipod_mini.png",
        "ipod_nano1.png",
        "ipod_nano3.png",
        "ipod_nano4.png",
        "ipod_nano5.png",
        "ipod_nano6.png",
        "ipod_shuffle.png",
        "ipod_unknown.png",
    ];
    let dirs = [
        app_dir.join("assets"),
        app_dir.join("rust").join("assets"),
        app_dir.join("..").join("rust").join("assets"),
    ];
    for name in optional {
        for dir in &dirs {
            let path = dir.join(name);
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            if let Some(texture) = texture_from_bytes(ctx, name, &bytes) {
                textures.insert(name, texture);
                break;
            }
        }
    }
    textures
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = BG;
        visuals.window_fill = CARD;
        visuals.extreme_bg_color = SIDEBAR;
        visuals.faint_bg_color = CARD;
        visuals.widgets.noninteractive.bg_fill = CARD;
        visuals.widgets.inactive.bg_fill = Color32::from_rgb(31, 35, 44);
        visuals.widgets.hovered.bg_fill = Color32::from_rgb(42, 48, 60);
        visuals.widgets.active.bg_fill = ACCENT;
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT);
        visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
        visuals.selection.bg_fill = ACCENT_SOFT;
        visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT);
        visuals.window_corner_radius = CornerRadius::same(10);
        visuals.widgets.noninteractive.corner_radius = CornerRadius::same(7);
        cc.egui_ctx.set_visuals(visuals);
        let mut fonts = egui::FontDefinitions::default();
        egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
        cc.egui_ctx.set_fonts(fonts);
        cc.egui_ctx.style_mut(|style| {
            style.spacing.item_spacing = egui::vec2(8.0, 7.0);
            style.spacing.window_margin = Margin::same(16);
        });

        let app_dir = env::setup();
        let cfg = Config::load(&app_dir);
        let lang = Lang::from_setting(&cfg.language);
        crate::i18n::set_current(lang);
        let ipod_textures = load_ipod_textures(&cc.egui_ctx, &app_dir);
        Self {
            app_dir,
            cfg,
            lang,
            labels: labels(lang),
            tab: Tab::Overview,
            log: String::new(),
            job: None,
            status: String::new(),
            links: String::new(),
            download_started: None,
            download_total: 0,
            download_done: 0,
            download_skipped: 0,
            download_errors: 0,
            files: Vec::new(),
            files_loaded: false,
            file_selected: None,
            file_marked: Vec::new(),
            local_title: String::new(),
            local_artist: String::new(),
            local_album: String::new(),
            local_genre: String::new(),
            local_year: String::new(),
            logo: texture_from_bytes(&cc.egui_ctx, "logo", include_bytes!("../../icon.ico")),
            cover_texture: None,
            cover_texture_path: None,
            rename_plan: None,
            candidates: Vec::new(),
            candidate_selected: None,
            candidates_rx: None,
            candidates_busy: false,
            ipod_devices: Vec::new(),
            ipod_selected: 0,
            ipod_playlist: String::new(),
            ipod_artwork: true,
            ipod_assume: false,
            ipod_allow_other: false,
            ipod_textures,
            library_tracks: Vec::new(),
            library_rx: None,
            library_loading: false,
            library_selected: None,
            library_marked: Vec::new(),
            library_filter: String::new(),
            library_title: String::new(),
            library_artist: String::new(),
            library_album: String::new(),
            library_albumartist: String::new(),
            library_genre: String::new(),
            library_year: String::new(),
            library_track: String::new(),
            library_delete_confirm: false,
        }
    }

    pub(super) fn t(&self, ru: &'static str, en: &'static str) -> &'static str {
        if self.lang.is_ru() { ru } else { en }
    }

    fn selected_ipod_root(&self) -> Option<PathBuf> {
        self.ipod_devices
            .get(self.ipod_selected)
            .map(|device| device.root.clone())
    }

    fn ipod_options(&self) -> ipod::transfer::Options {
        ipod::transfer::Options {
            with_artwork: self.ipod_artwork,
            playlist: self.ipod_playlist.trim().to_string(),
            assume_nano2g: self.ipod_assume,
            allow_other: self.ipod_allow_other,
        }
    }

    pub(super) fn find_ipods(&mut self) {
        let roots = ipod::transfer::find_ipods();
        self.ipod_devices = roots
            .iter()
            .map(|root| ipod::transfer::describe(root))
            .collect();
        self.ipod_selected = 0;
        self.status = if self.ipod_devices.is_empty() {
            self.t("iPod не найден", "iPod not found").to_string()
        } else {
            self.t("iPod найден", "iPod found").to_string()
        };
    }

    fn reload_library(&mut self) {
        let Some(root) = self.selected_ipod_root() else {
            self.status = self
                .t("Сначала найдите iPod", "Find an iPod first")
                .to_string();
            return;
        };
        let (tx, rx) = std::sync::mpsc::channel();
        self.library_rx = Some(rx);
        self.library_loading = true;
        std::thread::spawn(move || {
            let _ = tx.send(ipod::library::list_tracks(&root));
        });
    }

    /// `additive` — выбор с Ctrl/Shift: отметить ещё один трек или снять отметку.
    fn select_library_track(&mut self, dbid: u64, additive: bool) {
        if additive {
            if let Some(position) = self.library_marked.iter().position(|value| *value == dbid) {
                self.library_marked.remove(position);
            } else {
                self.library_marked.push(dbid);
            }
        } else {
            self.library_marked.clear();
            self.library_marked.push(dbid);
        }
        self.library_selected = if self.library_marked.contains(&dbid) {
            Some(dbid)
        } else {
            self.library_marked.last().copied()
        };
        self.fill_library_fields();
    }

    fn select_all_library_tracks(&mut self, dbids: &[u64]) {
        self.library_marked = dbids.to_vec();
        self.library_selected = dbids.last().copied();
        self.library_delete_confirm = false;
        self.fill_library_fields();
    }

    fn clear_library_selection(&mut self) {
        self.library_marked.clear();
        self.library_selected = None;
        self.library_delete_confirm = false;
    }

    fn fill_library_fields(&mut self) {
        let Some(track) = self
            .library_selected
            .and_then(|dbid| self.library_tracks.iter().find(|track| track.dbid == dbid))
        else {
            return;
        };
        self.library_title = track.title.clone();
        self.library_artist = track.artist.clone();
        self.library_album = track.album.clone();
        self.library_albumartist = track.albumartist.clone();
        self.library_genre = track.genre.clone();
        self.library_year = track.year.to_string();
        self.library_track = track.track_number.to_string();
    }

    fn start_library_edit(&mut self) {
        let (Some(root), Some(dbid)) = (self.selected_ipod_root(), self.library_selected) else {
            return;
        };
        let parse_number = |value: &str, name: &str| -> Result<u32, String> {
            let value = value.trim();
            if value.is_empty() {
                return Ok(0);
            }
            value.parse::<u32>().map_err(|_| format!("{name}: {value}"))
        };
        let edits = match (
            parse_number(&self.library_year, self.t("год", "year")),
            parse_number(&self.library_track, self.t("№ трека", "track number")),
        ) {
            (Ok(year), Ok(track_number)) => ipod::writer::TrackEdits {
                title: Some(self.library_title.clone()),
                artist: Some(self.library_artist.clone()),
                album: Some(self.library_album.clone()),
                albumartist: Some(self.library_albumartist.clone()),
                genre: Some(self.library_genre.clone()),
                year: Some(year),
                track_number: Some(track_number),
            },
            (Err(error), _) | (_, Err(error)) => {
                self.status = error;
                return;
            }
        };
        let options = self.ipod_options();
        self.job = Some(Job::work(move |tx| {
            let mut send = |line: &str| {
                let _ = tx.send(Event::Line(line.to_string()));
            };
            match ipod::library::edit_tracks(&root, &[dbid], &edits, &options, &mut send) {
                Ok(count) => {
                    send(&format!(
                        "{}: {count}",
                        crate::i18n::t("Изменено треков", "Tracks edited")
                    ));
                    0
                }
                Err(error) => {
                    send(&error);
                    1
                }
            }
        }));
        self.status = self.labels.busy.to_string();
    }

    fn start_library_delete(&mut self) {
        let Some(root) = self.selected_ipod_root() else {
            return;
        };
        let dbids = self.library_marked.clone();
        if dbids.is_empty() {
            return;
        }
        let options = self.ipod_options();
        self.job = Some(Job::work(move |tx| {
            let mut send = |line: &str| {
                let _ = tx.send(Event::Line(line.to_string()));
            };
            match ipod::library::delete_tracks(&root, &dbids, &options, &mut send) {
                Ok(count) => {
                    send(&format!(
                        "{}: {count}",
                        crate::i18n::t("Удалено треков", "Tracks deleted")
                    ));
                    0
                }
                Err(error) => {
                    send(&error);
                    1
                }
            }
        }));
        self.library_delete_confirm = false;
        self.library_marked.clear();
        self.library_selected = None;
        self.status = self.labels.busy.to_string();
    }

    fn start_eject(&mut self) {
        let Some(root) = self.selected_ipod_root() else {
            return;
        };
        self.job = Some(Job::work(move |tx| {
            match crate::windows_eject::eject(&root) {
                Ok(()) => {
                    let _ = tx.send(Event::Line(
                        crate::i18n::t("iPod извлечён", "iPod ejected").to_string(),
                    ));
                    0
                }
                Err(error) => {
                    let _ = tx.send(Event::Line(error));
                    1
                }
            }
        }));
        self.status = self.labels.busy.to_string();
    }

    fn start_tool_updates(&mut self) {
        let lang = self.lang;
        self.job = Some(Job::work(move |tx| {
            let mut send = |line: String| {
                let _ = tx.send(Event::Line(line));
            };
            match crate::updates::available_updates(lang, &mut send) {
                Ok(updates) if updates.is_empty() => {
                    send(if lang.is_ru() {
                        "Инструменты уже обновлены".to_string()
                    } else {
                        "Tools are up to date".to_string()
                    });
                    0
                }
                Ok(_) => match crate::updates::update_all(lang, &mut send) {
                    Ok(()) => 0,
                    Err(error) => {
                        send(error);
                        1
                    }
                },
                Err(error) => {
                    send(error);
                    1
                }
            }
        }));
        self.status = self.labels.busy.to_string();
    }

    fn ipod_texture_for(
        &self,
        generation: ipod::models::Generation,
    ) -> Option<&egui::TextureHandle> {
        self.ipod_textures
            .get(generation.image_name())
            .or_else(|| self.ipod_textures.get("ipod_nano2g.png"))
    }

    fn push_log(&mut self, line: &str) {
        self.log.push_str(line);
        self.log.push('\n');
    }

    pub(super) fn busy(&self) -> bool {
        self.job.as_ref().is_some_and(Job::is_running)
    }

    fn poll_job(&mut self) -> bool {
        let mut running = false;
        let mut lines = Vec::new();
        let mut code = None;
        if let Some(job) = self.job.as_mut() {
            let (fresh, done) = job.poll();
            lines = fresh;
            code = done;
            running = job.is_running();
        }
        for line in &lines {
            let lower = line.to_ascii_lowercase();
            if lower.contains("destination:") || lower.contains("saved:") {
                self.download_done = self.download_done.saturating_add(1);
            }
            if lower.contains("error:") {
                self.download_errors = self.download_errors.saturating_add(1);
            }
            if lower.contains("skip") {
                self.download_skipped = self.download_skipped.saturating_add(1);
            }
            self.push_log(line);
        }
        if let Some(code) = code {
            self.job = None;
            let text = if code == 0 {
                self.t("готово", "done")
            } else {
                self.t("завершено с ошибкой", "finished with an error")
            };
            self.status = format!("{text} ({code})");
            self.files_loaded = false;
            self.rename_plan = None;
            self.library_tracks.clear();
            self.library_selected = None;
            self.library_marked.clear();
            if let Some(started) = self.download_started.take() {
                let size = self.cfg.cover_size();
                let dir = self.cfg.music_dir(&self.app_dir);
                self.job = Some(retag::enrich_job(
                    dir,
                    size,
                    self.cfg.meta_keys(),
                    self.lang,
                    Some(started),
                ));
                self.status = self.labels.busy.to_string();
                running = true;
            }
        }
        running
    }

    fn start_download(&mut self) {
        let urls: Vec<String> = self
            .links
            .lines()
            .map(str::trim)
            .filter(|line| line.starts_with("http"))
            .map(str::to_string)
            .collect();
        if urls.is_empty() {
            self.push_log(self.t(
                "Нет ссылок: вставьте адреса YouTube или SoundCloud.",
                "No links: paste YouTube or SoundCloud URLs.",
            ));
            return;
        }
        let (codec, kbps) = self.cfg.preset();
        let dir = self.cfg.music_dir(&self.app_dir);
        self.download_total = urls.len();
        self.download_done = 0;
        self.download_skipped = 0;
        self.download_errors = 0;
        self.push_log(&format!(
            "== {} ({} {}): {}",
            self.t("скачивание", "download"),
            codec.to_uppercase(),
            kbps,
            urls.len()
        ));
        self.push_log(&format!("-> {}", dir.display()));
        match downloader::start(&self.cfg, &self.app_dir, &urls) {
            Some(job) => {
                self.job = Some(job);
                self.download_started = Some(SystemTime::now());
                self.status = self.labels.busy.to_string();
            }
            None => {
                let warning = self.labels.ytdlp_missing.to_string();
                self.push_log(&warning);
                self.status = warning;
            }
        }
    }

    fn save_settings(&mut self) {
        match self.cfg.save(&self.app_dir) {
            Ok(()) => {
                self.status = self.labels.saved.to_string();
                self.push_log(&format!(
                    "{}: {}",
                    self.labels.saved,
                    self.app_dir.join("config.json").display()
                ));
            }
            Err(ex) => self.status = ex.to_string(),
        }
    }

    fn reload_files(&mut self) {
        let dir = self.cfg.music_dir(&self.app_dir);
        self.files = covers::list_audio(&dir);
        self.files_loaded = true;
        let files = &self.files;
        self.file_marked.retain(|path| files.contains(path));
        if self
            .file_selected
            .is_some_and(|index| index >= self.files.len())
        {
            self.file_selected = None;
        }
    }

    fn select_file(&mut self, index: usize) {
        self.file_selected = Some(index);
        self.candidates.clear();
        self.candidate_selected = None;
        let Some(path) = self.files.get(index) else {
            return;
        };
        let fields = tags::read(path).unwrap_or_default();
        self.local_title = fields.title.unwrap_or_default();
        self.local_artist = fields.artist.unwrap_or_default();
        self.local_album = fields.album.unwrap_or_default();
        self.local_genre = fields.genre.unwrap_or_default();
        self.local_year = fields.year.map(|year| year.to_string()).unwrap_or_default();
    }

    /// Отметка файла для передачи. `additive` — Ctrl/Shift: отметить ещё один
    /// файл или снять отметку, не трогая остальные.
    fn toggle_file_mark(&mut self, index: usize, additive: bool) {
        let Some(path) = self.files.get(index).cloned() else {
            return;
        };
        let marked = if additive {
            if let Some(position) = self.file_marked.iter().position(|item| *item == path) {
                self.file_marked.remove(position);
                false
            } else {
                self.file_marked.push(path);
                true
            }
        } else {
            self.file_marked.clear();
            self.file_marked.push(path);
            true
        };
        if marked {
            self.select_file(index);
        }
    }

    fn mark_all_files(&mut self) {
        self.file_marked = self.files.clone();
    }

    fn clear_file_marks(&mut self) {
        self.file_marked.clear();
    }

    fn save_local_tags(&mut self) {
        let Some(path) = self
            .file_selected
            .and_then(|index| self.files.get(index).cloned())
        else {
            return;
        };
        let year = match self.local_year.trim().parse::<u32>() {
            Ok(year) => Some(year),
            Err(_) if self.local_year.trim().is_empty() => None,
            Err(_) => {
                self.status = self
                    .t("Год должен быть числом", "Year must be a number")
                    .to_string();
                return;
            }
        };
        let fields = tags::Fields {
            title: Some(self.local_title.clone()),
            artist: Some(self.local_artist.clone()),
            album: Some(self.local_album.clone()),
            genre: Some(self.local_genre.clone()),
            year,
        };
        match tags::write(&path, &fields) {
            Ok(()) => {
                self.status = self.labels.saved.to_string();
                self.push_log(&format!(
                    "{}: {}",
                    self.t("Теги сохранены", "Tags saved"),
                    path.display()
                ));
                self.files_loaded = false;
            }
            Err(error) => self.status = error,
        }
    }

    fn refresh_cover_texture(&mut self, ctx: &egui::Context, path: Option<&Path>) {
        self.cover_texture = None;
        let Some(path) = path else { return };
        let Some(bytes) = covers::load_cover(path) else {
            return;
        };
        let Ok(image) = image::load_from_memory(&bytes) else {
            return;
        };
        let rgba = image.to_rgba8();
        let size = [rgba.width() as usize, rgba.height() as usize];
        let pixels = rgba.into_raw();
        self.cover_texture = Some(ctx.load_texture(
            "library_cover",
            egui::ColorImage::from_rgba_unmultiplied(size, &pixels),
            egui::TextureOptions::LINEAR,
        ));
    }

    fn start_candidates(&mut self) {
        let Some(index) = self.file_selected else {
            return;
        };
        let Some(path) = self.files.get(index).cloned() else {
            return;
        };
        let Some(fields) = tags::read(&path) else {
            self.push_log(self.t(
                "В файле нет тега — искать не по чему.",
                "No tag in the file — nothing to search by.",
            ));
            return;
        };
        let artist = fields.artist.unwrap_or_default();
        let title = fields.title.unwrap_or_default();
        if artist.trim().is_empty() || title.trim().is_empty() {
            self.push_log(self.t(
                "Нужны исполнитель и название в теге.",
                "Artist and title are required in the tag.",
            ));
            return;
        }
        let keys = self.cfg.meta_keys();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut lines = Vec::new();
            let found = meta::candidates(&keys, &artist, &title, &mut |line| lines.push(line));
            let _ = tx.send((found, lines));
        });
        self.candidates_rx = Some(rx);
        self.candidates_busy = true;
        self.status = self.labels.busy.to_string();
    }

    fn sidebar(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("navigation")
            .exact_width(220.0)
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(SIDEBAR)
                    .inner_margin(Margin::symmetric(12, 16)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    match &self.logo {
                        Some(logo) => {
                            ui.add_sized(
                                egui::vec2(38.0, 38.0),
                                egui::Image::new(egui::load::SizedTexture::new(
                                    logo.id(),
                                    egui::vec2(38.0, 38.0),
                                )),
                            );
                        }
                        None => {
                            ui.add_sized(
                                egui::vec2(38.0, 38.0),
                                egui::Button::new(
                                    RichText::new("♪").size(24.0).color(Color32::WHITE),
                                )
                                .fill(ACCENT)
                                .stroke(Stroke::NONE)
                                .corner_radius(CornerRadius::same(10)),
                            );
                        }
                    }
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Music Tools").strong().size(17.0));
                        ui.label(
                            RichText::new(env!("CARGO_PKG_VERSION"))
                                .small()
                                .color(MUTED),
                        );
                    });
                });
                ui.add_space(22.0);
                let library_name = self.t("Библиотека", "Library");
                let ipod_name = self.t("Передача на iPod", "Transfer to iPod");
                for (tab, icon, name) in [
                    (Tab::Overview, Icon::Home, self.labels.overview),
                    (Tab::Download, Icon::Download, self.labels.download),
                    (Tab::Library, Icon::Library, library_name),
                    (Tab::Ipod, Icon::Ipod, ipod_name),
                    (Tab::IpodLibrary, Icon::IpodLibrary, self.labels.library),
                    (Tab::Settings, Icon::Settings, self.labels.settings),
                ] {
                    let selected = self.tab == tab;
                    let (rect, response) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 40.0),
                        egui::Sense::click(),
                    );
                    ui.painter().rect_filled(
                        rect,
                        CornerRadius::same(8),
                        if selected {
                            ACCENT
                        } else {
                            Color32::TRANSPARENT
                        },
                    );
                    let icon_rect = egui::Rect::from_min_size(
                        rect.min + egui::vec2(12.0, 11.0),
                        egui::vec2(18.0, 18.0),
                    );
                    widgets::paint_icon(
                        ui,
                        icon,
                        icon_rect,
                        if selected { Color32::WHITE } else { MUTED },
                    );
                    ui.painter().text(
                        rect.left_center() + egui::vec2(40.0, 0.0),
                        egui::Align2::LEFT_CENTER,
                        name,
                        egui::FontId::proportional(14.0),
                        if selected { Color32::WHITE } else { MUTED },
                    );
                    if response.clicked() {
                        self.tab = tab;
                    }
                }
                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    ui.separator();
                    let (color, text) = if self.busy() {
                        (widgets::WARNING, self.labels.busy)
                    } else if self.status.to_ascii_lowercase().contains("error") {
                        (widgets::DANGER, self.t("ошибка", "error"))
                    } else {
                        (widgets::SUCCESS, self.t("готово", "ready"))
                    };
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("●").color(color).size(11.0));
                        ui.label(RichText::new(text).color(MUTED).size(12.0));
                    });
                });
            });
    }

    fn log_panel(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("log")
            .resizable(true)
            .default_height(86.0)
            .min_height(54.0)
            .max_height(220.0)
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(13, 15, 20))
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .inner_margin(Margin::symmetric(14, 8)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(self.labels.log).strong().size(12.0));
                    if !self.status.is_empty() {
                        ui.separator();
                        ui.label(RichText::new(&self.status).color(MUTED).size(12.0));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button(self.labels.clear).clicked() {
                            self.log.clear();
                        }
                        let can_stop = self.job.as_ref().is_some_and(Job::has_child);
                        if ui
                            .add_enabled(can_stop, widgets::secondary_button(self.labels.stop))
                            .clicked()
                        {
                            if let Some(job) = &self.job {
                                job.cancel();
                            }
                            self.status = self.labels.stopping.to_string();
                        }
                    });
                });
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .stick_to_bottom(true)
                    .max_height(48.0)
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&self.log).monospace().size(11.0).color(MUTED),
                            )
                            .wrap(),
                        );
                    });
            });
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.busy() && ctx.input(|input| input.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.status = self
                .t(
                    "Дождитесь завершения задачи перед закрытием",
                    "Wait for the current task to finish before closing",
                )
                .to_string();
        }
        let running = self.poll_job();

        let mut ready = None;
        if let Some(rx) = &self.candidates_rx
            && let Ok(value) = rx.try_recv()
        {
            ready = Some(value);
        }
        if let Some((found, lines)) = ready {
            for line in lines {
                self.push_log(&line);
            }
            self.candidates = found;
            self.candidate_selected = if self.candidates.is_empty() {
                None
            } else {
                Some(0)
            };
            self.candidates_rx = None;
            self.candidates_busy = false;
            self.status = format!("{}: {}", self.labels.find_candidates, self.candidates.len());
        }
        if let Some(rx) = &self.library_rx
            && let Ok(result) = rx.try_recv()
        {
            match result {
                Ok(tracks) => {
                    self.library_tracks = tracks;
                    self.library_selected = None;
                    self.library_marked.clear();
                    self.status = format!("{}: {}", self.labels.library, self.library_tracks.len());
                }
                Err(error) => self.status = error,
            }
            self.library_rx = None;
            self.library_loading = false;
        }
        if self.candidates_busy || running {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
        self.sidebar(ctx);
        self.log_panel(ctx);
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(BG)
                    .inner_margin(Margin::symmetric(22, 12)),
            )
            .show(ctx, |ui| match self.tab {
                Tab::Overview => self.overview_tab(ui),
                Tab::Download => self.download_tab(ui),
                Tab::Library => self.library_tab(ui),
                Tab::Ipod => self.ipod_tab(ui),
                Tab::IpodLibrary => self.ipod_library_tab(ui),
                Tab::Settings => self.settings_tab(ui),
            });
    }
}
