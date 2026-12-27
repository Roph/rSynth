use std::sync::Mutex;

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Response, Rounding, Sense, Stroke, Ui, Vec2};

use crate::theme::{format_hex_rgb, parse_hex_or_rgb_color, ThemeColors, ThemePalette};

static LAST_COPIED_RGB: Mutex<Option<[u8; 3]>> = Mutex::new(None);

/// Renders a Rabit-style primary action button (solid accent fill).
pub(crate) fn modern_primary_button(
    ui: &mut Ui,
    pal: &ThemePalette,
    label: &str,
    min_size: Vec2,
) -> Response {
    let font = FontId::proportional(11.5);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font, pal.accent_fg);
    let desired = Vec2::new(
        (galley.size().x + 20.0).max(min_size.x),
        (galley.size().y + 8.0).max(min_size.y),
    );
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    if ui.is_rect_visible(rect) {
        let fill = if !ui.is_enabled() {
            pal.surface
        } else if resp.is_pointer_button_down_on() {
            pal.accent
        } else if resp.hovered() {
            pal.accent_hover
        } else {
            pal.accent
        };
        let fg = if !ui.is_enabled() {
            pal.text_muted
        } else {
            pal.accent_fg
        };
        let p = ui.painter();
        p.rect_filled(rect, Rounding::same(5.0), fill);
        if !ui.is_enabled() {
            p.rect_stroke(rect, Rounding::same(5.0), Stroke::new(1.0_f32, pal.border_subtle));
        }
        let pos = Pos2::new(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        );
        p.galley(pos, galley.clone(), fg);
        p.galley(Pos2::new(pos.x + 0.35, pos.y), galley, fg);
    }
    resp
}

/// Renders a Rabit-style secondary button (subtle surface fill + crisp hairline border).
pub(crate) fn modern_secondary_button(
    ui: &mut Ui,
    pal: &ThemePalette,
    label: &str,
    min_size: Vec2,
) -> Response {
    let font = FontId::proportional(11.5);
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, pal.text);
    let desired = Vec2::new(
        (galley.size().x + 18.0).max(min_size.x),
        (galley.size().y + 8.0).max(min_size.y),
    );
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    if ui.is_rect_visible(rect) {
        let enabled = ui.is_enabled();
        let fill = if !enabled {
            pal.header_bg
        } else if resp.is_pointer_button_down_on() {
            pal.border
        } else if resp.hovered() {
            pal.header_bg
        } else {
            pal.surface
        };
        let border = if !enabled {
            pal.border_subtle
        } else if resp.hovered() {
            pal.border_hover
        } else {
            pal.border
        };
        let fg = if !enabled { pal.text_muted } else { pal.text };
        let p = ui.painter();
        p.rect_filled(rect, Rounding::same(5.0), fill);
        p.rect_stroke(rect, Rounding::same(5.0), Stroke::new(1.0_f32, border));
        let pos = Pos2::new(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        );
        p.galley(pos, galley, fg);
    }
    resp
}

/// Renders a compact danger action button (for MIDI Panic, Reset All, destructive confirms).
pub(crate) fn modern_danger_button(
    ui: &mut Ui,
    pal: &ThemePalette,
    label: &str,
    min_size: Vec2,
) -> Response {
    let font = FontId::proportional(11.0);
    let fg = Color32::WHITE;
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, fg);
    let desired = Vec2::new(
        (galley.size().x + 16.0).max(min_size.x),
        (galley.size().y + 6.0).max(min_size.y),
    );
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    if ui.is_rect_visible(rect) {
        let fill = if resp.hovered() || resp.is_pointer_button_down_on() {
            pal.danger_hover
        } else {
            pal.danger
        };
        let p = ui.painter();
        p.rect_filled(rect, Rounding::same(4.0), fill);
        p.rect_stroke(
            rect,
            Rounding::same(4.0),
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 32)),
        );
        let pos = Pos2::new(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        );
        p.galley(pos, galley.clone(), fg);
        p.galley(Pos2::new(pos.x + 0.3, pos.y), galley, fg);
    }
    resp
}

