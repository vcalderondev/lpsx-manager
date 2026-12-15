//! Reusable interface pieces shared by every manager view.

use crate::theme;
use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontFamily, FontId, Margin, Rect, Response, RichText,
    Sense, Stroke, StrokeKind, TextureHandle, Ui, Vec2,
};
use std::sync::Arc;

pub const USB: &str = "\u{f287}";
pub const SEARCH: &str = "\u{f002}";
pub const PLUS: &str = "\u{f067}";
pub const ROTATE_RIGHT: &str = "\u{f2f9}";
pub const CLOSE: &str = "\u{f00d}";
pub const FOLDER_OPEN: &str = "\u{f07c}";
pub const EJECT: &str = "\u{f052}";
pub const GAMEPAD: &str = "\u{f11b}";
pub const STETHOSCOPE: &str = "\u{f0f1}";
pub const WAND: &str = "\u{e2ca}";
pub const BOX_ARCHIVE: &str = "\u{f187}";
pub const RIGHT_TO_BRACKET: &str = "\u{f2f6}";
pub const MUSIC: &str = "\u{f001}";
pub const ARROWS_ROTATE: &str = "\u{f021}";
pub const ARROW_UP_RIGHT: &str = "\u{f08e}";
pub const GLOBE: &str = "\u{f0ac}";
pub const COMPACT_DISC: &str = "\u{f51f}";
pub const SD_CARD: &str = "\u{f7c2}";
pub const ALIGN_LEFT: &str = "\u{f036}";
pub const CHECK: &str = "\u{f00c}";
pub const TRIANGLE_EXCLAMATION: &str = "\u{f071}";
pub const CIRCLE_INFO: &str = "\u{f05a}";
pub const IMAGE: &str = "\u{f03e}";
pub const TRASH: &str = "\u{f1f8}";
pub const DOWNLOAD: &str = "\u{f019}";
pub const CLOUD_ARROW_DOWN: &str = "\u{f0ed}";
pub const SAVE: &str = "\u{f0c7}";
pub const COPY: &str = "\u{f0c5}";
pub const TERMINAL: &str = "\u{f120}";
pub const HEART: &str = "\u{f004}";

pub struct GameCard<'a> {
    pub width: f32,
    pub title: &'a str,
    pub meta: &'a str,
    pub texture: Option<&'a TextureHandle>,
    pub loading: bool,
    pub selected: bool,
    pub enabled: bool,
    pub native: bool,
    pub missing: bool,
    pub missing_info: bool,
    pub media_icon: &'a str,
}

pub fn game_card_height(width: f32) -> f32 {
    width + 48.0
}

pub fn solid() -> FontFamily {
    FontFamily::Name(Arc::from("fa-solid"))
}

pub fn brands() -> FontFamily {
    FontFamily::Name(Arc::from("fa-brands"))
}

pub fn rich_icon(code: &str, family: FontFamily, size: f32, color: Color32) -> RichText {
    RichText::new(code).family(family).size(size).color(color)
}

pub fn icon(ui: &mut Ui, code: &str, size: f32, color: Color32) -> Response {
    ui.label(rich_icon(code, solid(), size, color))
}

pub fn brand_icon(ui: &mut Ui, code: &str, size: f32, color: Color32) -> Response {
    ui.label(rich_icon(code, brands(), size, color))
}

pub fn action_label(
    code: Option<&str>,
    label: &str,
    color: Color32,
    icon_size: f32,
    text_size: f32,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    if let Some(code) = code {
        job.append(
            code,
            0.0,
            TextFormat {
                font_id: FontId::new(icon_size, solid()),
                color,
                ..Default::default()
            },
        );
        job.append(
            "  ",
            0.0,
            TextFormat {
                font_id: FontId::new(text_size, FontFamily::Proportional),
                color,
                ..Default::default()
            },
        );
    }
    job.append(
        label,
        0.0,
        TextFormat {
            font_id: FontId::new(text_size, theme::medium()),
            color,
            ..Default::default()
        },
    );
    job
}

