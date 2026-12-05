use eframe::egui::{self, Align, Color32, CornerRadius, Layout, RichText, Stroke, Ui, Vec2};

use super::widgets::{self, Icon};
use crate::ipod;
use crate::job::{Event, Job};

fn edit_field(ui: &mut Ui, label: &str, value: &mut String, enabled: bool) {
    ui.label(RichText::new(label).size(12.0).color(widgets::MUTED));
    ui.add_enabled(
        enabled,
        egui::TextEdit::singleline(value).desired_width(f32::INFINITY),
    );
    ui.add_space(4.0);
}

fn library_table(
    ui: &mut Ui,
    size: Vec2,
    tracks: &[ipod::library::TrackInfo],
    marked: &[u64],
    enabled: bool,
    empty_text: &str,
    mut on_select: impl FnMut(u64, bool),
) {
    let (width, height) = (size.x, size.y);
    ui.allocate_ui_with_layout(
        Vec2::new(width, height),
        Layout::top_down(Align::Min),
        |ui| {
            widgets::card_frame().show(ui, |ui| {
                ui.set_min_size(Vec2::new((width - 28.0).max(1.0), (height - 28.0).max(1.0)));
                let inner_width = ui.available_width();
                let size_width = 82.0_f32.min(inner_width * 0.28);
                let track_width = (inner_width - size_width).max(1.0);
                let row_height = 29.0;

                let (header_rect, _) =
                    ui.allocate_exact_size(Vec2::new(inner_width, 27.0), egui::Sense::hover());
                ui.painter()
                    .rect_filled(header_rect, CornerRadius::same(4), widgets::CARD_ALT);
                let header_track_rect = egui::Rect::from_min_size(
                    header_rect.min + Vec2::new(8.0, 0.0),
                    Vec2::new((track_width - 16.0).max(1.0), header_rect.height()),
                );
                let header_size_rect = egui::Rect::from_min_size(
                    header_rect.min + Vec2::new(track_width, 0.0),
                    Vec2::new((size_width - 8.0).max(1.0), header_rect.height()),
                );
                ui.put(
                    header_track_rect,
                    egui::Label::new(
                        RichText::new("TRACK")
                            .strong()
                            .size(11.0)
                            .color(widgets::MUTED),
                    )
                    .halign(Align::Min)
                    .selectable(false),
                );
                ui.put(
                    header_size_rect,
                    egui::Label::new(
                        RichText::new("SIZE")
                            .strong()
                            .size(11.0)
                            .color(widgets::MUTED),
                    )
                    .halign(Align::Max)
                    .selectable(false),
                );

                if tracks.is_empty() {
                    ui.add_space(18.0);
                    ui.label(RichText::new(empty_text).size(12.0).color(widgets::MUTED));
                    return;
                }

                ui.spacing_mut().item_spacing.y = 0.0;
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .max_height((height - 55.0).max(row_height))
                    .show_rows(ui, row_height, tracks.len(), |ui, range| {
                        for index in range {
                            let track = &tracks[index];
                            let is_marked = marked.contains(&track.dbid);
                            let sense = if enabled {
                                egui::Sense::click()
                            } else {
                                egui::Sense::hover()
                            };
                            let (rect, response) =
                                ui.allocate_exact_size(Vec2::new(inner_width, row_height), sense);
                            let fill = if is_marked {
                                widgets::ACCENT_SOFT
                            } else if response.hovered() && enabled {
                                Color32::from_rgb(31, 35, 44)
                            } else if index % 2 == 0 {
                                widgets::CARD
                            } else {
                                widgets::CARD_ALT
                            };
                            ui.painter().rect_filled(rect, CornerRadius::same(4), fill);

                            let title = if track.title.trim().is_empty() {
                                track.path.rsplit(':').next().unwrap_or("—")
                            } else {
                                track.title.as_str()
                            };
                            let track_text = if track.artist.trim().is_empty() {
                                if track.album.trim().is_empty() {
                                    title.to_string()
                                } else {
                                    format!("{title} — {}", track.album)
                                }
                            } else {
                                format!("{title} — {}", track.artist)
                            };
                            let track_rect = egui::Rect::from_min_size(
                                rect.min + Vec2::new(8.0, 0.0),
                                Vec2::new((track_width - 16.0).max(1.0), row_height),
                            );
                            let size_rect = egui::Rect::from_min_size(
                                rect.min + Vec2::new(track_width, 0.0),
                                Vec2::new((size_width - 8.0).max(1.0), row_height),
                            );
                            ui.put(
                                track_rect,
                                egui::Label::new(RichText::new(track_text).size(12.0).color(
                                    if is_marked {
                                        Color32::WHITE
                                    } else {
                                        widgets::TEXT
                                    },
                                ))
                                .halign(Align::Min)
                                .truncate()
                                .selectable(false),
                            );
                            ui.put(
                                size_rect,
                                egui::Label::new(
                                    RichText::new(widgets::format_size(u64::from(track.size)))
                                        .size(11.0)
                                        .color(widgets::MUTED),
                                )
                                .halign(Align::Max)
                                .truncate()
                                .selectable(false),
                            );

                            if enabled && response.clicked() {
                                let additive =
                                    ui.input(|input| input.modifiers.ctrl || input.modifiers.shift);
                                on_select(track.dbid, additive);
                            }
                        }
                    });
            });
        },
    );
}