/// Renders a Rabit-style top-accented tab strip (like `General | Colors & Themes | ...`).
pub(crate) fn modern_tab_strip<T: Copy + PartialEq>(
    ui: &mut Ui,
    pal: &ThemePalette,
    selected: &mut T,
    tabs: &[(T, &str)],
) -> bool {
    let mut changed = false;
    let height = 32.0;
    egui::Frame::none()
        .fill(pal.tab_strip_bg)
        .inner_margin(egui::Margin::symmetric(8.0, 0.0))
        .show(ui, |ui| {
            ui.set_min_height(height);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for &(val, label) in tabs {
                    let active = *selected == val;
                    let font = FontId::proportional(12.0);
                    let fg = if active { pal.text } else { pal.text_muted };
                    let galley = ui
                        .painter()
                        .layout_no_wrap(label.to_string(), font, fg);
                    let w = (galley.size().x + 28.0).max(88.0);
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, height), Sense::click());
                    if ui.is_rect_visible(rect) {
                        let p = ui.painter();
                        if active {
                            p.rect_filled(rect, Rounding::ZERO, pal.bg);
                            p.rect_filled(
                                Rect::from_min_max(
                                    rect.left_top(),
                                    Pos2::new(rect.right(), rect.top() + 2.5),
                                ),
                                Rounding::ZERO,
                                pal.accent,
                            );
                        } else if resp.hovered() {
                            p.rect_filled(rect, Rounding::ZERO, pal.surface);
                        }
                        let text_fg = if active || resp.hovered() {
                            pal.text
                        } else {
                            pal.text_muted
                        };
                        let pos = Pos2::new(
                            rect.center().x - galley.size().x * 0.5,
                            rect.center().y - galley.size().y * 0.5 + 1.0,
                        );
                        p.galley(pos, galley.clone(), text_fg);
                        if active {
                            p.galley(Pos2::new(pos.x + 0.3, pos.y), galley, text_fg);
                        }
                    }
                    if resp.clicked() && *selected != val {
                        *selected = val;
                        changed = true;
                    }
                }
            });
            let full = ui.min_rect();
            ui.painter().line_segment(
                [
                    Pos2::new(full.left() - 8.0, full.bottom()),
                    Pos2::new(full.right() + 8.0, full.bottom()),
                ],
                Stroke::new(1.0_f32, pal.border_subtle),
            );
        });
    changed
}

/// Renders a subtle section header matching Rabit's options dialog hierarchy.
pub(crate) fn modern_section_header(
    ui: &mut Ui,
    pal: &ThemePalette,
    title: &str,
    subtitle: Option<&str>,
) {
    ui.add_space(4.0);
    ui.label(
        egui::RichText::new(title)
            .size(12.5)
            .strong()
            .color(pal.text),
    );
    if let Some(sub) = subtitle {
        ui.label(
            egui::RichText::new(sub)
                .size(10.5)
                .color(pal.text_muted),
        );
    }
    let avail_w = ui.available_width().max(20.0);
    let (line_rect, _) = ui.allocate_exact_size(Vec2::new(avail_w, 5.0), Sense::hover());
    ui.painter().line_segment(
        [
            Pos2::new(line_rect.left(), line_rect.center().y),
            Pos2::new(line_rect.right(), line_rect.center().y),
        ],
        Stroke::new(1.0_f32, pal.border_subtle),
    );
    ui.add_space(2.0);
}

/// Renders a crisp muted form field label.
#[allow(dead_code)]
pub(crate) fn form_label(ui: &mut Ui, pal: &ThemePalette, text: &str, width: f32) {
    ui.add_sized(
        [width, 20.0],
        egui::Label::new(egui::RichText::new(text).size(11.5).color(pal.text_muted)),
    );
}