/// A rounded action. Secondary buttons inherit the theme's hover states; the
/// primary variant is white with black text.
pub fn button(
    ui: &mut Ui,
    code: Option<&str>,
    label: &str,
    enabled: bool,
    primary: bool,
) -> Response {
    let (color, fill, stroke) = if primary {
        if enabled {
            (
                Color32::BLACK,
                Some(Color32::WHITE),
                Some(Stroke::new(1.0_f32, Color32::WHITE)),
            )
        } else {
            (
                theme::TEXT_3,
                Some(theme::SURFACE_3),
                Some(Stroke::new(1.0_f32, theme::LINE)),
            )
        }
    } else {
        (
            if enabled { theme::TEXT } else { theme::TEXT_3 },
            None,
            None,
        )
    };
    let mut button = egui::Button::new(action_label(code, label, color, 13.5, 15.0))
        .corner_radius(CornerRadius::same(18))
        .min_size(Vec2::new(0.0, 38.0));
    if let Some(fill) = fill {
        button = button.fill(fill);
    }
    if let Some(stroke) = stroke {
        button = button.stroke(stroke);
    }
    ui.add_enabled(enabled, button)
}

pub fn danger_button(ui: &mut Ui, code: Option<&str>, label: &str, enabled: bool) -> Response {
    let color = if enabled {
        theme::DANGER
    } else {
        theme::TEXT_3
    };
    let button = egui::Button::new(action_label(code, label, color, 13.5, 15.0))
        .corner_radius(CornerRadius::same(18))
        .min_size(Vec2::new(0.0, 38.0));
    ui.add_enabled(enabled, button)
}

pub fn small_button(ui: &mut Ui, code: Option<&str>, label: &str, enabled: bool) -> Response {
    let color = if enabled { theme::TEXT } else { theme::TEXT_3 };
    let button = egui::Button::new(action_label(code, label, color, 12.0, 13.0))
        .corner_radius(CornerRadius::same(16))
        .min_size(Vec2::new(0.0, 32.0));
    ui.add_enabled(enabled, button)
}

pub fn page_header(ui: &mut Ui, code: &str, eyebrow: &str, title: &str, description: &str) {
    ui.horizontal(|ui| {
        icon(ui, code, 13.0, theme::TEXT_3);
        ui.label(
            RichText::new(eyebrow)
                .family(theme::medium())
                .size(12.0)
                .color(theme::TEXT_3),
        );
    });
    ui.add_space(2.0);
    ui.heading(title);
    if !description.is_empty() {
        ui.add_space(4.0);
        ui.label(RichText::new(description).color(theme::TEXT_2));
    }
    ui.add_space(10.0);
}

pub fn card_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(theme::GLASS_CARD)
        .stroke(Stroke::new(1.0_f32, theme::GLASS_EDGE))
        .corner_radius(CornerRadius::same(22))
        .inner_margin(Margin::same(24))
        .shadow(egui::epaint::Shadow {
            offset: [0, 12],
            blur: 28,
            spread: 0,
            color: Color32::from_black_alpha(100),
        })
}

pub fn inset_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(theme::GLASS)
        .stroke(Stroke::new(1.0_f32, theme::GLASS_EDGE))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(14))
}