fn library_editor(ui: &mut Ui, app: &mut super::App, width: f32, height: f32) {
    let labels = app.labels;
    let can_edit = !app.busy()
        && !app.library_loading
        && app.selected_ipod_root().is_some()
        && app.library_marked.len() <= 1
        && app.library_selected.is_some();
    let can_delete = !app.busy()
        && !app.library_loading
        && app.selected_ipod_root().is_some()
        && !app.library_marked.is_empty();

    ui.allocate_ui_with_layout(
        Vec2::new(width, height),
        Layout::top_down(Align::Min),
        |ui| {
            widgets::card_frame().show(ui, |ui| {
                ui.set_min_size(Vec2::new((width - 28.0).max(1.0), (height - 28.0).max(1.0)));
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .max_height((height - 28.0).max(1.0))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(app.t("РЕДАКТИРОВАТЬ ТРЕК", "EDIT TRACK"))
                                .strong()
                                .size(13.0)
                                .color(widgets::TEXT),
                        );
                        ui.add_space(6.0);
                        if let Some(track) = app
                            .library_tracks
                            .iter()
                            .find(|track| Some(track.dbid) == app.library_selected)
                        {
                            ui.label(
                                RichText::new(format!(
                                    "{} · {} · {} {}",
                                    track.path,
                                    widgets::format_size(track.size as u64),
                                    track.duration_secs,
                                    app.t("сек", "sec")
                                ))
                                .size(11.0)
                                .color(widgets::MUTED),
                            );
                            ui.add_space(6.0);
                        }
                        if app.library_marked.len() > 1 {
                            ui.label(
                                RichText::new(format!(
                                    "{}: {}. {}",
                                    app.t("Выбрано треков", "Tracks selected"),
                                    app.library_marked.len(),
                                    app.t(
                                        "Для правки выберите один трек.",
                                        "Select one track to edit it."
                                    )
                                ))
                                .size(12.0)
                                .color(widgets::MUTED),
                            );
                            ui.add_space(8.0);
                        } else if app.library_selected.is_none() {
                            ui.label(
                                RichText::new(app.t(
                                    "Выберите трек в списке слева.",
                                    "Select a track in the list on the left.",
                                ))
                                .size(12.0)
                                .color(widgets::MUTED),
                            );
                            ui.add_space(8.0);
                        }

                        edit_field(ui, labels.field_title, &mut app.library_title, can_edit);
                        edit_field(ui, labels.field_artist, &mut app.library_artist, can_edit);
                        edit_field(ui, labels.field_album, &mut app.library_album, can_edit);
                        edit_field(
                            ui,
                            labels.field_albumartist,
                            &mut app.library_albumartist,
                            can_edit,
                        );
                        edit_field(ui, labels.field_genre, &mut app.library_genre, can_edit);
                        ui.columns(2, |ui| {
                            edit_field(
                                &mut ui[0],
                                labels.library_year,
                                &mut app.library_year,
                                can_edit,
                            );
                            edit_field(
                                &mut ui[1],
                                labels.library_track,
                                &mut app.library_track,
                                can_edit,
                            );
                        });

                        ui.add_space(6.0);
                        let full_width = ui.available_width();
                        if ui
                            .add_enabled(
                                can_edit,
                                widgets::primary_button(labels.library_apply)
                                    .min_size(Vec2::new(full_width, 36.0)),
                            )
                            .clicked()
                        {
                            app.library_delete_confirm = false;
                            app.start_library_edit();
                        }

                        ui.add_space(8.0);
                        if app.library_delete_confirm {
                            ui.label(
                                RichText::new(format!(
                                    "{} ({}: {})",
                                    labels.library_delete_confirm,
                                    app.t("треков", "tracks"),
                                    app.library_marked.len()
                                ))
                                .size(12.0)
                                .color(widgets::DANGER),
                            );
                            ui.add_space(6.0);
                        }
                        let delete_text = if app.library_delete_confirm {
                            app.t("Подтвердить удаление", "Confirm deletion")
                        } else {
                            labels.library_delete
                        };
                        if ui
                            .add_enabled(
                                can_delete,
                                widgets::danger_button(delete_text)
                                    .min_size(Vec2::new(full_width, 36.0)),
                            )
                            .clicked()
                        {
                            if app.library_delete_confirm {
                                app.start_library_delete();
                            } else {
                                app.library_delete_confirm = true;
                            }
                        }
                    });
            });
        },
    );
}