/// Renders a Rabit-style rounded square checkbox with vector checkmark.
#[allow(dead_code)]
pub(crate) fn modern_checkbox(
    ui: &mut Ui,
    pal: &ThemePalette,
    checked: &mut bool,
    label: &str,
) -> Response {
    let font = FontId::proportional(11.5);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font, pal.text);
    let box_sz = 15.0;
    let gap = if label.is_empty() { 0.0 } else { 7.0 };
    let desired = Vec2::new(box_sz + gap + galley.size().x, galley.size().y.max(box_sz) + 3.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    if resp.clicked() {
        *checked = !*checked;
    }
    if ui.is_rect_visible(rect) {
        let box_rect = Rect::from_min_size(
            Pos2::new(rect.left(), rect.center().y - box_sz * 0.5),
            Vec2::splat(box_sz),
        );
        let p = ui.painter();
        let fill = if *checked {
            if resp.hovered() {
                pal.accent_hover
            } else {
                pal.accent
            }
        } else if resp.hovered() {
            pal.surface
        } else {
            pal.input_bg
        };
        let stroke = if *checked {
            Stroke::new(1.0_f32, pal.accent)
        } else if resp.hovered() {
            Stroke::new(1.0_f32, pal.border_hover)
        } else {
            Stroke::new(1.0_f32, pal.border)
        };
        p.rect_filled(box_rect, Rounding::same(3.5), fill);
        p.rect_stroke(box_rect, Rounding::same(3.5), stroke);
        if *checked {
            let fg = pal.accent_fg;
            let p1 = Pos2::new(box_rect.left() + 3.5, box_rect.center().y + 0.3);
            let p2 = Pos2::new(box_rect.left() + 6.3, box_rect.bottom() - 3.6);
            let p3 = Pos2::new(box_rect.right() - 3.2, box_rect.top() + 3.8);
            p.line_segment([p1, p2], Stroke::new(1.8_f32, fg));
            p.line_segment([p2, p3], Stroke::new(1.8_f32, fg));
        }
        if !label.is_empty() {
            let text_pos = Pos2::new(
                box_rect.right() + gap,
                rect.center().y - galley.size().y * 0.5,
            );
            p.galley(text_pos, galley, pal.text);
        }
    }
    resp
}

/// Renders a Rabit-style filled-track slider for `f32` values with circular thumb and drag halo.
#[allow(dead_code)]
pub(crate) fn modern_slider_f32(
    ui: &mut Ui,
    pal: &ThemePalette,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    track_w: f32,
    suffix: &str,
) -> bool {
    let min_v = *range.start();
    let max_v = *range.end();
    let span = (max_v - min_v).max(1e-6);
    let mut changed = false;

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let h = 18.0;
        let pad_x = 7.0;
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(track_w, h), Sense::click_and_drag());
        if (resp.dragged() || resp.clicked()) && ui.is_enabled() {
            if let Some(pos) = resp.interact_pointer_pos() {
                let t = ((pos.x - (rect.left() + pad_x)) / (rect.width() - pad_x * 2.0).max(1.0))
                    .clamp(0.0, 1.0);
                let new_v = min_v + t * span;
                if (new_v - *value).abs() > 1e-6 {
                    *value = new_v;
                    changed = true;
                }
            }
        }
        let norm = ((*value - min_v) / span).clamp(0.0, 1.0);
        if ui.is_rect_visible(rect) {
            let p = ui.painter();
            let rail_h = 4.0;
            let rail_l = rect.left() + pad_x;
            let rail_r = rect.right() - pad_x;
            let cy = rect.center().y;
            let rail_rect = Rect::from_min_max(
                Pos2::new(rail_l, cy - rail_h * 0.5),
                Pos2::new(rail_r, cy + rail_h * 0.5),
            );
            p.rect_filled(rail_rect, Rounding::same(2.0), pal.border);
            let tx = rail_l + norm * (rail_r - rail_l);
            if tx > rail_l {
                p.rect_filled(
                    Rect::from_min_max(rail_rect.min, Pos2::new(tx, rail_rect.max.y)),
                    Rounding::same(2.0),
                    pal.accent,
                );
            }
            if resp.hovered() || resp.dragged() {
                p.circle_filled(
                    Pos2::new(tx, cy),
                    8.5,
                    Color32::from_rgba_unmultiplied(
                        pal.accent.r(),
                        pal.accent.g(),
                        pal.accent.b(),
                        55,
                    ),
                );
            }
            let thumb_r = if resp.dragged() { 6.5 } else { 5.5 };
            p.circle_filled(Pos2::new(tx, cy), thumb_r, pal.accent_hover);
            p.circle_stroke(
                Pos2::new(tx, cy),
                thumb_r,
                Stroke::new(1.0_f32, pal.bg),
            );
        }

        if !suffix.is_empty() {
            ui.label(
                egui::RichText::new(suffix)
                    .size(11.0)
                    .monospace()
                    .color(pal.text_muted),
            );
        }
    });

    changed
}

