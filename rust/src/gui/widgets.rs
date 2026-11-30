use eframe::egui::{
    self, Color32, CornerRadius, Frame, Margin, Rect, RichText, Sense, Stroke, Ui, Vec2,
};

pub(super) const BG: Color32 = Color32::from_rgb(16, 18, 23);
pub(super) const SIDEBAR: Color32 = Color32::from_rgb(12, 14, 19);
pub(super) const CARD: Color32 = Color32::from_rgb(24, 27, 34);
pub(super) const CARD_ALT: Color32 = Color32::from_rgb(20, 23, 29);
pub(super) const BORDER: Color32 = Color32::from_rgb(42, 47, 58);
pub(super) const ACCENT: Color32 = Color32::from_rgb(59, 130, 246);
pub(super) const ACCENT_SOFT: Color32 = Color32::from_rgb(30, 58, 95);
pub(super) const TEXT: Color32 = Color32::from_rgb(232, 235, 241);
pub(super) const MUTED: Color32 = Color32::from_rgb(139, 147, 161);
pub(super) const SUCCESS: Color32 = Color32::from_rgb(74, 222, 128);
pub(super) const WARNING: Color32 = Color32::from_rgb(251, 191, 36);
pub(super) const DANGER: Color32 = Color32::from_rgb(239, 68, 68);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Icon {
    Home,
    Download,
    Library,
    Ipod,
    IpodLibrary,
    Settings,
    Music,
    Folder,
    File,
    Link,
    Progress,
    Cover,
    Rename,
    Gain,
    Status,
    Quick,
    Format,
    General,
    Integrations,
}

pub(super) fn card_frame() -> Frame {
    Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(14))
}

pub(super) fn primary_button(text: impl Into<egui::WidgetText>) -> egui::Button<'static> {
    egui::Button::new(text)
        .fill(ACCENT)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(7))
}

pub(super) fn secondary_button(text: impl Into<egui::WidgetText>) -> egui::Button<'static> {
    egui::Button::new(text)
        .fill(CARD_ALT)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(CornerRadius::same(7))
}

pub(super) fn danger_button(text: impl Into<egui::WidgetText>) -> egui::Button<'static> {
    egui::Button::new(text)
        .fill(Color32::from_rgb(76, 28, 32))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(120, 45, 50)))
        .corner_radius(CornerRadius::same(7))
}

pub(super) fn draw_icon(ui: &mut Ui, icon: Icon, color: Color32, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    paint_icon(ui, icon, rect, color);
}

pub(super) fn icon_glyph(icon: Icon) -> &'static str {
    use egui_phosphor::regular as ph;
    match icon {
        Icon::Home => ph::HOUSE,
        Icon::Download => ph::DOWNLOAD_SIMPLE,
        Icon::Library => ph::MUSIC_NOTES,
        Icon::Ipod => ph::DEVICE_MOBILE,
        Icon::IpodLibrary => ph::LIST_DASHES,
        Icon::Settings => ph::GEAR,
        Icon::Music => ph::MUSIC_NOTE,
        Icon::Folder => ph::FOLDER_SIMPLE,
        Icon::File => ph::FILE_AUDIO,
        Icon::Link => ph::LINK,
        Icon::Progress => ph::CLOCK,
        Icon::Cover => ph::IMAGE,
        Icon::Rename => ph::PENCIL_SIMPLE,
        Icon::Gain => ph::WAVE_SINE,
        Icon::Status => ph::PULSE,
        Icon::Quick => ph::LIGHTNING,
        Icon::Format => ph::SLIDERS,
        Icon::General => ph::GLOBE,
        Icon::Integrations => ph::PLUG,
    }
}

pub(super) fn paint_icon(ui: &Ui, icon: Icon, rect: Rect, color: Color32) {
    let glyph = icon_glyph(icon);
    let size = (rect.height() * 0.96).max(8.0);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        glyph,
        egui::FontId::new(size, egui::FontFamily::Proportional),
        color,
    );
}

pub(super) fn section_title(ui: &mut Ui, icon: Icon, title: &str) {
    ui.horizontal(|ui| {
        draw_icon(ui, icon, ACCENT, 18.0);
        ui.add_space(6.0);
        ui.label(RichText::new(title).strong().size(15.0));
    });
}

pub(super) fn status_chip(ui: &mut Ui, ok: bool, text: &str) {
    let color = if ok { SUCCESS } else { DANGER };
    ui.horizontal(|ui| {
        let glyph = if ok {
            egui_phosphor::regular::CHECK_CIRCLE
        } else {
            egui_phosphor::regular::X_CIRCLE
        };
        ui.label(RichText::new(glyph).color(color).size(13.0));
        ui.label(RichText::new(text).color(color).size(12.0));
    });
}

pub(super) fn format_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 * 1024 {
        format!("{:.1} GB", bytes as f64 / 1024.0 / 1024.0 / 1024.0)
    } else if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / 1024.0 / 1024.0)
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

pub(super) fn format_gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1024.0 / 1024.0 / 1024.0)
}

/// Укорачивает длинный путь в середине, сохраняя начало и имя папки:
/// `C:\Users\…\MusicTools\music`.
pub(super) fn elide_middle(text: &str, max_chars: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars || max_chars < 14 {
        return text.to_string();
    }
    let keep = max_chars - 1;
    let head = keep * 2 / 5;
    let tail = keep - head;
    let mut short: String = chars[..head].iter().collect();
    short.push('…');
    short.extend(&chars[chars.len() - tail..]);
    short
}
