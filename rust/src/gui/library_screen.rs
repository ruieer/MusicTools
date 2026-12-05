use std::path::Path;

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Layout, Margin, RichText, Stroke, Ui,
};

use super::widgets::{self, ACCENT, ACCENT_SOFT, BORDER, CARD_ALT, Icon, MUTED, TEXT};
use crate::job::{Event, Job};
use crate::{covers, gain, rename, retag, settings, tags};

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default()
}

fn file_size(path: &Path) -> String {
    std::fs::metadata(path)
        .map(|meta| widgets::format_size(meta.len()))
        .unwrap_or_else(|_| "—".to_string())
}

fn labeled_field(ui: &mut Ui, label: &str, value: &mut String, width: f32, enabled: bool) {
    ui.label(RichText::new(label).size(11.0).color(MUTED));
    ui.add_enabled(
        enabled,
        egui::TextEdit::singleline(value)
            .id_salt(label)
            .desired_width(width)
            .margin(egui::vec2(8.0, 5.0)),
    );
}

fn elide(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut shortened: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    shortened.push('…');
    shortened
}

impl super::App {
    pub(super) fn library_tab(&mut self, ui: &mut egui::Ui) {
        if !self.files_loaded {
            self.cover_texture_path = None;
            self.reload_files();
            self.sync_local_tags();
        }

        let selected_path = self.selected_file_path();
        if self.cover_texture_path != selected_path {
            self.cover_texture_path = selected_path.clone();
            self.refresh_cover_texture(ui.ctx(), selected_path.as_deref());
        }

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.horizontal(|ui| {
                    widgets::section_title(ui, Icon::Library, self.t("Библиотека", "Library"));
                    ui.label(
                        RichText::new(format!(
                            "{}: {}",
                            self.t("файлов", "files"),
                            self.files.len()
                        ))
                        .size(12.0)
                        .color(MUTED),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let blocked =
                            self.busy() || self.candidates_busy || self.candidates_rx.is_some();
                        if ui
                            .add_enabled(!blocked, widgets::secondary_button(self.labels.refresh))
                            .clicked()
                        {
                            self.reload_files();
                            self.sync_local_tags();
                            self.cover_texture_path = None;
                        }
                    });
                });
                ui.add_space(8.0);

                let main_height = (ui.available_height() - 200.0).clamp(380.0, 620.0);
                let available_width = ui.available_width();
                if available_width >= 760.0 {
                    ui.horizontal_top(|ui| {
                        let gap = ui.spacing().item_spacing.x;
                        let left_width = (available_width * 0.36).clamp(270.0, 400.0);
                        let right_width = (available_width - left_width - gap).max(300.0);
                        ui.allocate_ui_with_layout(
                            egui::vec2(left_width, main_height),
                            Layout::top_down(Align::Min),
                            |ui| self.library_files_panel(ui, left_width, main_height),
                        );
                        ui.allocate_ui_with_layout(
                            egui::vec2(right_width, main_height),
                            Layout::top_down(Align::Min),
                            |ui| self.library_selected_panel(ui, right_width, main_height),
                        );
                    });
                } else {
                    ui.allocate_ui_with_layout(
                        egui::vec2(available_width, main_height),
                        Layout::top_down(Align::Min),
                        |ui| self.library_files_panel(ui, available_width, main_height),
                    );
                    ui.allocate_ui_with_layout(
                        egui::vec2(available_width, main_height),
                        Layout::top_down(Align::Min),
                        |ui| self.library_selected_panel(ui, available_width, main_height),
                    );
                }