/// Renders a Rabit-style folder icon button using pure vector lines (no extra font crate).
pub(crate) fn vector_folder_button(ui: &mut Ui, pal: &ThemePalette, tooltip: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(34.0, 24.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let fill = if resp.hovered() {
            pal.header_bg
        } else {
            pal.surface
        };
        let border = if resp.hovered() {
            pal.border_hover
        } else {
            pal.border
        };
        p.rect_filled(rect, Rounding::same(5.0), fill);
        p.rect_stroke(rect, Rounding::same(5.0), Stroke::new(1.0_f32, border));
        let c = rect.center();
        let body = Rect::from_min_max(Pos2::new(c.x - 6.5, c.y - 3.0), Pos2::new(c.x + 6.5, c.y + 4.5));
        let tab = Rect::from_min_max(Pos2::new(c.x - 6.5, c.y - 5.2), Pos2::new(c.x - 1.0, c.y - 2.6));
        let col = pal.text;
        p.rect_stroke(tab, Rounding::same(1.0), Stroke::new(1.2_f32, col));
        p.rect_filled(body, Rounding::same(1.0), fill);
        p.rect_stroke(body, Rounding::same(1.2), Stroke::new(1.2_f32, col));
    }
    resp.on_hover_text(tooltip)
}

/// Draws a crisp vector Copy icon inside `rect`.
fn draw_copy_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let back = Rect::from_min_max(Pos2::new(c.x - 2.2, c.y - 4.8), Pos2::new(c.x + 4.8, c.y + 2.2));
    let front = Rect::from_min_max(Pos2::new(c.x - 4.8, c.y - 2.2), Pos2::new(c.x + 2.2, c.y + 4.8));
    painter.rect_stroke(back, Rounding::same(1.0), Stroke::new(1.1_f32, color));
    painter.rect_stroke(front, Rounding::same(1.0), Stroke::new(1.1_f32, color));
}

/// Draws a crisp vector Paste (clipboard) icon inside `rect`.
fn draw_paste_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let board = Rect::from_min_max(Pos2::new(c.x - 4.2, c.y - 3.4), Pos2::new(c.x + 4.2, c.y + 5.0));
    let clip = Rect::from_min_max(Pos2::new(c.x - 2.0, c.y - 5.2), Pos2::new(c.x + 2.0, c.y - 2.4));
    painter.rect_stroke(board, Rounding::same(1.0), Stroke::new(1.1_f32, color));
    painter.rect_stroke(clip, Rounding::same(0.8), Stroke::new(1.1_f32, color));
}

/// Draws Rabit-style vector window controls (`Minimize`, `Close`).
pub(crate) fn draw_window_minimize_icon(painter: &egui::Painter, center: Pos2, color: Color32) {
    painter.line_segment(
        [
            Pos2::new(center.x - 5.5, center.y + 0.5),
            Pos2::new(center.x + 5.5, center.y + 0.5),
        ],
        Stroke::new(1.25_f32, color),
    );
}

pub(crate) fn draw_window_close_icon(painter: &egui::Painter, center: Pos2, color: Color32) {
    let r = 4.8;
    let stroke = Stroke::new(1.3_f32, color);
    painter.line_segment(
        [Pos2::new(center.x - r, center.y - r), Pos2::new(center.x + r, center.y + r)],
        stroke,
    );
    painter.line_segment(
        [Pos2::new(center.x + r, center.y - r), Pos2::new(center.x - r, center.y + r)],
        stroke,
    );
}

