use eframe::egui::{self, RichText, Ui};

use super::widgets::{Icon, MUTED, card_frame, primary_button, secondary_button, section_title};

impl super::App {
    pub(super) fn settings_tab(&mut self, ui: &mut egui::Ui) {
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            self.settings_actions_card(ui);
            ui.add_space(8.0);
            let scroll_height = ui.available_height().max(120.0);
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .max_height(scroll_height)
                .show(ui, |ui| {
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.label(
                            RichText::new(self.t("Настройки", "Settings"))
                                .strong()
                                .size(26.0),
                        );
                        ui.label(
                            RichText::new(self.t(
                                "Настройте библиотеку, качество загрузки и подключения к сервисам.",
                                "Configure your library, download quality and service connections.",
                            ))
                            .size(13.0)
                            .color(MUTED),
                        );
                        ui.add_space(6.0);

                        self.settings_music_card(ui);
                        ui.add_space(6.0);

                        if ui.available_width() >= 620.0 {
                            ui.columns(2, |columns| {
                                self.settings_format_card(&mut columns[0]);
                                self.settings_general_card(&mut columns[1]);
                            });
                        } else {
                            self.settings_format_card(ui);
                            ui.add_space(6.0);
                            self.settings_general_card(ui);
                        }

                        ui.add_space(6.0);
                        self.settings_integrations_card(ui);
                    });
                });
        });
    }

    fn settings_music_card(&mut self, ui: &mut Ui) {
        card_frame().show(ui, |ui| {
            section_title(ui, Icon::Music, self.t("Медиатека", "Music Library"));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add_sized(
                    [146.0, 26.0],
                    egui::Label::new(self.t("Папка музыки", "Music folder")),
                );
                let field_width = (ui.available_width() - 8.0).max(120.0);
                let default_dir = self.app_dir.join("music");
                let response = ui.add_sized(
                    [field_width, 26.0],
                    egui::TextEdit::singleline(&mut self.cfg.music_dir)
                        .hint_text(default_dir.display().to_string()),
                );
                if response.changed() {
                    self.files_loaded = false;
                    self.file_selected = None;
                }
            });
        });
    }

    fn settings_format_card(&mut self, ui: &mut Ui) {
        card_frame().show(ui, |ui| {
            ui.set_min_height(110.0);
            section_title(
                ui,
                Icon::Format,
                self.t("Формат и качество", "Format & Quality"),
            );
            ui.add_space(6.0);

            let ru = self.lang.is_ru();
            let current_preset = self.cfg.audio_preset.clone();
            let selected_preset = crate::settings::preset_label(&current_preset, ru);
            ui.horizontal(|ui| {
                ui.add_sized(
                    [146.0, 26.0],
                    egui::Label::new(self.t("Аудиоформат", "Audio format")),
                );
                let field_width = (ui.available_width() - 8.0).max(120.0);
                egui::ComboBox::from_id_salt("settings_audio_preset")
                    .selected_text(selected_preset)
                    .width(field_width)
                    .show_ui(ui, |ui| {
                        for preset in crate::settings::AUDIO_PRESETS {
                            if ui
                                .selectable_label(
                                    self.cfg.audio_preset == preset,
                                    crate::settings::preset_label(preset, ru),
                                )
                                .clicked()
                            {
                                self.cfg.audio_preset = preset.to_string();
                            }
                        }
                    });
            });

            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.label(self.t("Размер обложки", "Cover size"));
                ui.horizontal(|ui| {
                    for size in crate::settings::COVER_SIZES {
                        ui.selectable_value(&mut self.cfg.cover_size, size, format!("{size} px"));
                    }
                });
            });
            ui.add_space(6.0);
            ui.add(egui::Label::new(
                RichText::new(self.t(
                    "MP3 и форматы 192/256 кбит/с перекодируются через ffmpeg.",
                    "MP3 and 192/256 kbps formats are converted with ffmpeg.",
                ))
                .size(12.0)
                .color(MUTED),
            ));
        });
    }

    fn settings_general_card(&mut self, ui: &mut Ui) {
        card_frame().show(ui, |ui| {
            ui.set_min_height(110.0);
            section_title(ui, Icon::General, self.t("Основные", "General"));
            ui.add_space(6.0);

            let previous_language = self.cfg.language.clone();
            let current_language = previous_language.trim().to_ascii_lowercase();
            let selected_language = match current_language.as_str() {
                "ru" => "Русский",
                "en" => "English",
                _ => self.t("Авто", "Auto"),
            };
            let auto_label = self.t("Авто", "Auto");
            ui.horizontal(|ui| {
                ui.add_sized(
                    [146.0, 26.0],
                    egui::Label::new(self.t("Язык интерфейса", "Interface language")),
                );
                let field_width = (ui.available_width() - 8.0).max(120.0);
                egui::ComboBox::from_id_salt("settings_language")
                    .selected_text(selected_language)
                    .width(field_width)
                    .show_ui(ui, |ui| {
                        for (value, label) in
                            [("auto", auto_label), ("en", "English"), ("ru", "Русский")]
                        {
                            if ui
                                .selectable_label(current_language == value, label)
                                .clicked()
                            {
                                self.cfg.language = value.to_string();
                            }
                        }
                    });
            });

            if self.cfg.language != previous_language {
                self.lang = crate::i18n::Lang::from_setting(&self.cfg.language);
                crate::i18n::set_current(self.lang);
                self.labels = crate::i18n::labels(self.lang);
            }

            ui.add_space(10.0);
            ui.add(egui::Label::new(
                RichText::new(self.t(
                    "Язык меняется сразу. Нажмите «Сохранить», чтобы записать его в config.json.",
                    "The language changes immediately. Choose “Save” to write it to config.json.",
                ))
                .size(12.0)
                .color(MUTED),
            ));
            ui.add_space(6.0);
            ui.label(
                RichText::new(format!(
                    "Music Tools {} · {}",
                    env!("CARGO_PKG_VERSION"),
                    self.t("портативная версия", "portable build")
                ))
                .size(11.0)
                .color(MUTED),
            );
        });
    }

    fn settings_integrations_card(&mut self, ui: &mut Ui) {
        card_frame().show(ui, |ui| {
            section_title(ui, Icon::Integrations, self.t("Интеграции", "Integrations"));
            ui.add_space(6.0);

            ui.horizontal(|ui| {
                ui.add_sized([146.0, 26.0], egui::Label::new("Spotify Client ID"));
                let field_width = (ui.available_width() - 8.0).max(120.0);
                ui.add_sized(
                    [field_width, 26.0],
                    egui::TextEdit::singleline(&mut self.cfg.spotify_client_id),
                );
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add_sized([146.0, 26.0], egui::Label::new("Spotify Client Secret"));
                let field_width = (ui.available_width() - 8.0).max(120.0);
                ui.add_sized(
                    [field_width, 26.0],
                    egui::TextEdit::singleline(&mut self.cfg.spotify_client_secret).password(true),
                );
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add_sized([146.0, 26.0], egui::Label::new("Last.fm API key"));
                let field_width = (ui.available_width() - 8.0).max(120.0);
                ui.add_sized(
                    [field_width, 26.0],
                    egui::TextEdit::singleline(&mut self.cfg.lastfm_api_key).password(true),
                );
            });
            ui.add_space(6.0);
            ui.add(egui::Label::new(
                RichText::new(self.t(
                    "Ключи необязательны: без Spotify и Last.fm работают MusicBrainz и Deezer.",
                    "Keys are optional: MusicBrainz and Deezer work without Spotify and Last.fm.",
                ))
                .size(12.0)
                .color(MUTED),
            ));
        });
    }

    fn settings_actions_card(&mut self, ui: &mut Ui) {
        let width = ui.available_width();
        card_frame().show(ui, |ui| {
            ui.set_min_width(width - 28.0);
            ui.horizontal(|ui| {
                if ui
                    .add_sized([132.0, 38.0], primary_button(self.t("Сохранить", "Save")))
                    .clicked()
                {
                    self.save_settings();
                }
                ui.add_space(6.0);
                let can_update = !self.busy();
                if ui
                    .add_enabled(
                        can_update,
                        secondary_button(self.t("Обновить инструменты", "Update tools")),
                    )
                    .clicked()
                {
                    self.start_tool_updates();
                }
            });
            ui.add_space(6.0);
            let config_path = self.app_dir.join("config.json").display().to_string();
            let config_text = format!(
                "{}: {config_path}",
                self.t("Файл настроек", "Settings file")
            );
            ui.add(
                egui::Label::new(
                    RichText::new(&config_text)
                        .monospace()
                        .size(11.0)
                        .color(MUTED),
                )
                .truncate(),
            )
            .on_hover_text(&config_path);
        });
    }
}
