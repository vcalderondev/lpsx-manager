//! Native desktop visual tokens derived from the LPSX guidelines: navy-black canvas,
//! white type, one accent, glass surfaces, Outfit type and rounded controls.

use eframe::egui::{
    self, Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke,
    TextStyle, Vec2,
};
use std::sync::Arc;

pub const BG: Color32 = Color32::from_rgb(4, 6, 8);
pub const SURFACE: Color32 = Color32::from_rgb(10, 16, 26);
pub const SURFACE_2: Color32 = Color32::from_rgb(16, 25, 38);
pub const SURFACE_3: Color32 = Color32::from_rgb(24, 36, 53);
pub const LINE: Color32 = Color32::from_rgba_unmultiplied_const(255, 255, 255, 20);
pub const LINE_STRONG: Color32 = Color32::from_rgba_unmultiplied_const(255, 255, 255, 42);
pub const GLASS: Color32 = Color32::from_rgba_unmultiplied_const(255, 255, 255, 20);
pub const GLASS_HOVER: Color32 = Color32::from_rgba_unmultiplied_const(255, 255, 255, 32);
pub const GLASS_SELECTED: Color32 = Color32::from_rgba_unmultiplied_const(255, 255, 255, 44);
pub const GLASS_EDGE: Color32 = Color32::from_rgba_unmultiplied_const(255, 255, 255, 38);
pub const GLASS_EDGE_STRONG: Color32 = Color32::from_rgba_unmultiplied_const(255, 255, 255, 110);
pub const GLASS_CARD: Color32 = Color32::from_rgba_unmultiplied_const(13, 22, 36, 232);
pub const FOCUS: Color32 = Color32::WHITE;
pub const TEXT: Color32 = Color32::from_rgb(250, 250, 252);
pub const TEXT_2: Color32 = Color32::from_rgba_unmultiplied_const(235, 235, 240, 199);
pub const TEXT_3: Color32 = Color32::from_rgba_unmultiplied_const(235, 235, 240, 133);
pub const ACCENT: Color32 = Color32::from_rgb(59, 130, 246);
pub const DANGER: Color32 = Color32::from_rgb(255, 107, 107);
pub const WARNING: Color32 = Color32::from_rgb(255, 196, 0);
pub const OK: Color32 = Color32::from_rgb(74, 222, 128);

pub fn medium() -> FontFamily {
    FontFamily::Name(Arc::from("medium"))
}

pub fn semibold() -> FontFamily {
    FontFamily::Name(Arc::from("semibold"))
}

pub fn bold() -> FontFamily {
    FontFamily::Name(Arc::from("bold"))
}

pub fn apply(ctx: &Context) {
    ctx.set_theme(egui::ThemePreference::Dark);
    let mut fonts = FontDefinitions::default();
    let font_files: [(&str, &[u8]); 6] = [
        ("Outfit", include_bytes!("../assets/Outfit-Regular.ttf")),
        (
            "Outfit-Medium",
            include_bytes!("../assets/Outfit-Medium.ttf"),
        ),
        (
            "Outfit-SemiBold",
            include_bytes!("../assets/Outfit-SemiBold.ttf"),
        ),
        ("Outfit-Bold", include_bytes!("../assets/Outfit-Bold.ttf")),
        ("fa-solid", include_bytes!("../assets/fa-solid-900.ttf")),
        ("fa-brands", include_bytes!("../assets/fa-brands-400.ttf")),
    ];
    for (key, bytes) in font_files {
        fonts
            .font_data
            .insert(key.into(), FontData::from_static(bytes).into());
    }
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "Outfit".into());
    for (family, key) in [
        ("medium", "Outfit-Medium"),
        ("semibold", "Outfit-SemiBold"),
        ("bold", "Outfit-Bold"),
        ("fa-solid", "fa-solid"),
        ("fa-brands", "fa-brands"),
    ] {
        fonts
            .families
            .entry(FontFamily::Name(Arc::from(family)))
            .or_default()
            .insert(0, key.into());
    }
    ctx.set_fonts(fonts);

    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = SURFACE;
    visuals.extreme_bg_color = SURFACE_2;
    visuals.faint_bg_color = SURFACE;
    visuals.code_bg_color = SURFACE_3;
    visuals.hyperlink_color = ACCENT;
    visuals.window_stroke = Stroke::new(1.0, LINE);
    visuals.window_corner_radius = CornerRadius::same(18);
    visuals.menu_corner_radius = CornerRadius::same(12);
    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(59, 130, 246, 80);
    visuals.selection.stroke = Stroke::new(1.0, ACCENT);

    for widget in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        widget.corner_radius = CornerRadius::same(18);
        widget.expansion = 0.0;
    }
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(12);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_2);
    visuals.widgets.inactive.bg_fill = SURFACE_2;
    visuals.widgets.inactive.weak_bg_fill = SURFACE_2;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, LINE_STRONG);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.hovered.bg_fill = SURFACE_3;
    visuals.widgets.hovered.weak_bg_fill = SURFACE_3;
    visuals.widgets.hovered.bg_stroke =
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 64));
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.active.bg_fill = SURFACE_3;
    visuals.widgets.active.weak_bg_fill = SURFACE_3;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, LINE_STRONG);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, TEXT);
    ctx.set_visuals(visuals);

    ctx.style_mut(|style| {
        style.spacing.item_spacing = Vec2::new(12.0, 10.0);
        style.spacing.button_padding = Vec2::new(16.0, 9.0);
        style.spacing.interact_size = Vec2::new(40.0, 36.0);
        style.spacing.window_margin = egui::Margin::same(16);
        style.spacing.menu_margin = egui::Margin::same(8);
        style
            .text_styles
            .insert(TextStyle::Heading, FontId::new(32.0, semibold()));
        style
            .text_styles
            .insert(TextStyle::Body, FontId::new(16.0, FontFamily::Proportional));
        style
            .text_styles
            .insert(TextStyle::Button, FontId::new(15.0, medium()));
        style.text_styles.insert(
            TextStyle::Small,
            FontId::new(13.0, FontFamily::Proportional),
        );
    });
}