/// Renders one theme color editor row matching Rabit's `Colors & Themes` tab:
/// `[Label]  [Color Swatch Picker]  [Copy Hex]  [Paste Hex]`
pub(crate) fn modern_color_row(
    ui: &mut Ui,
    ctx: &egui::Context,
    pal: &ThemePalette,
    label: &str,
    rgb: &mut [u8; 3],
    label_w: f32,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.add_sized(
            [label_w, 22.0],
            egui::Label::new(egui::RichText::new(label).size(11.5).color(pal.text))
                .truncate(),
        );
        let prev = *rgb;
        if ui.color_edit_button_srgb(rgb).changed() && *rgb != prev {
            changed = true;
        }

        // Copy button
        let (copy_r, copy_resp) = ui.allocate_exact_size(Vec2::new(26.0, 20.0), Sense::click());
        if ui.is_rect_visible(copy_r) {
            let p = ui.painter();
            let fill = if copy_resp.hovered() {
                pal.header_bg
            } else {
                pal.surface
            };
            p.rect_filled(copy_r, Rounding::same(4.0), fill);
            p.rect_stroke(
                copy_r,
                Rounding::same(4.0),
                Stroke::new(
                    1.0_f32,
                    if copy_resp.hovered() {
                        pal.border_hover
                    } else {
                        pal.border
                    },
                ),
            );
            draw_copy_icon(p, copy_r, if copy_resp.hovered() { pal.text } else { pal.text_muted });
        }
        let hex = format_hex_rgb(*rgb);
        if copy_resp
            .on_hover_text(format!("Copy {} to clipboard", hex))
            .clicked()
        {
            ctx.copy_text(hex);
            if let Ok(mut slot) = LAST_COPIED_RGB.lock() {
                *slot = Some(*rgb);
            }
        }

        // Paste button (uses last copied color inside rSynth; falls back to prompting copy if empty)
        let (paste_r, paste_resp) = ui.allocate_exact_size(Vec2::new(26.0, 20.0), Sense::click());
        let has_copied = LAST_COPIED_RGB
            .lock()
            .ok()
            .and_then(|g| *g)
            .is_some();
        if ui.is_rect_visible(paste_r) {
            let p = ui.painter();
            let fill = if paste_resp.hovered() {
                pal.header_bg
            } else {
                pal.surface
            };
            p.rect_filled(paste_r, Rounding::same(4.0), fill);
            p.rect_stroke(
                paste_r,
                Rounding::same(4.0),
                Stroke::new(
                    1.0_f32,
                    if paste_resp.hovered() {
                        pal.border_hover
                    } else {
                        pal.border
                    },
                ),
            );
            draw_paste_icon(
                p,
                paste_r,
                if has_copied {
                    if paste_resp.hovered() {
                        pal.accent_hover
                    } else {
                        pal.text
                    }
                } else {
                    pal.text_muted
                },
            );
        }
        if paste_resp
            .on_hover_text("Paste last copied color (or Ctrl+V hex into color picker)")
            .clicked()
        {
            if let Ok(guard) = LAST_COPIED_RGB.lock() {
                if let Some(col) = *guard {
                    if *rgb != col {
                        *rgb = col;
                        changed = true;
                    }
                }
            }
        }

        // Small compact hex badge
        let badge_w = 54.0;
        let (hex_r, hex_resp) = ui.allocate_exact_size(Vec2::new(badge_w, 20.0), Sense::hover());
        if ui.is_rect_visible(hex_r) {
            ui.painter().text(
                hex_r.left_center(),
                Align2::LEFT_CENTER,
                format_hex_rgb(*rgb),
                FontId::monospace(10.0),
                pal.text_muted,
            );
        }
        let _ = hex_resp;
    });
    let _ = parse_hex_or_rgb_color;
    let _ = ThemeColors::c;
    changed
}