pub fn nav_item(ui: &mut Ui, code: &str, label: &str, selected: bool) -> Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 38.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let fill = if selected {
            theme::GLASS_SELECTED
        } else if response.hovered() {
            theme::GLASS
        } else {
            Color32::TRANSPARENT
        };
        let rounding = CornerRadius::same(10);
        ui.painter().rect_filled(rect, rounding, fill);
        if selected {
            ui.painter().rect_filled(
                Rect::from_min_size(
                    egui::pos2(rect.left() + 6.0, rect.center().y - 7.0),
                    egui::vec2(3.0, 14.0),
                ),
                CornerRadius::same(2),
                theme::ACCENT,
            );
            ui.painter().rect_stroke(
                rect,
                rounding,
                Stroke::new(1.0_f32, theme::GLASS_EDGE),
                StrokeKind::Inside,
            );
        }
        ui.painter().text(
            rect.left_center() + egui::vec2(14.0, 0.0),
            egui::Align2::LEFT_CENTER,
            code,
            FontId::new(14.0, solid()),
            if selected {
                theme::ACCENT
            } else if response.hovered() {
                theme::TEXT_2
            } else {
                theme::TEXT_3
            },
        );
        ui.painter().text(
            rect.left_center() + egui::vec2(42.0, 0.0),
            egui::Align2::LEFT_CENTER,
            label,
            FontId::new(15.0, theme::medium()),
            if selected || response.hovered() {
                theme::TEXT
            } else {
                theme::TEXT_2
            },
        );
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn icon_button(ui: &mut Ui, code: &str, enabled: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(26.0, 26.0),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if ui.is_rect_visible(rect) {
        if enabled && response.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(8), theme::SURFACE_3);
        }
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            code,
            FontId::new(13.0, solid()),
            if enabled {
                if response.hovered() {
                    theme::TEXT
                } else {
                    theme::TEXT_2
                }
            } else {
                theme::TEXT_3
            },
        );
    }
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}

fn pill_size(
    ui: &Ui,
    label: &str,
    count: Option<usize>,
    selected: bool,
    label_size: f32,
    height: f32,
    padding_left: f32,
) -> (Arc<egui::Galley>, Option<Arc<egui::Galley>>, f32, f32) {
    let label_color = if selected { theme::TEXT } else { theme::TEXT_2 };
    let label = ui.painter().layout_no_wrap(
        label.to_owned(),
        FontId::new(label_size, theme::medium()),
        label_color,
    );
    let count_galley = count.map(|count| {
        ui.painter().layout_no_wrap(
            count.to_string(),
            FontId::new(12.0, theme::medium()),
            if selected {
                theme::TEXT_2
            } else {
                theme::TEXT_3
            },
        )
    });
    let pill_width = count_galley
        .as_ref()
        .map(|galley| galley.size().x + 16.0)
        .unwrap_or(0.0);
    let width = padding_left
        + label.size().x
        + if count.is_some() {
            10.0 + pill_width
        } else {
            0.0
        }
        + 12.0;
    (label, count_galley, width, height)
}