impl super::App {
    fn invalidate_ipod_library(&mut self) {
        self.library_rx = None;
        self.library_loading = false;
        self.library_tracks.clear();
        self.library_selected = None;
        self.library_marked.clear();
        self.library_delete_confirm = false;
        self.library_title.clear();
        self.library_artist.clear();
        self.library_album.clear();
        self.library_albumartist.clear();
        self.library_genre.clear();
        self.library_year.clear();
        self.library_track.clear();
    }

    /// `only_marked` — передавать только файлы, отмеченные в «Библиотеке», а не всю папку.
    fn start_ipod_transfer(&mut self, only_marked: bool) {
        if self.busy() {
            return;
        }
        let Some(root) = self.selected_ipod_root() else {
            self.status = self.t("iPod не найден", "iPod not found").to_string();
            return;
        };
        let Some(device) = self.ipod_devices.get(self.ipod_selected) else {
            self.status = self.t("iPod не найден", "iPod not found").to_string();
            return;
        };
        if let Err(error) =
            ipod::transfer::check_model(device, self.ipod_assume, self.ipod_allow_other)
        {
            self.status = error;
            return;
        }

        let source = self.cfg.music_dir(&self.app_dir);
        let files = if only_marked {
            let mut selected: Vec<std::path::PathBuf> = self
                .file_marked
                .iter()
                .filter(|path| path.is_file())
                .cloned()
                .collect();
            if selected.is_empty() {
                self.status = self
                    .t("Не отмечено ни одного трека", "No tracks marked")
                    .to_string();
                return;
            }
            selected.sort();
            selected
        } else {
            if !source.exists() {
                self.status = self
                    .t("Путь к музыке не существует", "Music path does not exist")
                    .to_string();
                return;
            }
            let files = ipod::transfer::collect_audio(&source);
            if files.is_empty() {
                self.status = self
                    .t("Аудиофайлы не найдены", "No audio files found")
                    .to_string();
                return;
            }
            files
        };

        let options = self.ipod_options();
        self.job = Some(Job::work(move |tx| {
            let mut send = |line: &str| {
                let _ = tx.send(Event::Line(line.to_string()));
            };
            match ipod::transfer::transfer(Some(&root), &files, &options, &mut send) {
                Ok(outcome) => {
                    send(&format!(
                        "{}: {}, {}: {}, {}: {}",
                        crate::i18n::t("Добавлено", "Added"),
                        outcome.added,
                        crate::i18n::t("уже на iPod", "already on iPod"),
                        outcome.already,
                        crate::i18n::t("всего треков", "total tracks"),
                        outcome.total
                    ));
                    if let Some(backup) = outcome.backup {
                        send(&format!(
                            "{}: {}",
                            crate::i18n::t("Резервная копия базы", "Database backup"),
                            backup.display()
                        ));
                    }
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

    pub(super) fn ipod_tab(&mut self, ui: &mut egui::Ui) {
        let busy = self.busy();
        let library_loading = self.library_loading;
        let title = self.t("Передача на iPod", "Transfer to iPod");
        let find_text = self.t("Найти iPod", "Find iPod");
        let no_device_text = self.t("iPod не найден", "iPod not found");
        let connect_text = self.t(
            "Подключите iPod и нажмите «Найти iPod». Устройство должно быть смонтировано как диск.",
            "Connect the iPod and press “Find iPod”. It must be mounted as a drive.",
        );

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    widgets::section_title(ui, Icon::Ipod, title);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add_enabled(
                                !busy && !library_loading,
                                widgets::secondary_button(find_text),
                            )
                            .clicked()
                        {
                            self.invalidate_ipod_library();
                            self.find_ipods();
                        }
                    });
                });
                ui.add_space(12.0);

                let devices = self.ipod_devices.clone();
                let device = devices.get(self.ipod_selected).cloned();
                let model_check = device.as_ref().map(|device| {
                    ipod::transfer::check_model(device, self.ipod_assume, self.ipod_allow_other)
                });
                let model_ok = model_check
                    .as_ref()
                    .is_some_and(|result| result.is_ok());

                let device_card_width = ui.available_width();
                widgets::card_frame().show(ui, |ui| {
                    ui.set_min_width(device_card_width - 28.0);
                    if device.is_none() {
                        ui.set_min_height(132.0);
                        ui.vertical_centered(|ui| {
                            ui.add_space(10.0);
                            widgets::draw_icon(ui, Icon::Ipod, widgets::MUTED, 44.0);
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new(no_device_text)
                                    .strong()
                                    .size(18.0)
                                    .color(widgets::DANGER),
                            );
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(connect_text)
                                    .size(12.0)
                                    .color(widgets::MUTED),
                            );
                            ui.add_space(10.0);
                        });
                    } else {
                    ui.horizontal_top(|ui| {
                        if let Some(device) = device.as_ref()
                            && let Some(texture) = self.ipod_texture_for(device.generation).cloned()
                        {
                            ui.add(
                                egui::Image::from_texture(&texture)
                                    .max_size(Vec2::new(108.0, 154.0))
                                    .bg_fill(Color32::TRANSPARENT),
                            );
                        }
                        ui.add_space(18.0);
                        ui.vertical(|ui| {
                            if let Some(device) = &device {
                                ui.label(RichText::new(&device.model).strong().size(20.0));
                                ui.label(
                                    RichText::new(device.root.display().to_string())
                                        .monospace()
                                        .small()
                                        .color(widgets::MUTED),
                                );
                                ui.add_space(6.0);

                                let mut changed_device = false;
                                ui.add_enabled_ui(!busy && !library_loading, |ui| {
                                    egui::ComboBox::from_id_salt("ipod_device")
                                        .selected_text(format!(
                                            "{}  ·  {}",
                                            device.model,
                                            device.root.display()
                                        ))
                                        .width(ui.available_width().max(220.0))
                                        .show_ui(ui, |ui| {
                                            for (index, item) in devices.iter().enumerate() {
                                                if ui
                                                    .selectable_label(
                                                        self.ipod_selected == index,
                                                        format!(
                                                            "{}  ·  {}",
                                                            item.model,
                                                            item.root.display()
                                                        ),
                                                    )
                                                    .clicked()
                                                {
                                                    self.ipod_selected = index;
                                                    changed_device = true;
                                                }
                                            }
                                        });
                                });
                                if changed_device {
                                    self.invalidate_ipod_library();
                                }

                                let capacity = ipod::models::lookup_model(&device.model_number)
                                    .map(|info| info.capacity_gb)
                                    .filter(|capacity| *capacity > 0.0)
                                    .map(|capacity| {
                                        if capacity.fract() == 0.0 {
                                            format!("{} GB", capacity as u32)
                                        } else {
                                            format!("{capacity} GB")
                                        }
                                    })
                                    .unwrap_or_else(|| "—".to_string());
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(self.t("Ёмкость", "Capacity"))
                                            .size(12.0)
                                            .color(widgets::MUTED),
                                    );
                                    ui.label(RichText::new(capacity).strong().size(13.0));
                                    ui.add_space(18.0);
                                    ui.label(
                                        RichText::new(self.t("Свободно", "Free"))
                                            .size(12.0)
                                            .color(widgets::MUTED),
                                    );
                                    ui.label(
                                        RichText::new(widgets::format_size(device.free))
                                            .strong()
                                            .size(13.0),
                                    );
                                });
                                if !device.model_number.trim().is_empty() {
                                    ui.label(
                                        RichText::new(format!(
                                            "{}: {}",
                                            self.t("Модель", "Model"),
                                            device.model_number
                                        ))
                                        .small()
                                        .color(widgets::MUTED),
                                    );
                                }

                                let status_text = match &model_check {
                                    Some(Ok(_)) => match device.generation {
                                        ipod::models::Generation::Nano2 => self
                                            .t("Модель подтверждена", "Model confirmed")
                                            .to_string(),
                                        ipod::models::Generation::Unknown => self
                                            .t(
                                                "Модель неизвестна; запись разрешена как nano 2G",
                                                "Model unknown; writing allowed as nano 2G",
                                            )
                                            .to_string(),
                                        _ => self
                                            .t(
                                                "Модель разрешена экспериментально",
                                                "Model allowed experimentally",
                                            )
                                            .to_string(),
                                    },
                                    Some(Err(_)) => self
                                        .t("Модель не поддерживается", "Model not supported")
                                        .to_string(),
                                    None => no_device_text.to_string(),
                                };
                                widgets::status_chip(ui, model_ok, &status_text);
                                if let Some(Err(error)) = model_check {
                                    ui.label(
                                        RichText::new(error)
                                            .small()
                                            .color(widgets::DANGER)
                                            ,
                                    );
                                }
                            }
                        });
                    });
                    }
                });
                ui.add_space(14.0);

                let artwork_text = self.t("Добавлять обложки из тегов", "Add artwork from tags");
                let assume_text = self.t(
                    "Это точно nano 2G (если модель не определилась)",
                    "This is nano 2G (if the model is unknown)",
                );
                let allow_other_text = self.t(
                    "Разрешить другие модели (экспериментально)",
                    "Allow other models (experimental)",
                );
                let playlist_text = self.t("Плейлист", "Playlist");
                let playlist_hint = self.t(
                    "необязательно — пусто означает общую медиатеку",
                    "optional — leave empty for the main library",
                );

                widgets::card_frame().show(ui, |ui| {
                    widgets::section_title(
                        ui,
                        Icon::Format,
                        self.t("Параметры передачи", "Transfer options"),
                    );
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        ui.add_enabled(
                            !busy,
                            egui::Checkbox::new(&mut self.ipod_artwork, artwork_text),
                        );
                        ui.add_enabled(
                            !busy,
                            egui::Checkbox::new(&mut self.ipod_assume, assume_text),
                        );
                        ui.add_enabled(
                            !busy,
                            egui::Checkbox::new(&mut self.ipod_allow_other, allow_other_text),
                        );
                    });
                    ui.add_space(10.0);

                    ui.label(RichText::new(playlist_text).size(12.0).color(widgets::MUTED));
                    ui.add_enabled(
                        !busy,
                        egui::TextEdit::singleline(&mut self.ipod_playlist)
                            .desired_width(f32::INFINITY)
                            .hint_text(playlist_hint),
                    );
                    ui.add_space(10.0);

                    ui.label(
                        RichText::new(self.labels.music_folder)
                            .size(12.0)
                            .color(widgets::MUTED),
                    );
                    let folder_response = ui.add_enabled(
                        !busy,
                        egui::TextEdit::singleline(&mut self.cfg.music_dir)
                            .desired_width(f32::INFINITY)
                            .hint_text(self.labels.music_folder_hint),
                    );
                    if folder_response.changed()
                        && let Err(error) = self.cfg.save(&self.app_dir)
                    {
                        self.status = error.to_string();
                    }
                    if self.cfg.music_dir.trim().is_empty() {
                        ui.label(
                            RichText::new(
                                self.cfg
                                    .music_dir(&self.app_dir)
                                    .display()
                                    .to_string(),
                            )
                            .small()
                            .color(widgets::MUTED),
                        );
                    }

                    ui.add_space(14.0);
                    let can_transfer = !busy && device.is_some() && model_ok;
                    let marked_count = self.file_marked.len();
                    let transfer_text = self.t("Передать музыку", "Transfer music");
                    let transfer_selected_text = format!(
                        "{} ({marked_count})",
                        self.t("Передать отмеченные", "Transfer marked")
                    );
                    let transfer_all_text = self.t("Всю папку", "Whole folder");
                    if marked_count > 0 {
                        ui.label(
                            RichText::new(format!(
                                "{}: {}",
                                self.t("Отмечено для передачи", "Marked for transfer"),
                                marked_count
                            ))
                            .size(12.0)
                            .color(widgets::TEXT),
                        );
                    }
                    ui.label(
                        RichText::new(self.t(
                            "Отметьте треки в «Библиотеке» (Ctrl+клик) — тогда сверяться будут только они, а не вся папка.",
                            "Mark tracks in Library (Ctrl+click) and only those are checked, not the whole folder.",
                        ))
                        .small()
                        .color(widgets::MUTED),
                    );
                    ui.horizontal(|ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add_enabled(
                                    !busy && device.is_some(),
                                    widgets::secondary_button(self.labels.eject)
                                        .min_size(Vec2::new(142.0, 36.0)),
                                )
                                .clicked()
                            {
                                self.start_eject();
                            }
                            ui.add_space(8.0);
                            if marked_count > 0 {
                                if ui
                                    .add_enabled(
                                        can_transfer,
                                        widgets::primary_button(transfer_selected_text)
                                            .min_size(Vec2::new(196.0, 36.0)),
                                    )
                                    .clicked()
                                {
                                    self.start_ipod_transfer(true);
                                }
                                ui.add_space(8.0);
                                if ui
                                    .add_enabled(
                                        can_transfer,
                                        widgets::secondary_button(transfer_all_text)
                                            .min_size(Vec2::new(120.0, 36.0)),
                                    )
                                    .clicked()
                                {
                                    self.start_ipod_transfer(false);
                                }
                            } else if ui
                                .add_enabled(
                                    can_transfer,
                                    widgets::primary_button(transfer_text)
                                        .min_size(Vec2::new(166.0, 36.0)),
                                )
                                .clicked()
                            {
                                self.start_ipod_transfer(false);
                            }
                        });
                    });
                });
                ui.add_space(14.0);

                egui::Frame::new()
                    .fill(Color32::from_rgb(38, 32, 18))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(120, 88, 25)))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(egui::Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.horizontal_top(|ui| {
                            ui.label(
                                RichText::new("!")
                                    .strong()
                                    .size(18.0)
                                    .color(widgets::WARNING),
                            );
                            ui.label(
                                RichText::new(self.t(
                                    "Перед записью создаётся резервная копия iTunesDB в MusicToolsBackups. Закройте iTunes перед передачей или правкой медиатеки. После завершения безопасно извлеките iPod.",
                                    "MusicTools backs up iTunesDB to MusicToolsBackups before writing. Close iTunes before transferring or editing the library. Safely eject the iPod when finished.",
                                ))
                                .size(12.0)
                                .color(widgets::TEXT)
                                ,
                            );
                        });
                    });
            });
    }

    pub(super) fn ipod_library_tab(&mut self, ui: &mut egui::Ui) {
        let busy = self.busy();
        let loading = self.library_loading;
        let has_device = self.selected_ipod_root().is_some();
        let labels = self.labels;
        if loading {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(200));
        }

        ui.horizontal(|ui| {
            widgets::section_title(ui, Icon::IpodLibrary, labels.library);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(format!(
                        "{}: {}",
                        self.t("Треков", "Tracks"),
                        self.library_tracks.len()
                    ))
                    .size(12.0)
                    .color(widgets::MUTED),
                );
                if !self.library_marked.is_empty() {
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new(format!(
                            "{}: {}",
                            self.t("Выбрано", "Selected"),
                            self.library_marked.len()
                        ))
                        .size(12.0)
                        .color(widgets::MUTED),
                    );
                }
            });
        });
        ui.add_space(4.0);
        ui.label(
            RichText::new(labels.library_hint)
                .small()
                .color(widgets::MUTED),
        );
        ui.add_space(10.0);

        let query = self.library_filter.trim().to_lowercase();
        let tracks: Vec<ipod::library::TrackInfo> = self
            .library_tracks
            .iter()
            .filter(|track| {
                query.is_empty()
                    || [
                        track.title.as_str(),
                        track.artist.as_str(),
                        track.album.as_str(),
                        track.albumartist.as_str(),
                    ]
                    .iter()
                    .any(|value| value.to_lowercase().contains(&query))
            })
            .cloned()
            .collect();
        if self
            .library_selected
            .is_some_and(|selected| !tracks.iter().any(|track| track.dbid == selected))
        {
            self.library_selected = None;
            self.library_delete_confirm = false;
        }
        self.library_marked
            .retain(|dbid| tracks.iter().any(|track| track.dbid == *dbid));
        if self.library_selected.is_none() {
            self.library_selected = self.library_marked.last().copied();
        }
        let marked = self.library_marked.clone();
        let all_marked =
            !tracks.is_empty() && tracks.iter().all(|track| marked.contains(&track.dbid));
        let select_all_text = if all_marked {
            self.t("Снять выбор", "Clear selection")
        } else {
            self.t("Выбрать все", "Select all")
        };
        let can_select_all = !busy && !loading && !tracks.is_empty();

        ui.horizontal(|ui| {
            let search_width = (ui.available_width() - 430.0).max(140.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.library_filter)
                    .desired_width(search_width)
                    .hint_text(labels.library_search),
            );
            ui.add_space(8.0);
            if ui
                .add_enabled(!busy && !loading, widgets::secondary_button(labels.refresh))
                .clicked()
            {
                if self.ipod_devices.is_empty() {
                    self.invalidate_ipod_library();
                    self.find_ipods();
                }
                if self.selected_ipod_root().is_some() {
                    self.library_tracks.clear();
                    self.library_selected = None;
                    self.library_marked.clear();
                    self.library_delete_confirm = false;
                    self.reload_library();
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(200));
                }
            }
            if ui
                .add_enabled(can_select_all, widgets::secondary_button(select_all_text))
                .clicked()
            {
                if all_marked {
                    self.clear_library_selection();
                } else {
                    let dbids: Vec<u64> = tracks.iter().map(|track| track.dbid).collect();
                    self.select_all_library_tracks(&dbids);
                }
            }
            if ui
                .add_enabled(
                    !busy && !loading && has_device,
                    widgets::secondary_button(labels.eject),
                )
                .clicked()
            {
                self.start_eject();
            }
        });

        if let Some(device) = self.ipod_devices.get(self.ipod_selected) {
            ui.add_space(6.0);
            ui.label(
                RichText::new(format!("{}  ·  {}", device.model, device.root.display()))
                    .small()
                    .color(widgets::MUTED),
            );
        }
        ui.add_space(10.0);

        let empty_text = if loading {
            labels.busy
        } else if self.library_tracks.is_empty() {
            labels.library_empty
        } else {
            self.t("Ничего не найдено", "No matches")
        };
        let selection_enabled = !busy && !loading;
        let width = ui.available_width();
        let height = ui.available_height().max(180.0);

        if width >= 640.0 {
            let editor_width = (width * 0.34).clamp(260.0, 340.0);
            let table_width = (width - editor_width - 14.0).max(220.0);
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(
                    Vec2::new(table_width, height),
                    Layout::top_down(Align::Min),
                    |ui| {
                        library_table(
                            ui,
                            Vec2::new(table_width, height),
                            &tracks,
                            &marked,
                            selection_enabled,
                            empty_text,
                            |dbid, additive| {
                                self.select_library_track(dbid, additive);
                                self.library_delete_confirm = false;
                            },
                        );
                    },
                );
                ui.add_space(14.0);
                library_editor(ui, self, editor_width, height);
            });
        } else {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let width = ui.available_width();
                    library_table(
                        ui,
                        Vec2::new(width, 270.0),
                        &tracks,
                        &marked,
                        selection_enabled,
                        empty_text,
                        |dbid, additive| {
                            self.select_library_track(dbid, additive);
                            self.library_delete_confirm = false;
                        },
                    );
                    ui.add_space(14.0);
                    library_editor(ui, self, width, 570.0);
                });
        }
    }
}
