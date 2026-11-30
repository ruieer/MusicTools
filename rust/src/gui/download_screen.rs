use eframe::egui::{self, Color32, Margin, RichText};

use super::widgets::{
    ACCENT, BORDER, CARD_ALT, DANGER, Icon, MUTED, SUCCESS, TEXT, WARNING, card_frame,
    primary_button, secondary_button, section_title,
};
use crate::job::Job;
use crate::settings::COVER_SIZES;

fn stat_card(ui: &mut egui::Ui, value: usize, label: &str, color: Color32) {
    card_frame()
        .fill(CARD_ALT)
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.label(
                RichText::new(value.to_string())
                    .strong()
                    .size(24.0)
                    .color(color),
            );
            ui.label(RichText::new(label).size(12.0).color(MUTED));
        });
}

impl super::App {
    pub(super) fn download_tab(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.label(
                    RichText::new(self.labels.download)
                        .strong()
                        .size(26.0)
                        .color(TEXT),
                );
                ui.add_space(4.0);

                card_frame().show(ui, |ui| {
                    section_title(ui, Icon::Link, self.labels.links);
                    ui.add_space(2.0);
                    ui.label(RichText::new(self.labels.links_hint).small().color(MUTED));
                    ui.add_space(6.0);
                    let links_hint = self.t(
                        "https://www.youtube.com/watch?v=...\nhttps://soundcloud.com/...",
                        "https://www.youtube.com/watch?v=...\nhttps://soundcloud.com/...",
                    );
                    ui.add(
                        egui::TextEdit::multiline(&mut self.links)
                            .desired_width(f32::INFINITY)
                            .desired_rows(7)
                            .hint_text(links_hint),
                    );
                    ui.add_space(10.0);

                    let busy = self.busy();
                    let can_stop = self.job.as_ref().is_some_and(Job::has_child);
                    let (mut codec, mut bitrate) = self.cfg.preset();
                    let mut cover_size = self.cfg.cover_size();

                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new(self.t("Формат", "Format"))
                                    .small()
                                    .color(MUTED),
                            );
                            ui.add_enabled_ui(!busy, |ui| {
                                egui::ComboBox::from_id_salt("download_codec")
                                    .width(110.0)
                                    .selected_text(codec.to_uppercase())
                                    .show_ui(ui, |ui| {
                                        for option in ["m4a", "mp3"] {
                                            ui.selectable_value(
                                                &mut codec,
                                                option,
                                                option.to_uppercase(),
                                            );
                                        }
                                    });
                            });
                        });
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new(self.t("Битрейт", "Bitrate"))
                                    .small()
                                    .color(MUTED),
                            );
                            ui.add_enabled_ui(!busy, |ui| {
                                egui::ComboBox::from_id_salt("download_bitrate")
                                    .width(140.0)
                                    .selected_text(format!(
                                        "{bitrate} {}",
                                        self.t("кбит/с", "kbps")
                                    ))
                                    .show_ui(ui, |ui| {
                                        for option in ["128", "192", "256"] {
                                            ui.selectable_value(
                                                &mut bitrate,
                                                option,
                                                format!("{option} {}", self.t("кбит/с", "kbps")),
                                            );
                                        }
                                    });
                            });
                        });
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new(self.t("Размер обложки", "Cover size"))
                                    .small()
                                    .color(MUTED),
                            );
                            ui.add_enabled_ui(!busy, |ui| {
                                egui::ComboBox::from_id_salt("download_cover_size")
                                    .width(130.0)
                                    .selected_text(format!("{cover_size} px"))
                                    .show_ui(ui, |ui| {
                                        for size in COVER_SIZES {
                                            ui.selectable_value(
                                                &mut cover_size,
                                                size,
                                                format!("{size} px"),
                                            );
                                        }
                                    });
                            });
                        });

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let stop = ui.add_enabled(
                                can_stop,
                                secondary_button(self.labels.stop)
                                    .min_size(egui::vec2(100.0, 34.0)),
                            );
                            if stop.clicked() {
                                if let Some(job) = &self.job {
                                    job.cancel();
                                }
                                self.status = self.labels.stopping.to_string();
                            }

                            let download = ui.add_enabled(
                                !busy,
                                primary_button(self.labels.start_download)
                                    .min_size(egui::vec2(112.0, 34.0)),
                            );
                            if download.clicked() {
                                self.start_download();
                            }
                        });
                    });

                    let preset = format!("{codec}_{bitrate}");
                    if self.cfg.audio_preset != preset || self.cfg.cover_size != cover_size {
                        self.cfg.audio_preset = preset;
                        self.cfg.cover_size = cover_size;
                        self.save_settings();
                    }
                });

                ui.add_space(2.0);
                let progress_width = ui.available_width();
                card_frame().show(ui, |ui| {
                    ui.set_min_width(progress_width - 28.0);
                    ui.set_min_height(64.0);
                    section_title(ui, Icon::Progress, self.t("Прогресс", "Progress"));
                    ui.add_space(10.0);

                    let fraction = if self.download_total > 0 {
                        (self.download_done as f32 / self.download_total as f32).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    ui.horizontal(|ui| {
                        let bar_width = ui.available_width() - 90.0;
                        ui.add(
                            egui::ProgressBar::new(fraction)
                                .fill(if fraction > 0.0 { ACCENT } else { BORDER })
                                .desired_width(bar_width.max(120.0))
                                .desired_height(10.0)
                                .corner_radius(5),
                        );
                        if self.download_total > 0 {
                            ui.label(
                                RichText::new(format!(
                                    "{} / {}",
                                    self.download_done, self.download_total
                                ))
                                .monospace()
                                .color(MUTED),
                            );
                        }
                    });
                    ui.add_space(8.0);

                    let busy = self.busy();
                    let status = if self.status.is_empty() {
                        if busy {
                            self.labels.busy
                        } else {
                            self.t("Готово к работе", "Ready to work")
                        }
                    } else {
                        self.status.as_str()
                    };
                    ui.horizontal(|ui| {
                        if busy && self.download_total == 0 {
                            ui.spinner();
                        }
                        ui.add(
                            egui::Label::new(RichText::new(status).color(if busy {
                                WARNING
                            } else {
                                MUTED
                            }))
                            .wrap(),
                        );
                    });
                });

                ui.add_space(2.0);
                ui.columns(3, |ui| {
                    stat_card(
                        &mut ui[0],
                        self.download_done,
                        self.t("Скачано", "Downloaded"),
                        SUCCESS,
                    );
                    stat_card(
                        &mut ui[1],
                        self.download_skipped,
                        self.t("Пропущено", "Skipped"),
                        WARNING,
                    );
                    stat_card(
                        &mut ui[2],
                        self.download_errors,
                        self.t("Ошибки", "Errors"),
                        DANGER,
                    );
                });

                ui.add_space(2.0);
                let workflows_width = ui.available_width();
                card_frame()
                    .inner_margin(Margin::symmetric(14, 8))
                    .show(ui, |ui| {
                        ui.set_min_width(workflows_width - 28.0);
                        egui::CollapsingHeader::new(
                            RichText::new(self.labels.workflows).strong().size(15.0),
                        )
                        .default_open(false)
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(self.labels.workflows_hint)
                                        .small()
                                        .color(MUTED),
                                )
                                .wrap(),
                            );
                            ui.add_space(6.0);
                            let busy = self.busy();
                            ui.horizontal_wrapped(|ui| {
                                if ui
                                    .add_enabled(!busy, secondary_button(self.labels.download_list))
                                    .clicked()
                                {
                                    let job = crate::workflows::download_list_job(
                                        &self.app_dir,
                                        &self.cfg,
                                        self.lang,
                                    );
                                    self.job = Some(job);
                                    self.status = self.labels.busy.to_string();
                                }
                                if ui
                                    .add_enabled(!busy, secondary_button(self.labels.manual_fix))
                                    .clicked()
                                {
                                    let dir = self.cfg.music_dir(&self.app_dir);
                                    let job = crate::workflows::manual_fix_job(&dir, self.lang);
                                    self.job = Some(job);
                                    self.status = self.labels.busy.to_string();
                                }
                                if ui
                                    .add_enabled(!busy, secondary_button(self.labels.replace_live))
                                    .clicked()
                                {
                                    let dir = self.cfg.music_dir(&self.app_dir);
                                    let job = crate::workflows::replace_live_job(&dir, self.lang);
                                    self.job = Some(job);
                                    self.status = self.labels.busy.to_string();
                                }
                            });
                        });
                    });
            });
    }
}