pub fn tab(ui: &mut Ui, label: &str, count: usize, selected: bool) -> Response {
    let (label_galley, count_galley, width, height) =
        pill_size(ui, label, Some(count), selected, 15.0, 40.0, 16.0);
    let label_width = label_galley.size().x;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), Sense::click());
    if ui.is_rect_visible(rect) {
        let rounding = CornerRadius::same(20);
        let fill = if selected {
            theme::GLASS_SELECTED
        } else if response.hovered() {
            theme::GLASS_HOVER
        } else {
            Color32::TRANSPARENT
        };
        let border = if selected {
            theme::GLASS_EDGE_STRONG
        } else if response.hovered() {
            theme::GLASS_EDGE
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, rounding, fill);
        ui.painter().rect_stroke(
            rect,
            rounding,
            Stroke::new(1.0_f32, border),
            StrokeKind::Inside,
        );
        let label_pos = egui::pos2(
            rect.left() + 16.0,
            rect.center().y - label_galley.size().y / 2.0,
        );
        ui.painter().galley(
            label_pos,
            label_galley,
            if selected { theme::TEXT } else { theme::TEXT_2 },
        );
        if let Some(count_galley) = count_galley {
            let pill_width = count_galley.size().x + 16.0;
            let pill_center = egui::pos2(
                rect.left() + 16.0 + label_width + 10.0 + pill_width / 2.0,
                rect.center().y,
            );
            let pill_rect = egui::Rect::from_center_size(pill_center, egui::vec2(pill_width, 22.0));
            ui.painter().rect_filled(
                pill_rect,
                CornerRadius::same(11),
                if selected {
                    Color32::from_rgba_unmultiplied(255, 255, 255, 28)
                } else {
                    Color32::TRANSPARENT
                },
            );
            let count_pos = egui::pos2(
                pill_rect.center().x - count_galley.size().x / 2.0,
                pill_rect.center().y - count_galley.size().y / 2.0,
            );
            ui.painter().galley(
                count_pos,
                count_galley,
                if selected {
                    theme::TEXT_2
                } else {
                    theme::TEXT_3
                },
            );
        }
        if selected {
            let bar = Rect::from_center_size(
                egui::pos2(rect.center().x, rect.bottom() - 5.0),
                egui::vec2(18.0, 2.0),
            );
            ui.painter()
                .rect_filled(bar, CornerRadius::same(1), theme::ACCENT);
        }
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A quiet library-level mode tab (Games / Music) with the same glass and
/// underline language as the platform shelf.
pub fn section_tab(ui: &mut Ui, code: &str, label: &str, selected: bool) -> Response {
    let label_galley = ui.painter().layout_no_wrap(
        label.to_owned(),
        FontId::new(14.0, theme::medium()),
        if selected { theme::TEXT } else { theme::TEXT_2 },
    );
    let width = 16.0 + 14.0 + 8.0 + label_galley.size().x + 16.0;
    let height = 34.0;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), Sense::click());
    if ui.is_rect_visible(rect) {
        let rounding = CornerRadius::same(17);
        let fill = if selected {
            theme::GLASS_SELECTED
        } else if response.hovered() {
            theme::GLASS_HOVER
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, rounding, fill);
        if selected || response.hovered() {
            ui.painter().rect_stroke(
                rect,
                rounding,
                Stroke::new(
                    1.0_f32,
                    if selected {
                        theme::GLASS_EDGE_STRONG
                    } else {
                        theme::GLASS_EDGE
                    },
                ),
                StrokeKind::Inside,
            );
        }
        ui.painter().text(
            egui::pos2(rect.left() + 16.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            code,
            FontId::new(13.0, solid()),
            if selected {
                theme::ACCENT
            } else if response.hovered() {
                theme::TEXT_2
            } else {
                theme::TEXT_3
            },
        );
        ui.painter().galley(
            egui::pos2(
                rect.left() + 38.0,
                rect.center().y - label_galley.size().y / 2.0,
            ),
            label_galley,
            if selected { theme::TEXT } else { theme::TEXT_2 },
        );
        if selected {
            let bar = Rect::from_center_size(
                egui::pos2(rect.center().x, rect.bottom() - 4.0),
                egui::vec2(18.0, 2.0),
            );
            ui.painter()
                .rect_filled(bar, CornerRadius::same(1), theme::ACCENT);
        }
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn chip(ui: &mut Ui, label: &str, count: usize, selected: bool) -> Response {
    let (label_galley, count_galley, width, height) =
        pill_size(ui, label, Some(count), selected, 13.0, 32.0, 12.0);
    let label_width = label_galley.size().x;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), Sense::click());
    if ui.is_rect_visible(rect) {
        let rounding = CornerRadius::same(16);
        let fill = if selected {
            theme::GLASS_SELECTED
        } else if response.hovered() {
            theme::GLASS
        } else {
            Color32::TRANSPARENT
        };
        let border = if selected || response.hovered() {
            theme::GLASS_EDGE_STRONG
        } else {
            theme::GLASS_EDGE
        };
        let ink = if selected || response.hovered() {
            theme::TEXT
        } else {
            theme::TEXT_3
        };
        ui.painter().rect_filled(rect, rounding, fill);
        ui.painter().rect_stroke(
            rect,
            rounding,
            Stroke::new(1.0_f32, border),
            StrokeKind::Inside,
        );
        let label_pos = egui::pos2(
            rect.left() + 12.0,
            rect.center().y - label_galley.size().y / 2.0,
        );
        ui.painter().galley(label_pos, label_galley, ink);
        if let Some(count_galley) = count_galley {
            let pill_width = count_galley.size().x + 16.0;
            let pill_center = egui::pos2(
                rect.left() + 12.0 + label_width + 10.0 + pill_width / 2.0,
                rect.center().y,
            );
            let pill_rect = egui::Rect::from_center_size(pill_center, egui::vec2(pill_width, 20.0));
            ui.painter().rect_filled(
                pill_rect,
                CornerRadius::same(10),
                if selected {
                    Color32::from_rgba_unmultiplied(255, 255, 255, 28)
                } else {
                    Color32::from_rgba_unmultiplied(255, 255, 255, 14)
                },
            );
            let count_pos = egui::pos2(
                pill_rect.center().x - count_galley.size().x / 2.0,
                pill_rect.center().y - count_galley.size().y / 2.0,
            );
            ui.painter().galley(
                count_pos,
                count_galley,
                if selected || response.hovered() {
                    theme::TEXT_2
                } else {
                    theme::TEXT_3
                },
            );
        }
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn search_input(ui: &mut Ui, value: &mut String, width: f32) -> Response {
    let mut inner = None;
    let output = egui::Frame::new()
        .fill(theme::GLASS)
        .stroke(Stroke::new(1.0_f32, theme::GLASS_EDGE))
        .corner_radius(CornerRadius::same(20))
        .inner_margin(Margin::symmetric(14, 0))
        .show(ui, |ui| {
            ui.set_width(width);
            ui.set_min_height(40.0);
            ui.horizontal_centered(|ui| {
                icon(ui, SEARCH, 14.0, theme::TEXT_3);
                let response = ui.add_sized(
                    [ui.available_width(), 36.0],
                    egui::TextEdit::singleline(value)
                        .frame(false)
                        .hint_text("Search by title, serial or publisher")
                        .font(FontId::new(15.0, FontFamily::Proportional)),
                );
                inner = Some(response);
            });
        });
    if output.response.clicked()
        && let Some(inner) = &inner
    {
        inner.request_focus();
    }
    inner.unwrap_or(output.response)
}

pub fn empty_state(ui: &mut Ui, code: &str, title: &str, message: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space(28.0);
        icon(ui, code, 28.0, theme::TEXT_3);
        ui.add_space(10.0);
        ui.label(
            RichText::new(title)
                .family(theme::semibold())
                .size(20.0)
                .color(theme::TEXT),
        );
        ui.add_space(4.0);
        ui.label(RichText::new(message).color(theme::TEXT_2));
        ui.add_space(28.0);
    });
}

