use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use eframe::egui::{self, Layout, RichText, Ui};

use super::Tab;
use super::widgets::{
    Icon, MUTED, WARNING, card_frame, elide_middle, format_gb, format_size, icon_glyph,
    primary_button, secondary_button, section_title, status_chip,
};

#[derive(Clone, Copy, Default)]
struct ToolReadiness {
    ffmpeg: bool,
    ffprobe: bool,
    ytdlp: bool,
    checked: bool,
}

struct ToolProbe {
    status: ToolReadiness,
    checked: bool,
    checked_at: Instant,
    pending: bool,
}

impl ToolProbe {
    fn new() -> Self {
        Self {
            status: ToolReadiness::default(),
            checked: false,
            checked_at: Instant::now(),
            pending: false,
        }
    }
}

static TOOL_PROBE: OnceLock<Mutex<ToolProbe>> = OnceLock::new();

fn lock_probe() -> std::sync::MutexGuard<'static, ToolProbe> {
    TOOL_PROBE
        .get_or_init(|| Mutex::new(ToolProbe::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn ytdlp_ready() -> bool {
    let Some(exe) = crate::env::which("yt-dlp") else {
        return false;
    };
    crate::env::command(exe)
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
}

fn check_tools() -> ToolReadiness {
    ToolReadiness {
        ffmpeg: crate::tools::bin_version("ffmpeg").0,
        ffprobe: crate::tools::bin_version("ffprobe").0,
        ytdlp: ytdlp_ready(),
        checked: true,
    }
}

fn tool_readiness(ui: &Ui) -> ToolReadiness {
    let (status, pending, start_check) = {
        let mut probe = lock_probe();
        let start_check = !probe.pending
            && (!probe.checked || probe.checked_at.elapsed() >= Duration::from_secs(30));
        if start_check {
            probe.pending = true;
            probe.checked_at = Instant::now();
        }
        (probe.status, probe.pending, start_check)
    };

    if start_check {
        std::thread::spawn(|| {
            let status = check_tools();
            let mut probe = lock_probe();
            probe.status = status;
            probe.checked = true;
            probe.pending = false;
        });
    }

    if pending {
        ui.ctx().request_repaint_after(Duration::from_millis(200));
    } else {
        ui.ctx().request_repaint_after(Duration::from_secs(30));
    }
    status
}

fn open_folder(path: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        crate::env::command("explorer")
            .arg(path)
            .spawn()
            .map(|_| ())
    }
    #[cfg(not(windows))]
    {
        #[cfg(target_os = "macos")]
        let program = "open";
        #[cfg(not(target_os = "macos"))]
        let program = "xdg-open";
        crate::env::command(program).arg(path).spawn().map(|_| ())
    }
}

fn overview_path_card(
    ui: &mut Ui,
    icon: Icon,
    title: &str,
    path: &Path,
    detail: &str,
    open_label: Option<&str>,
) -> bool {
    let mut open_clicked = false;
    card_frame().show(ui, |ui| {
        ui.set_min_height(164.0);
        section_title(ui, icon, title);
        ui.add_space(8.0);
        let full_path = path.display().to_string();
        let max_chars = (ui.available_width() / 7.4) as usize;
        ui.add(
            egui::Label::new(
                RichText::new(elide_middle(&full_path, max_chars.max(18)))
                    .monospace()
                    .size(12.0)
                    .color(MUTED),
            )
            .truncate(),
        )
        .on_hover_text(&full_path);
        ui.add_space(10.0);
        ui.add(egui::Label::new(
            RichText::new(detail).size(12.0).color(MUTED),
        ));
        if let Some(open_label) = open_label {
            ui.add_space(10.0);
            if ui
                .add_sized([ui.available_width(), 32.0], secondary_button(open_label))
                .clicked()
            {
                open_clicked = true;
            }
        }
    });
    open_clicked
}

#[derive(Clone, Copy)]
enum QuickAction {
    Download,
    ScanLibrary,
    SyncIpod,
    IpodLibrary,
}

impl super::App {
    pub(super) fn overview_tab(&mut self, ui: &mut egui::Ui) {
        let music_dir = self.cfg.music_dir(&self.app_dir);
        let config_path = self.app_dir.join("config.json");
        let config_size = std::fs::metadata(&config_path).ok().map(|meta| meta.len());
        let track_count = self.files.len();
        let version = env!("CARGO_PKG_VERSION");

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.label(
                    RichText::new(self.t("Обзор", "Overview"))
                        .strong()
                        .size(26.0),
                );
                ui.label(
                    RichText::new(self.t(
                        "Музыка, инструменты и iPod — в одном месте.",
                        "Your music, tools and iPod in one place.",
                    ))
                    .size(13.0)
                    .color(MUTED),
                );
                ui.add_space(16.0);

                let program_detail = format!("Music Tools {version}");
                let music_detail = if self.files_loaded {
                    format!(
                        "{}: {track_count}",
                        self.t("Треков в папке", "Tracks in folder")
                    )
                } else {
                    self.t(
                        "Используйте «Сканировать медиатеку»",
                        "Use “Scan Library” to load tracks",
                    )
                    .to_string()
                };
                let config_detail = config_size.map_or_else(
                    || self.t("Файл ещё не создан", "Not created yet").to_string(),
                    format_size,
                );
                let open_label = self.t("Открыть", "Open");
                let mut open_music = false;

                if ui.available_width() >= 620.0 {
                    ui.columns(3, |columns| {
                        overview_path_card(
                            &mut columns[0],
                            Icon::Folder,
                            self.t("Папка программы", "Program Folder"),
                            &self.app_dir,
                            &program_detail,
                            None,
                        );
                        open_music = overview_path_card(
                            &mut columns[1],
                            Icon::Music,
                            self.t("Папка музыки", "Music Folder"),
                            &music_dir,
                            &music_detail,
                            Some(open_label),
                        );
                        overview_path_card(
                            &mut columns[2],
                            Icon::File,
                            self.t("Файл настроек", "Settings File"),
                            &config_path,
                            &config_detail,
                            None,
                        );
                    });
                } else {
                    overview_path_card(
                        ui,
                        Icon::Folder,
                        self.t("Папка программы", "Program Folder"),
                        &self.app_dir,
                        &program_detail,
                        None,
                    );
                    ui.add_space(12.0);
                    open_music = overview_path_card(
                        ui,
                        Icon::Music,
                        self.t("Папка музыки", "Music Folder"),
                        &music_dir,
                        &music_detail,
                        Some(open_label),
                    );
                    ui.add_space(12.0);
                    overview_path_card(
                        ui,
                        Icon::File,
                        self.t("Файл настроек", "Settings File"),
                        &config_path,
                        &config_detail,
                        None,
                    );
                }

                if open_music {
                    if let Err(error) =
                        std::fs::create_dir_all(&music_dir).and_then(|_| open_folder(&music_dir))
                    {
                        self.status = error.to_string();
                    } else {
                        self.status = self
                            .t("Папка музыки открыта", "Music folder opened")
                            .to_string();
                    }
                }

                ui.add_space(16.0);
                if ui.available_width() >= 620.0 {
                    ui.columns(2, |columns| {
                        self.overview_status_card(&mut columns[0]);
                        self.overview_actions_card(&mut columns[1]);
                    });
                } else {
                    self.overview_status_card(ui);
                    ui.add_space(12.0);
                    self.overview_actions_card(ui);
                }
            });
    }

    fn overview_status_card(&mut self, ui: &mut Ui) {
        card_frame().show(ui, |ui| {
            ui.set_min_height(326.0);
            section_title(ui, Icon::Status, self.t("Статус", "Status"));
            ui.add_space(12.0);

            let readiness = tool_readiness(ui);
            for (name, description, ready) in [
                (
                    "ffmpeg",
                    self.t(
                        "Перекодировка, громкость и обложки",
                        "Conversion, loudness and artwork",
                    ),
                    readiness.ffmpeg,
                ),
                (
                    "ffprobe",
                    self.t(
                        "Длительность и параметры трека",
                        "Track duration and stream details",
                    ),
                    readiness.ffprobe,
                ),
                (
                    "yt-dlp",
                    self.t(
                        "Загрузка с YouTube и SoundCloud",
                        "YouTube and SoundCloud downloads",
                    ),
                    readiness.ytdlp,
                ),
            ] {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(name).monospace().strong());
                    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                        if readiness.checked {
                            status_chip(
                                ui,
                                ready,
                                if ready {
                                    self.t("Готов", "Ready")
                                } else {
                                    self.t("Не найден", "Missing")
                                },
                            );
                        } else {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("●").color(WARNING).size(11.0));
                                ui.label(
                                    RichText::new(self.t("Проверка…", "Checking…"))
                                        .color(WARNING)
                                        .size(12.0),
                                );
                            });
                        }
                    });
                });
                ui.add(egui::Label::new(
                    RichText::new(description).size(12.0).color(MUTED),
                ));
                ui.add_space(8.0);
            }

            ui.separator();
            ui.add_space(6.0);
            if let Some(device) = self.ipod_devices.get(self.ipod_selected) {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("iPod").strong());
                    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                        status_chip(ui, true, self.t("Подключён", "Connected"));
                    });
                });
                ui.add(egui::Label::new(
                    RichText::new(format!(
                        "{} · {}: {}",
                        device.model,
                        self.t("Свободно", "Free"),
                        format_gb(device.free)
                    ))
                    .size(12.0)
                    .color(MUTED),
                ));
                ui.add(egui::Label::new(
                    RichText::new(device.root.display().to_string())
                        .monospace()
                        .size(11.0)
                        .color(MUTED),
                ));
            } else {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("iPod").strong());
                    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                        status_chip(ui, false, self.t("Не подключён", "Not connected"));
                    });
                });
                ui.add(egui::Label::new(
                    RichText::new(self.t(
                        "Подключите iPod и используйте «Синхронизировать с iPod».",
                        "Connect an iPod and use “Sync to iPod”.",
                    ))
                    .size(12.0)
                    .color(MUTED),
                ));
            }
            ui.add_space(10.0);
            let check_label = self.t("Проверить инструменты", "Check tools");
            if ui
                .add_enabled(!self.busy(), secondary_button(check_label))
                .clicked()
            {
                let report = crate::tools::report(self.lang);
                self.push_log(&report);
            }
        });
    }

    fn overview_actions_card(&mut self, ui: &mut Ui) {
        card_frame().show(ui, |ui| {
            ui.set_min_height(326.0);
            section_title(ui, Icon::Quick, self.t("Быстрые действия", "Quick Actions"));
            ui.add_space(12.0);

            let actions = [
                (
                    Icon::Download,
                    self.t("Проверить загрузки", "Check for Downloads"),
                    self.t(
                        "Вставьте ссылки и скачайте новые треки.",
                        "Paste links and fetch new tracks.",
                    ),
                    QuickAction::Download,
                    true,
                ),
                (
                    Icon::Library,
                    self.t("Сканировать медиатеку", "Scan Library"),
                    self.t(
                        "Пересканировать аудиофайлы в папке музыки.",
                        "Reload audio files from your music folder.",
                    ),
                    QuickAction::ScanLibrary,
                    false,
                ),
                (
                    Icon::Ipod,
                    self.t("Синхронизировать с iPod", "Sync to iPod"),
                    self.t(
                        "Найти подключённый iPod и подготовить передачу.",
                        "Find a connected iPod and prepare a transfer.",
                    ),
                    QuickAction::SyncIpod,
                    false,
                ),
                (
                    Icon::IpodLibrary,
                    self.t("Медиатека iPod", "iPod Library"),
                    self.t(
                        "Просмотр и правка треков на iPod.",
                        "Browse and edit tracks stored on your iPod.",
                    ),
                    QuickAction::IpodLibrary,
                    false,
                ),
            ];

            let mut selected = None;
            for (icon, title, description, action, primary) in actions {
                let text = RichText::new(format!("{}  {title}", icon_glyph(icon))).size(13.0);
                let button = if primary {
                    primary_button(text)
                } else {
                    secondary_button(text)
                };
                if ui.add_sized([ui.available_width(), 34.0], button).clicked() {
                    selected = Some(action);
                }
                ui.add(egui::Label::new(
                    RichText::new(description).size(11.0).color(MUTED),
                ));
                ui.add_space(6.0);
            }

            match selected {
                Some(QuickAction::Download) => self.tab = Tab::Download,
                Some(QuickAction::ScanLibrary) => {
                    self.tab = Tab::Library;
                    self.reload_files();
                }
                Some(QuickAction::SyncIpod) => {
                    self.tab = Tab::Ipod;
                    self.find_ipods();
                }
                Some(QuickAction::IpodLibrary) => self.tab = Tab::IpodLibrary,
                None => {}
            }
        });
    }
}