                ui.add_space(12.0);
                if available_width >= 860.0 {
                    ui.horizontal_top(|ui| {
                        let gap = ui.spacing().item_spacing.x;
                        let rename_width = (available_width * 0.54).clamp(380.0, 620.0);
                        let gain_width = (available_width - rename_width - gap).max(320.0);
                        ui.allocate_ui_with_layout(
                            egui::vec2(rename_width, 0.0),
                            Layout::top_down(Align::Min),
                            |ui| self.library_rename_card(ui, rename_width),
                        );
                        ui.allocate_ui_with_layout(
                            egui::vec2(gain_width, 0.0),
                            Layout::top_down(Align::Min),
                            |ui| self.library_gain_card(ui, gain_width),
                        );
                    });
                } else {
                    ui.allocate_ui_with_layout(
                        egui::vec2(available_width, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| self.library_rename_card(ui, available_width),
                    );
                    ui.add_space(12.0);
                    ui.allocate_ui_with_layout(
                        egui::vec2(available_width, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| self.library_gain_card(ui, available_width),
                    );
                }
            });
    }

    fn selected_file_path(&self) -> Option<std::path::PathBuf> {
        self.file_selected
            .and_then(|index| self.files.get(index))
            .cloned()
    }

    fn sync_local_tags(&mut self) {
        let Some(path) = self.selected_file_path() else {
            return;
        };
        let fields = tags::read(&path).unwrap_or_default();
        self.local_title = fields.title.unwrap_or_default();
        self.local_artist = fields.artist.unwrap_or_default();
        self.local_album = fields.album.unwrap_or_default();
        self.local_genre = fields.genre.unwrap_or_default();
        self.local_year = fields.year.map(|year| year.to_string()).unwrap_or_default();
    }

    fn library_files_panel(&mut self, ui: &mut Ui, width: f32, _height: f32) {
        widgets::card_frame().show(ui, |ui| {
            let content_width = ui.available_width();
            let content_height = ui.available_height();
            ui.set_width(content_width);
            ui.set_height(content_height);

            ui.horizontal(|ui| {
                ui.label(RichText::new(self.t("ФАЙЛЫ", "FILES")).strong().size(12.0));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("{}", self.files.len()))
                            .size(12.0)
                            .color(MUTED),
                    );
                });
            });
            ui.add_space(6.0);

            let selection_enabled =
                !self.busy() && !self.candidates_busy && self.candidates_rx.is_none();
            let all_marked = !self.files.is_empty()
                && self
                    .files
                    .iter()
                    .all(|path| self.file_marked.contains(path));
            let marked_count = self.file_marked.len();
            ui.horizontal(|ui| {
                let select_text = if all_marked {
                    self.t("Снять выбор", "Clear selection")
                } else {
                    self.t("Выбрать все", "Select all")
                };
                if ui
                    .add_enabled(
                        selection_enabled && !self.files.is_empty(),
                        widgets::secondary_button(select_text),
                    )
                    .clicked()
                {
                    if all_marked {
                        self.clear_file_marks();
                    } else {
                        self.mark_all_files();
                    }
                }
                ui.label(
                    RichText::new(format!(
                        "{}: {}",
                        self.t("Выбрано", "Selected"),
                        marked_count
                    ))
                    .size(11.0)
                    .color(if marked_count > 0 { TEXT } else { MUTED }),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(self.t("Ctrl+клик", "Ctrl+click"))
                            .size(10.0)
                            .color(MUTED),
                    );
                });
            });
            ui.add_space(4.0);

            let size_width = 66.0;
            ui.horizontal(|ui| {
                ui.label(RichText::new(self.t("ИМЯ", "NAME")).size(10.0).color(MUTED));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(self.t("РАЗМЕР", "SIZE"))
                            .size(10.0)
                            .color(MUTED),
                    );
                });
            });
            ui.separator();

            if self.files.is_empty() {
                ui.add_space(24.0);
                ui.with_layout(Layout::top_down(Align::Center), |ui| {
                    widgets::draw_icon(ui, Icon::Library, MUTED, 30.0);
                    ui.label(
                        RichText::new(self.t(
                            "В папке пока нет аудиофайлов",
                            "No audio files in this folder yet",
                        ))
                        .color(MUTED),
                    );
                    ui.label(
                        RichText::new(self.t(
                            "Добавьте m4a или mp3 и обновите список.",
                            "Add m4a or mp3 files, then refresh the list.",
                        ))
                        .small()
                        .color(MUTED),
                    );
                });
                return;
            }

            let row_height = 28.0;
            let list_height = (content_height - 106.0).max(120.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .max_height(list_height)
                .show_rows(ui, row_height, self.files.len(), |ui, rows| {
                    for index in rows {
                        let name = self.files[index]
                            .file_stem()
                            .map(|stem| stem.to_string_lossy().to_string())
                            .unwrap_or_else(|| file_name(&self.files[index]));
                        let size = file_size(&self.files[index]);
                        let marked = self.file_marked.contains(&self.files[index]);
                        let selected = self.file_selected == Some(index);
                        let row_width = ui.available_width().max(1.0);
                        let name_chars = ((row_width - size_width - 30.0) / 7.0).max(8.0) as usize;
                        let response = ui.add_sized(
                            [row_width, row_height],
                            egui::Button::new("")
                                .min_size(egui::vec2(row_width, row_height))
                                .fill(if marked {
                                    ACCENT_SOFT
                                } else if selected {
                                    CARD_ALT
                                } else {
                                    Color32::TRANSPARENT
                                })
                                .stroke(if marked {
                                    Stroke::new(1.0_f32, ACCENT)
                                } else {
                                    Stroke::NONE
                                }),
                        );
                        let text_color = TEXT;
                        ui.painter().text(
                            response.rect.left_center() + egui::vec2(8.0, 0.0),
                            Align2::LEFT_CENTER,
                            elide(&name, name_chars),
                            FontId::proportional(13.0),
                            text_color,
                        );
                        ui.painter().text(
                            response.rect.right_center() - egui::vec2(8.0, 0.0),
                            Align2::RIGHT_CENTER,
                            size,
                            FontId::proportional(11.0),
                            MUTED,
                        );
                        if response.clicked() && selection_enabled {
                            let additive = ui
                                .input(|input| input.modifiers.ctrl || input.modifiers.shift);
                            self.toggle_file_mark(index, additive);
                        }
                    }
                });
            let _ = (width, _height);
        });
    }

    fn library_selected_panel(&mut self, ui: &mut Ui, width: f32, height: f32) {
        widgets::card_frame().show(ui, |ui| {
            let content_width = ui.available_width();
            let content_height = ui.available_height();
            ui.set_width(content_width);
            ui.set_height(content_height);

            egui::ScrollArea::vertical()
                .id_salt("selected_track_scroll")
                .auto_shrink([false, false])
                .max_height((content_height - 8.0).max(160.0))
                .show(ui, |ui| {
                    let selected_path = self.selected_file_path();
                    let blocked =
                        self.busy() || self.candidates_busy || self.candidates_rx.is_some();

                    if let Some(path) = selected_path.as_ref() {
                        let full_path = path.display().to_string();
                        let texture = self.cover_texture.clone();
                        ui.horizontal_top(|ui| {
                            let thumb = 64.0;
                            let text_width = (ui.available_width() - thumb - 12.0).max(120.0);
                            ui.allocate_ui_with_layout(
                                egui::vec2(text_width, thumb),
                                Layout::top_down(Align::Min),
                                |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(file_name(path))
                                                .strong()
                                                .size(15.0)
                                                .color(TEXT),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(&full_path);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(elide(&full_path, 54))
                                                .small()
                                                .color(MUTED),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(&full_path);
                                },
                            );
                            egui::Frame::new()
                                .fill(CARD_ALT)
                                .stroke(Stroke::new(1.0_f32, BORDER))
                                .corner_radius(CornerRadius::same(7))
                                .inner_margin(Margin::same(2))
                                .show(ui, |ui| {
                                    if let Some(texture) = &texture {
                                        ui.add_sized(
                                            [thumb - 4.0, thumb - 4.0],
                                            egui::Image::from_texture(texture).fit_to_exact_size(
                                                egui::vec2(thumb - 4.0, thumb - 4.0),
                                            ),
                                        );
                                    } else {
                                        ui.add_sized(
                                            [thumb - 4.0, thumb - 4.0],
                                            egui::Button::new(
                                                RichText::new('♪').size(18.0).color(MUTED),
                                            )
                                            .fill(Color32::TRANSPARENT)
                                            .stroke(Stroke::NONE),
                                        );
                                    }
                                });
                        });
                        ui.add_space(10.0);

                        let gap = 10.0;
                        let half = ((ui.available_width() - gap) / 2.0).max(90.0);
                        let field = half - 6.0;

                        labeled_field(
                            ui,
                            self.labels.field_title,
                            &mut self.local_title,
                            f32::INFINITY,
                            !blocked,
                        );
                        ui.add_space(4.0);
                        ui.horizontal_top(|ui| {
                            ui.vertical(|ui| {
                                ui.set_width(half);
                                labeled_field(
                                    ui,
                                    self.labels.field_artist,
                                    &mut self.local_artist,
                                    field,
                                    !blocked,
                                );
                            });
                            ui.add_space(gap);
                            ui.vertical(|ui| {
                                ui.set_width(half);
                                labeled_field(
                                    ui,
                                    self.labels.field_album,
                                    &mut self.local_album,
                                    field,
                                    !blocked,
                                );
                            });
                        });
                        ui.add_space(4.0);
                        ui.horizontal_top(|ui| {
                            ui.vertical(|ui| {
                                ui.set_width(half);
                                labeled_field(
                                    ui,
                                    self.labels.field_genre,
                                    &mut self.local_genre,
                                    field,
                                    !blocked,
                                );
                            });
                            ui.add_space(gap);
                            ui.vertical(|ui| {
                                ui.set_width(half);
                                labeled_field(
                                    ui,
                                    self.labels.library_year,
                                    &mut self.local_year,
                                    80.0,
                                    !blocked,
                                );
                            });
                        });
                        ui.add_space(9.0);
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(
                                    !blocked,
                                    widgets::primary_button(self.t("Сохранить теги", "Save tags")),
                                )
                                .clicked()
                            {
                                self.save_local_tags();
                            }
                            if ui
                                .add_enabled(
                                    !blocked,
                                    widgets::secondary_button(self.t("Найти теги", "Find tags")),
                                )
                                .clicked()
                            {
                                self.start_candidates();
                            }
                        });
                        ui.add_space(9.0);
                        ui.separator();
                        ui.add_space(8.0);
                        self.library_cover_section(ui);
                    } else {
                        ui.add_space(12.0);
                        ui.with_layout(Layout::top_down(Align::Center), |ui| {
                            widgets::draw_icon(ui, Icon::Music, MUTED, 34.0);
                            ui.label(RichText::new(self.labels.no_selection).color(MUTED));
                        });
                        ui.add_space(8.0);
                        self.library_cover_section(ui);
                    }

                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(self.t("КАНДИДАТЫ", "CANDIDATES"))
                                .strong()
                                .size(12.0),
                        );
                        ui.label(
                            RichText::new(format!("· {}", self.candidates.len()))
                                .size(12.0)
                                .color(MUTED),
                        );
                    });

                    if self.candidates_busy || self.candidates_rx.is_some() {
                        ui.label(RichText::new(self.labels.busy).color(MUTED));
                    } else if self.candidates.is_empty() {
                        ui.add(
                            egui::Label::new(
                                RichText::new(self.labels.candidates_empty)
                                    .small()
                                    .color(MUTED),
                            )
                            .wrap(),
                        );
                    } else {
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .max_height(104.0)
                            .show(ui, |ui| {
                                for index in 0..self.candidates.len() {
                                    let line = self.candidates[index].line();
                                    let selected = self.candidate_selected == Some(index);
                                    if ui.selectable_label(selected, line).clicked() {
                                        self.candidate_selected = Some(index);
                                    }
                                }
                            });
                    }

                    let can_apply = !blocked
                        && selected_path.is_some()
                        && self
                            .candidate_selected
                            .is_some_and(|index| self.candidates.get(index).is_some());
                    if !self.candidates.is_empty()
                        && ui
                            .add_enabled(
                                can_apply,
                                widgets::secondary_button(
                                    self.t("Применить кандидата", "Apply candidate"),
                                ),
                            )
                            .clicked()
                    {
                        self.apply_selected_candidate();
                    }
                });

            let _ = (width, height);
        });
    }

    fn library_cover_section(&mut self, ui: &mut Ui) {
        let blocked = self.busy() || self.candidates_busy || self.candidates_rx.is_some();
        ui.horizontal(|ui| {
            widgets::draw_icon(ui, Icon::Cover, MUTED, 13.0);
            ui.label(
                RichText::new(self.t("ОБЛОЖКА", "COVER ART"))
                    .strong()
                    .size(12.0),
            )
            .on_hover_text(self.labels.covers_hint);
            ui.add_space(6.0);
            let mut cover_size = self.cfg.cover_size();
            ui.add_enabled_ui(!blocked, |ui| {
                let _ = egui::ComboBox::from_id_salt("library_cover_size")
                    .width(120.0)
                    .selected_text(format!("{cover_size} px"))
                    .show_ui(ui, |ui| {
                        for size in settings::COVER_SIZES {
                            ui.selectable_value(&mut cover_size, size, format!("{size} px"));
                        }
                    });
            });
            if cover_size != self.cfg.cover_size() {
                self.cfg.cover_size = cover_size;
                self.save_settings();
            }
            ui.add_space(4.0);
            if ui
                .add_enabled(
                    !blocked && !self.files.is_empty(),
                    widgets::secondary_button(self.labels.fix_covers),
                )
                .clicked()
            {
                self.start_cover_fix();
            }
            let enrich = ui.add_enabled(
                !blocked && !self.files.is_empty(),
                widgets::primary_button(self.t("Обогатить", "Enrich")),
            );
            if enrich.clicked() {
                self.start_enrich();
            }
            enrich.on_hover_text(self.labels.enrich);
        });
    }

    fn library_rename_card(&mut self, ui: &mut Ui, width: f32) {
        let blocked = self.busy() || self.candidates_busy || self.candidates_rx.is_some();
        widgets::card_frame().show(ui, |ui| {
            let content_width = ui.available_width();
            ui.set_width(content_width);
            widgets::section_title(ui, Icon::Rename, self.labels.rename_template);
            ui.add_space(6.0);

            let placeholders = rename::PLACEHOLDERS
                .iter()
                .map(|name| format!("{{{name}}}"))
                .collect::<Vec<_>>()
                .join(", ");
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.cfg.rename_template)
                    .desired_width(f32::INFINITY)
                    .hint_text(placeholders),
            );
            if response.changed() {
                self.rename_plan = None;
                if let Err(error) = self.cfg.save(&self.app_dir) {
                    self.status = error.to_string();
                }
            }

            ui.add_space(7.0);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        !blocked && !self.files.is_empty(),
                        widgets::secondary_button(self.t("Предпросмотр", "Preview")),
                    )
                    .clicked()
                {
                    self.save_settings();
                    let plan = rename::plan(&self.files, &self.cfg.rename_template);
                    self.status = format!(
                        "{}: {} · {}: {} · {}: {}",
                        self.t("к переименованию", "to rename"),
                        plan.items.len(),
                        self.t("без изменений", "unchanged"),
                        plan.unchanged.len(),
                        self.t("пропущено", "skipped"),
                        plan.skipped.len()
                    );
                    self.rename_plan = Some(plan);
                }
                let can_apply = !blocked
                    && self
                        .rename_plan
                        .as_ref()
                        .is_some_and(|plan| !plan.items.is_empty());
                if ui
                    .add_enabled(
                        can_apply,
                        widgets::primary_button(self.t("Применить", "Apply")),
                    )
                    .clicked()
                {
                    self.start_rename_apply();
                }
            });

            if let Some(plan) = &self.rename_plan {
                ui.label(
                    RichText::new(format!(
                        "{}: {} · {}: {} · {}: {}",
                        self.t("к переименованию", "to rename"),
                        plan.items.len(),
                        self.t("без изменений", "unchanged"),
                        plan.unchanged.len(),
                        self.t("пропущено", "skipped"),
                        plan.skipped.len()
                    ))
                    .small()
                    .color(MUTED),
                );
                for item in plan.items.iter().take(2) {
                    ui.label(
                        RichText::new(format!(
                            "{} → {}",
                            file_name(&item.from),
                            file_name(&item.to)
                        ))
                        .small()
                        .color(TEXT),
                    );
                }
                if plan.items.len() > 2 {
                    ui.label(
                        RichText::new(format!(
                            "… {} {}",
                            plan.items.len() - 2,
                            self.t("ещё", "more")
                        ))
                        .small()
                        .color(MUTED),
                    );
                }
            }
            ui.add(
                egui::Label::new(RichText::new(self.labels.rename_hint).small().color(MUTED))
                    .wrap(),
            );
            let _ = width;
        });
    }

    fn library_gain_card(&mut self, ui: &mut Ui, width: f32) {
        let blocked = self.busy() || self.candidates_busy || self.candidates_rx.is_some();
        widgets::card_frame().show(ui, |ui| {
            let content_width = ui.available_width();
            ui.set_width(content_width);
            widgets::section_title(ui, Icon::Gain, self.t("Громкость", "Loudness"));
            ui.add_space(6.0);

            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(self.labels.gain_target)
                        .size(12.0)
                        .color(MUTED),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let target = self.cfg.gain_target;
                    let response = ui.add_sized(
                        [116.0, 30.0],
                        egui::DragValue::new(&mut self.cfg.gain_target)
                            .range(-40.0..=-5.0)
                            .speed(0.5)
                            .fixed_decimals(1)
                            .suffix(" LUFS"),
                    );
                    if response.changed()
                        && target != self.cfg.gain_target
                        && let Err(error) = self.cfg.save(&self.app_dir)
                    {
                        self.status = error.to_string();
                    }
                });
            });

            ui.add_space(7.0);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        !blocked && !self.files.is_empty(),
                        widgets::secondary_button(self.t("Проверить", "Check")),
                    )
                    .clicked()
                {
                    self.start_gain(gain::GainMode::Check);
                }
                if ui
                    .add_enabled(
                        !blocked && !self.files.is_empty(),
                        widgets::primary_button(self.t("Нормализовать", "Normalise")),
                    )
                    .clicked()
                {
                    self.start_gain(gain::GainMode::Normalize);
                }
            });
            ui.add(
                egui::Label::new(RichText::new(self.labels.gain_hint).small().color(MUTED)).wrap(),
            );
            let _ = width;
        });
    }

    fn apply_selected_candidate(&mut self) {
        let Some(path) = self.selected_file_path() else {
            return;
        };
        let Some(candidate) = self
            .candidate_selected
            .and_then(|index| self.candidates.get(index))
            .cloned()
        else {
            return;
        };
        let size = self.cfg.cover_size();
        self.job = Some(Job::work(move |tx| {
            match retag::apply_candidate(&path, &candidate, size) {
                Ok(message) => {
                    let _ = tx.send(Event::Line(message));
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

    fn start_cover_fix(&mut self) {
        if self.busy() {
            return;
        }
        let dir = self.cfg.music_dir(&self.app_dir);
        let size = self.cfg.cover_size();
        self.job = Some(covers::fix_job(dir, size, self.lang, None));
        self.status = self.labels.busy.to_string();
    }

    fn start_enrich(&mut self) {
        if self.busy() {
            return;
        }
        let dir = self.cfg.music_dir(&self.app_dir);
        let size = self.cfg.cover_size();
        let keys = self.cfg.meta_keys();
        self.job = Some(retag::enrich_job(dir, size, keys, self.lang, None));
        self.status = self.labels.busy.to_string();
    }

    fn start_rename_apply(&mut self) {
        let Some(plan) = self.rename_plan.clone() else {
            return;
        };
        if plan.items.is_empty() {
            return;
        }
        self.save_settings();
        let ru = self.lang.is_ru();
        self.job = Some(Job::work(move |tx| {
            let (done, errors) = rename::apply(&plan);
            let code = if errors.is_empty() { 0 } else { 1 };
            let summary = if ru {
                format!("Переименовано: {done}, ошибок: {}", errors.len())
            } else {
                format!("Renamed: {done}, errors: {}", errors.len())
            };
            let _ = tx.send(Event::Line(summary));
            for error in errors {
                let _ = tx.send(Event::Line(error));
            }
            code
        }));
        self.status = self.labels.busy.to_string();
    }

    fn start_gain(&mut self, mode: gain::GainMode) {
        if self.busy() {
            return;
        }
        let dir = self.cfg.music_dir(&self.app_dir);
        let target = self.cfg.gain_target();
        self.job = Some(gain::gain_job(dir, target, mode, self.lang));
        self.status = self.labels.busy.to_string();
    }
}