/// A clean rounded progress track. Unlike egui's default bar it does not paint
/// a minimum-width blob at zero progress and keeps percentage text out of the
/// fill so it never overlaps the fill at low percentages.
pub fn progress(ui: &mut Ui, fraction: f32, color: Color32) -> Response {
    let width = ui.available_width();
    let height = 18.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    if ui.is_rect_visible(rect) {
        let radius = CornerRadius::same(9);
        ui.painter().rect_filled(rect, radius, theme::SURFACE_2);
        let fraction = fraction.clamp(0.0, 1.0);
        if fraction > 0.0 {
            let filled = (rect.width() * fraction).max(2.0);
            let fill_rect = Rect::from_min_size(rect.min, Vec2::new(filled, rect.height()));
            ui.painter().rect_filled(fill_rect, radius, color);
        }
        ui.painter().rect_stroke(
            rect,
            radius,
            Stroke::new(1.0_f32, theme::LINE),
            StrokeKind::Inside,
        );
    }
    response
}

fn gradient_mesh(rect: Rect, tl: Color32, tr: Color32, bl: Color32, br: Color32) -> egui::Mesh {
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), tl);
    mesh.colored_vertex(rect.right_top(), tr);
    mesh.colored_vertex(rect.left_bottom(), bl);
    mesh.colored_vertex(rect.right_bottom(), br);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    mesh
}

/// The native manager's quiet night-glass canvas: a navy gradient that gives
/// glass surfaces and cover art something with depth to sit on, without a
/// photographic backdrop competing with the library.
pub fn paint_canvas(ui: &Ui, rect: Rect) {
    ui.painter().add(egui::Shape::mesh(gradient_mesh(
        rect,
        Color32::from_rgb(8, 15, 28),
        Color32::from_rgb(9, 21, 41),
        theme::BG,
        Color32::from_rgb(5, 10, 19),
    )));
}

pub fn game_card(ui: &mut Ui, card: GameCard<'_>) -> Response {
    let width = card.width;
    let height = game_card_height(width);
    let inner = ui
        .allocate_ui_with_layout(
            egui::vec2(width, height),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing = egui::vec2(0.0, 4.0);
                let border = if card.selected {
                    Stroke::new(2.0_f32, theme::FOCUS)
                } else {
                    Stroke::new(1.0_f32, theme::GLASS_EDGE)
                };
                let frame = egui::Frame::new()
                    .fill(theme::GLASS_CARD)
                    .stroke(border)
                    .corner_radius(CornerRadius::same(16))
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 8],
                        blur: if card.selected { 24 } else { 16 },
                        spread: 0,
                        color: Color32::from_black_alpha(if card.selected { 120 } else { 80 }),
                    });
                let cover = if let Some(texture) = card.texture {
                    frame
                        .show(ui, |ui| {
                            ui.add_enabled(
                                card.enabled,
                                egui::Image::new(texture)
                                    .fit_to_exact_size(egui::vec2(width, width))
                                    .sense(Sense::click())
                                    .corner_radius(CornerRadius::same(15)),
                            )
                        })
                        .inner
                } else {
                    frame
                        .show(ui, |ui| {
                            let label = if card.loading {
                                "Loading…"
                            } else {
                                "No cover"
                            };
                            ui.add_enabled(
                                card.enabled,
                                egui::Button::new(
                                    RichText::new(label)
                                        .family(theme::medium())
                                        .size(13.0)
                                        .color(theme::TEXT_3),
                                )
                                .min_size(egui::vec2(width, width))
                                .frame(false),
                            )
                        })
                        .inner
                };
                paint_badges(ui, cover.rect, &card);
                ui.add(
                    egui::Label::new(
                        RichText::new(card.title)
                            .family(theme::medium())
                            .size(15.0)
                            .color(theme::TEXT),
                    )
                    .truncate(),
                );
                if !card.meta.is_empty() {
                    ui.add(
                        egui::Label::new(RichText::new(card.meta).size(13.0).color(theme::TEXT_3))
                            .truncate(),
                    );
                }
                cover
            },
        )
        .inner;
    inner
}

fn paint_badges(ui: &Ui, rect: Rect, card: &GameCard<'_>) {
    let painter = ui.painter();
    let media_center = rect.right_bottom() + egui::vec2(-18.0, -18.0);
    painter.circle_filled(media_center, 14.0, Color32::from_black_alpha(190));
    painter.text(
        media_center,
        Align2::CENTER_CENTER,
        card.media_icon,
        FontId::new(13.0, solid()),
        Color32::WHITE,
    );
    if card.native {
        let galley = painter.layout_no_wrap(
            "Native port".to_owned(),
            FontId::new(11.0, theme::medium()),
            Color32::BLACK,
        );
        let pill = Rect::from_min_size(
            rect.left_bottom() + egui::vec2(8.0, -(galley.size().y + 18.0)),
            egui::vec2(galley.size().x + 16.0, galley.size().y + 10.0),
        );
        painter.rect_filled(pill, CornerRadius::same(10), theme::ACCENT);
        painter.galley(
            pill.left_top() + egui::vec2(8.0, 5.0),
            galley,
            Color32::BLACK,
        );
    }
    if card.missing {
        let center = rect.left_top() + egui::vec2(18.0, 18.0);
        painter.circle_filled(center, 12.0, theme::DANGER);
        painter.text(
            center,
            Align2::CENTER_CENTER,
            "!",
            FontId::new(13.0, theme::bold()),
            Color32::BLACK,
        );
    }
    if card.missing_info {
        let center = rect.right_top() + egui::vec2(-18.0, 18.0);
        painter.circle_filled(center, 12.0, theme::SURFACE_3);
        painter.text(
            center,
            Align2::CENTER_CENTER,
            ALIGN_LEFT,
            FontId::new(11.0, solid()),
            theme::TEXT_3,
        );
    }
}

pub fn text_field(ui: &mut Ui, label: &str, value: &mut String) {
    ui.vertical(|ui| {
        let caption = ui.label(RichText::new(label).size(13.0).color(theme::TEXT_3));
        ui.text_edit_singleline(value).labelled_by(caption.id);
    });
}
