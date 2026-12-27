pub(crate) mod config_window;
pub(crate) mod dnd;
pub(crate) mod fx_windows;
pub(crate) mod midi_player;
pub(crate) mod mixer;
pub(crate) mod sf2_explorer;
pub(crate) mod widgets;

use std::sync::atomic::Ordering;

use eframe::egui::{self, Color32, FontId, Pos2, Rect, Rounding, Sense, Stroke, Vec2};

use crate::config::*;
use crate::midi_engine::AudioCmd;
use crate::ui::widgets::{
    draw_window_close_icon, draw_window_minimize_icon, modern_danger_button,
    modern_secondary_button,
};
use crate::RophSynthApp;

impl RophSynthApp {
    // ========================================================================
    // CUSTOM HARDWARE MIXER WIDGETS
    // ========================================================================
    pub(crate) fn draw_rotary_knob(
        ui: &mut egui::Ui,
        value: &mut f32,
        default_val: f32,
    ) -> (bool, egui::Response) {
        let size = Vec2::new(26.0, 26.0);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        let mut changed = false;

        if response.double_clicked() {
            *value = default_val;
            changed = true;
        } else if response.dragged_by(egui::PointerButton::Primary) {
            let delta = -response.drag_delta().y * 0.012;
            *value = (*value + delta).clamp(-1.0, 1.0);
            changed = true;
        }

        if ui.is_rect_visible(rect) {
            let painter = ui.painter();
            let center = rect.center();
            let radius = 11.0_f32;

            painter.circle_filled(
                center + Vec2::new(1.0, 1.5),
                radius,
                Color32::from_black_alpha(110),
            );
            painter.circle_filled(center, radius, Color32::from_rgb(185, 190, 198));
            painter.circle_stroke(
                center,
                radius,
                Stroke::new(1.0_f32, Color32::from_rgb(35, 38, 44)),
            );

            let angle = -std::f32::consts::FRAC_PI_2 + (*value) * (std::f32::consts::PI * 0.75);
            let p1 = center + Vec2::new(angle.cos(), angle.sin()) * 2.5;
            let p2 = center + Vec2::new(angle.cos(), angle.sin()) * (radius - 2.0);
            painter.line_segment([p1, p2], Stroke::new(2.0_f32, Color32::from_rgb(24, 26, 30)));
        }

        (changed, response)
    }

    pub(crate) fn draw_fx_module_dial(
        ui: &mut egui::Ui,
        label: &str,
        norm: &mut f32,
        default_norm: f32,
        value_text: &str,
    ) -> bool {
        let total_w = 136.0_f32;
        let total_h = 38.0_f32;
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(total_w, total_h), Sense::click_and_drag());
        let mut changed = false;

        if response.double_clicked() {
            *norm = default_norm.clamp(0.0, 1.0);
            changed = true;
        } else if response.dragged() {
            let delta = -response.drag_delta().y * 0.0065;
            *norm = (*norm + delta).clamp(0.0, 1.0);
            changed = true;
        }

        if ui.is_rect_visible(rect) {
            let painter = ui.painter();
            let radius = 16.5_f32;
            let center = Pos2::new(rect.left() + radius + 3.0, rect.center().y);

            let top_bar = Rect::from_min_max(
                Pos2::new(center.x - 2.0, rect.top() + 2.0),
                Pos2::new(rect.right() - 1.0, rect.center().y - 0.5),
            );
            painter.rect_filled(top_bar, Rounding::same(2.0), Color32::from_rgb(44, 49, 58));
            painter.rect_stroke(
                top_bar,
                Rounding::same(2.0),
                Stroke::new(1.0_f32, Color32::from_rgb(65, 72, 84)),
            );

            let bot_bar = Rect::from_min_max(
                Pos2::new(center.x + 2.0, rect.center().y + 0.5),
                Pos2::new(rect.right() - 1.0, rect.bottom() - 2.0),
            );
            painter.rect_filled(bot_bar, Rounding::same(2.0), Color32::from_rgb(16, 36, 46));

            let fill_w = (bot_bar.width() * norm.clamp(0.0, 1.0)).max(0.0);
            if fill_w > 0.5 {
                let fill_rect = Rect::from_min_size(bot_bar.min, Vec2::new(fill_w, bot_bar.height()));
                painter.rect_filled(fill_rect, Rounding::same(2.0), Color32::from_rgb(28, 92, 124));
            }
            let num_ticks = 9;
            for t in 1..num_ticks {
                let tx = bot_bar.left() + (bot_bar.width() * (t as f32 / num_ticks as f32));
                painter.line_segment(
                    [
                        Pos2::new(tx, bot_bar.top() + 1.0),
                        Pos2::new(tx, bot_bar.bottom() - 1.0),
                    ],
                    Stroke::new(1.0_f32, Color32::from_rgba_premultiplied(12, 24, 32, 140)),
                );
            }
            painter.rect_stroke(
                bot_bar,
                Rounding::same(2.0),
                Stroke::new(1.0_f32, Color32::from_rgb(68, 76, 88)),
            );

            painter.text(
                Pos2::new(top_bar.right() - 6.0, top_bar.center().y),
                egui::Align2::RIGHT_CENTER,
                label,
                FontId::proportional(10.5),
                Color32::from_rgb(212, 218, 228),
            );

            painter.text(
                Pos2::new(bot_bar.right() - 6.0, bot_bar.center().y),
                egui::Align2::RIGHT_CENTER,
                value_text,
                FontId::monospace(10.0),
                Color32::from_rgb(125, 232, 245),
            );

            painter.circle_filled(center, radius + 2.0, Color32::from_rgb(18, 20, 25));

            let start_angle = std::f32::consts::PI * 0.75;
            let sweep_total = std::f32::consts::PI * 1.5;
            let active_sweep = sweep_total * norm.clamp(0.0, 1.0);
            if active_sweep > 0.02 {
                let steps = 28;
                let arc_r = radius + 0.7;
                let mut pts = Vec::with_capacity(steps + 1);
                for s in 0..=steps {
                    let a = start_angle + active_sweep * (s as f32 / steps as f32);
                    pts.push(center + Vec2::new(a.cos(), a.sin()) * arc_r);
                }
                painter.add(egui::Shape::line(
                    pts,
                    Stroke::new(2.0_f32, Color32::from_rgb(72, 196, 224)),
                ));
            }

            let knob_r = radius - 1.5;
            painter.circle_filled(center, knob_r, Color32::from_rgb(66, 72, 82));
            let draw_wedge = |ang_center: f32, spread: f32, col: Color32| {
                let a1 = ang_center - spread;
                let a2 = ang_center + spread;
                let p1 = center + Vec2::new(a1.cos(), a1.sin()) * (knob_r - 0.5);
                let p2 = center + Vec2::new(a2.cos(), a2.sin()) * (knob_r - 0.5);
                painter.add(egui::Shape::convex_polygon(
                    vec![center, p1, p2],
                    col,
                    Stroke::NONE,
                ));
            };
            draw_wedge(
                -std::f32::consts::FRAC_PI_4 * 3.0,
                0.42,
                Color32::from_rgb(96, 104, 116),
            );
            draw_wedge(
                std::f32::consts::FRAC_PI_4,
                0.42,
                Color32::from_rgb(86, 94, 106),
            );
            draw_wedge(
                -std::f32::consts::FRAC_PI_4,
                0.36,
                Color32::from_rgb(44, 48, 56),
            );
            draw_wedge(
                std::f32::consts::FRAC_PI_4 * 3.0,
                0.36,
                Color32::from_rgb(48, 52, 60),
            );

            painter.circle_stroke(
                center,
                knob_r,
                Stroke::new(1.0_f32, Color32::from_rgb(30, 34, 40)),
            );

            let cur_angle = start_angle + active_sweep;
            let dot_pos = center + Vec2::new(cur_angle.cos(), cur_angle.sin()) * (knob_r - 4.5);
            painter.circle_filled(dot_pos, 2.2, Color32::from_rgb(135, 232, 245));
            painter.circle_stroke(
                dot_pos,
                2.2,
                Stroke::new(0.8_f32, Color32::from_rgb(24, 28, 34)),
            );
        }

        changed
    }

    pub(crate) fn draw_eq_vertical_slider(
        ui: &mut egui::Ui,
        id_salt: &str,
        label: &str,
        db_val: &mut f32,
        is_preamp: bool,
    ) -> bool {
        let col_w = if is_preamp { 36.0 } else { 29.0 };
        let col_h = 104.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::new(col_w, col_h), Sense::hover());

        let top_lbl_h = 13.0;
        let bot_val_h = 13.0;
        let track_top = rect.top() + top_lbl_h + 3.0;
        let track_bot = rect.bottom() - bot_val_h - 3.0;
        let track_h = (track_bot - track_top).max(20.0);
        let cx = rect.center().x;

        let hit_rect = Rect::from_min_max(
            Pos2::new(rect.left() + 1.0, track_top - 4.0),
            Pos2::new(rect.right() - 1.0, track_bot + 4.0),
        );
        let resp = ui.interact(
            hit_rect,
            ui.id().with(id_salt),
            Sense::click_and_drag(),
        );

        let mut changed = false;
        if resp.double_clicked() {
            *db_val = 0.0;
            changed = true;
        } else if resp.dragged() || resp.clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                let norm = 1.0 - ((pos.y - track_top) / track_h).clamp(0.0, 1.0);
                let raw_db = -12.0 + norm * 24.0;
                *db_val = if raw_db.abs() < 0.35 {
                    0.0
                } else {
                    raw_db.clamp(-12.0, 12.0)
                };
                changed = true;
            }
        }

        if ui.is_rect_visible(rect) {
            let painter = ui.painter();

            painter.text(
                Pos2::new(cx, rect.top() + top_lbl_h * 0.5),
                egui::Align2::CENTER_CENTER,
                label,
                FontId::proportional(9.5),
                if is_preamp {
                    Color32::from_rgb(245, 200, 110)
                } else {
                    Color32::from_rgb(205, 214, 226)
                },
            );

            let slot_rect = Rect::from_center_size(
                Pos2::new(cx, (track_top + track_bot) * 0.5),
                Vec2::new(6.0, track_h),
            );
            painter.rect_filled(slot_rect, Rounding::same(2.0), Color32::from_rgb(14, 22, 30));
            painter.rect_stroke(
                slot_rect,
                Rounding::same(2.0),
                Stroke::new(1.0_f32, Color32::from_rgb(56, 64, 76)),
            );

            let zero_y = track_top + track_h * 0.5;
            painter.line_segment(
                [Pos2::new(cx - 8.0, zero_y), Pos2::new(cx + 8.0, zero_y)],
                Stroke::new(1.0_f32, Color32::from_rgb(85, 96, 112)),
            );

            let norm = ((*db_val + 12.0) / 24.0).clamp(0.0, 1.0);
            let thumb_y = track_bot - norm * track_h;
            let bar_top = thumb_y.min(zero_y);
            let bar_bot = thumb_y.max(zero_y);
            if (bar_bot - bar_top) > 1.0 {
                let fill_rect = Rect::from_min_max(
                    Pos2::new(slot_rect.left() + 1.0, bar_top),
                    Pos2::new(slot_rect.right() - 1.0, bar_bot),
                );
                let fill_col = if is_preamp {
                    Color32::from_rgb(215, 145, 45)
                } else {
                    Color32::from_rgb(56, 182, 216)
                };
                painter.rect_filled(fill_rect, Rounding::same(1.0), fill_col);
            }

            let thumb_rect =
                Rect::from_center_size(Pos2::new(cx, thumb_y), Vec2::new(16.0, 9.0));
            painter.rect_filled(thumb_rect, Rounding::same(2.0), Color32::from_rgb(84, 92, 104));
            painter.rect_stroke(
                thumb_rect,
                Rounding::same(2.0),
                Stroke::new(1.0_f32, Color32::from_rgb(24, 28, 34)),
            );
            painter.line_segment(
                [
                    Pos2::new(thumb_rect.left() + 2.5, thumb_y),
                    Pos2::new(thumb_rect.right() - 2.5, thumb_y),
                ],
                Stroke::new(1.2_f32, Color32::from_rgb(135, 232, 245)),
            );

            let val_txt = if db_val.abs() < 0.05 {
                "0".to_string()
            } else if *db_val > 0.0 {
                format!("+{:.0}", db_val)
            } else {
                format!("{:.0}", db_val)
            };
            painter.text(
                Pos2::new(cx, rect.bottom() - bot_val_h * 0.5),
                egui::Align2::CENTER_CENTER,
                val_txt,
                FontId::monospace(9.0),
                Color32::from_rgb(125, 232, 245),
            );
        }

        changed
    }

    pub(crate) fn draw_horizontal_hardware_slider(
        ui: &mut egui::Ui,
        id_salt: &str,
        width: f32,
        norm: &mut f32,
        default_norm: f32,
    ) -> bool {
        let height = 16.0_f32;
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
        let mut changed = false;

        let track_left = rect.left() + 6.0;
        let track_right = rect.right() - 6.0;
        let track_w = (track_right - track_left).max(10.0);

        if resp.double_clicked() {
            *norm = default_norm.clamp(0.0, 1.0);
            changed = true;
        } else if resp.dragged() || resp.clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                *norm = ((pos.x - track_left) / track_w).clamp(0.0, 1.0);
                changed = true;
            }
        }

        if ui.is_rect_visible(rect) {
            let painter = ui.painter();
            let cy = rect.center().y;

            let groove = Rect::from_min_max(
                Pos2::new(track_left, cy - 2.0),
                Pos2::new(track_right, cy + 2.0),
            );
            painter.rect_filled(groove, Rounding::same(1.5), Color32::from_rgb(28, 32, 40));
            painter.rect_stroke(
                groove,
                Rounding::same(1.5),
                Stroke::new(1.0_f32, Color32::from_rgb(70, 76, 88)),
            );

            let tx = track_left + norm.clamp(0.0, 1.0) * track_w;
            let fill = Rect::from_min_max(Pos2::new(track_left, cy - 1.5), Pos2::new(tx, cy + 1.5));
            painter.rect_filled(fill, Rounding::same(1.0), Color32::from_rgb(58, 130, 190));

            let thumb = Rect::from_center_size(Pos2::new(tx, cy), Vec2::new(11.0, 14.0));
            painter.rect_filled(thumb, Rounding::same(2.0), Color32::from_rgb(230, 234, 240));
            painter.rect_stroke(
                thumb,
                Rounding::same(2.0),
                Stroke::new(1.0_f32, Color32::from_rgb(32, 36, 44)),
            );
            painter.line_segment(
                [Pos2::new(tx, thumb.top() + 2.5), Pos2::new(tx, thumb.bottom() - 2.5)],
                Stroke::new(1.0_f32, Color32::from_rgb(55, 62, 72)),
            );
        }

        let _ = id_salt;
        changed
    }

    pub(crate) fn draw_transport_icon_button(
        ui: &mut egui::Ui,
        kind: &str,
        active: bool,
        tooltip: &str,
    ) -> bool {
        let size = Vec2::new(30.0, 22.0);
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
        let resp = resp.on_hover_text(tooltip);

        if ui.is_rect_visible(rect) {
            let painter = ui.painter();
            let fill = if active {
                Color32::from_rgb(44, 96, 145)
            } else if resp.hovered() {
                Color32::from_rgb(68, 76, 88)
            } else {
                Color32::from_rgb(52, 58, 68)
            };
            painter.rect_filled(rect, Rounding::same(3.0), fill);
            painter.rect_stroke(
                rect,
                Rounding::same(3.0),
                Stroke::new(1.0_f32, Color32::from_rgb(28, 32, 38)),
            );

            let c = rect.center();
            let fg = Color32::from_rgb(232, 238, 246);
            match kind {
                "prev" => {
                    painter.rect_filled(
                        Rect::from_center_size(Pos2::new(c.x - 4.5, c.y), Vec2::new(2.2, 10.0)),
                        Rounding::ZERO,
                        fg,
                    );
                    painter.add(egui::Shape::convex_polygon(
                        vec![
                            Pos2::new(c.x - 2.5, c.y),
                            Pos2::new(c.x + 5.5, c.y - 5.0),
                            Pos2::new(c.x + 5.5, c.y + 5.0),
                        ],
                        fg,
                        Stroke::NONE,
                    ));
                }
                "play" => {
                    painter.add(egui::Shape::convex_polygon(
                        vec![
                            Pos2::new(c.x - 4.0, c.y - 5.5),
                            Pos2::new(c.x + 6.0, c.y),
                            Pos2::new(c.x - 4.0, c.y + 5.5),
                        ],
                        fg,
                        Stroke::NONE,
                    ));
                }
                "pause" => {
                    painter.rect_filled(
                        Rect::from_center_size(Pos2::new(c.x - 3.0, c.y), Vec2::new(2.8, 10.0)),
                        Rounding::ZERO,
                        fg,
                    );
                    painter.rect_filled(
                        Rect::from_center_size(Pos2::new(c.x + 3.0, c.y), Vec2::new(2.8, 10.0)),
                        Rounding::ZERO,
                        fg,
                    );
                }
                "step_fwd" => {
                    painter.add(egui::Shape::convex_polygon(
                        vec![
                            Pos2::new(c.x - 6.5, c.y - 4.8),
                            Pos2::new(c.x + 0.5, c.y),
                            Pos2::new(c.x - 6.5, c.y + 4.8),
                        ],
                        fg,
                        Stroke::NONE,
                    ));
                    painter.add(egui::Shape::convex_polygon(
                        vec![
                            Pos2::new(c.x + 0.0, c.y - 4.8),
                            Pos2::new(c.x + 7.0, c.y),
                            Pos2::new(c.x + 0.0, c.y + 4.8),
                        ],
                        fg,
                        Stroke::NONE,
                    ));
                }
                "stop" => {
                    painter.rect_filled(
                        Rect::from_center_size(c, Vec2::new(9.5, 9.5)),
                        Rounding::same(1.0),
                        fg,
                    );
                }
                "next" => {
                    painter.add(egui::Shape::convex_polygon(
                        vec![
                            Pos2::new(c.x - 5.5, c.y - 5.0),
                            Pos2::new(c.x + 2.5, c.y),
                            Pos2::new(c.x - 5.5, c.y + 5.0),
                        ],
                        fg,
                        Stroke::NONE,
                    ));
                    painter.rect_filled(
                        Rect::from_center_size(Pos2::new(c.x + 4.5, c.y), Vec2::new(2.2, 10.0)),
                        Rounding::ZERO,
                        fg,
                    );
                }
                _ => {}
            }
        }

        resp.clicked()
    }

    pub(crate) fn draw_fader_and_meter(
        ui: &mut egui::Ui,
        id_salt: &str,
        atomics: &ChannelAtomics,
        post_fader: bool,
        show_db_ticks: bool,
    ) -> egui::Response {
        let strip_w = if show_db_ticks { 104.0 } else { 88.0 };
        let widget_h = 186.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::new(strip_w, widget_h), Sense::hover());

        let painter = ui.painter();
        let top_y = rect.top() + 8.0;
        let bot_y = rect.bottom() - 8.0;
        let clip_h = 6.0;
        let meter_top = top_y + clip_h + 2.0;
        let meter_bot = bot_y;
        let meter_h = meter_bot - meter_top;

        let center_x = if show_db_ticks {
            rect.center().x - 10.0
        } else {
            rect.center().x
        };

        let meter_w = if show_db_ticks { 24.0 } else { 28.0 };
        let meter_rect = Rect::from_min_max(
            Pos2::new(center_x - meter_w * 0.5, meter_top),
            Pos2::new(center_x + meter_w * 0.5, meter_bot),
        );

        let clip_l = atomics.clip_l.load(Ordering::Relaxed);
        let clip_r = atomics.clip_r.load(Ordering::Relaxed);
        let clip_l_rect = Rect::from_min_max(
            Pos2::new(meter_rect.left(), top_y),
            Pos2::new(center_x - 1.0, top_y + clip_h),
        );
        let clip_r_rect = Rect::from_min_max(
            Pos2::new(center_x + 1.0, top_y),
            Pos2::new(meter_rect.right(), top_y + clip_h),
        );
        painter.rect_filled(
            clip_l_rect,
            Rounding::same(1.0),
            if clip_l {
                Color32::from_rgb(240, 35, 35)
            } else {
                Color32::from_rgb(35, 38, 42)
            },
        );
        painter.rect_filled(
            clip_r_rect,
            Rounding::same(1.0),
            if clip_r {
                Color32::from_rgb(240, 35, 35)
            } else {
                Color32::from_rgb(35, 38, 42)
            },
        );

        painter.rect_filled(meter_rect, Rounding::same(1.5), Color32::from_rgb(16, 18, 22));

        let (raw_l, raw_r) = if post_fader {
            (
                bits_to_f32(atomics.peak_out_l.load(Ordering::Relaxed)),
                bits_to_f32(atomics.peak_out_r.load(Ordering::Relaxed)),
            )
        } else {
            (
                bits_to_f32(atomics.peak_inst_l.load(Ordering::Relaxed)),
                bits_to_f32(atomics.peak_inst_r.load(Ordering::Relaxed)),
            )
        };
        let norm_l = level_to_meter_norm(raw_l);
        let norm_r = level_to_meter_norm(raw_r);

        let segments = 28;
        let seg_gap = 1.2;
        let seg_h = (meter_h - seg_gap * (segments as f32 - 1.0)) / segments as f32;
        for s in 0..segments {
            let frac = (s as f32 + 0.5) / segments as f32;
            let sy_bot = meter_bot - s as f32 * (seg_h + seg_gap);
            let sy_top = sy_bot - seg_h;

            let (on_col, off_col) = if frac > 0.86 {
                (
                    Color32::from_rgb(235, 50, 45),
                    Color32::from_rgb(55, 22, 22),
                )
            } else if frac > 0.72 {
                (
                    Color32::from_rgb(235, 210, 45),
                    Color32::from_rgb(52, 48, 20),
                )
            } else {
                (
                    Color32::from_rgb(45, 215, 85),
                    Color32::from_rgb(18, 46, 26),
                )
            };

            let l_rect = Rect::from_min_max(
                Pos2::new(meter_rect.left() + 1.5, sy_top),
                Pos2::new(center_x - 0.8, sy_bot),
            );
            let r_rect = Rect::from_min_max(
                Pos2::new(center_x + 0.8, sy_top),
                Pos2::new(meter_rect.right() - 1.5, sy_bot),
            );

            painter.rect_filled(
                l_rect,
                Rounding::ZERO,
                if norm_l >= frac { on_col } else { off_col },
            );
            painter.rect_filled(
                r_rect,
                Rounding::ZERO,
                if norm_r >= frac { on_col } else { off_col },
            );
        }

        let fader_l_x = meter_rect.left() - 11.0;
        let fader_r_x = meter_rect.right() + 11.0;

        painter.line_segment(
            [Pos2::new(fader_l_x, top_y), Pos2::new(fader_l_x, bot_y)],
            Stroke::new(2.0_f32, Color32::from_rgb(25, 28, 34)),
        );
        painter.line_segment(
            [Pos2::new(fader_r_x, top_y), Pos2::new(fader_r_x, bot_y)],
            Stroke::new(2.0_f32, Color32::from_rgb(25, 28, 34)),
        );

        let linked = atomics.linked.load(Ordering::Relaxed);
        let mut db_l = bits_to_f32(atomics.fader_l_db.load(Ordering::Relaxed));
        let mut db_r = bits_to_f32(atomics.fader_r_db.load(Ordering::Relaxed));
        let fader_track_h = bot_y - top_y;

        let hit_l = Rect::from_min_max(
            Pos2::new(fader_l_x - 10.0, top_y - 6.0),
            Pos2::new(fader_l_x + 10.0, bot_y + 6.0),
        );
        let hit_r = Rect::from_min_max(
            Pos2::new(fader_r_x - 10.0, top_y - 6.0),
            Pos2::new(fader_r_x + 10.0, bot_y + 6.0),
        );

        let resp_l = ui.interact(
            hit_l,
            ui.id().with((id_salt, "fader_l")),
            Sense::click_and_drag(),
        );
        let resp_r = ui.interact(
            hit_r,
            ui.id().with((id_salt, "fader_r")),
            Sense::click_and_drag(),
        );

        if resp_l.double_clicked() || resp_r.double_clicked() {
            db_l = 0.0;
            db_r = 0.0;
            atomics
                .fader_l_db
                .store(f32_to_bits(db_l), Ordering::Relaxed);
            atomics
                .fader_r_db
                .store(f32_to_bits(db_r), Ordering::Relaxed);
        } else {
            if resp_l.dragged_by(egui::PointerButton::Primary) {
                if let Some(pos) = resp_l.interact_pointer_pos() {
                    let norm = 1.0 - ((pos.y - top_y) / fader_track_h).clamp(0.0, 1.0);
                    let new_db = fader_norm_to_db(norm);
                    let delta = new_db - db_l;
                    db_l = new_db;
                    atomics
                        .fader_l_db
                        .store(f32_to_bits(db_l), Ordering::Relaxed);
                    if linked {
                        db_r = (db_r + delta).clamp(-60.0, 24.0);
                        atomics
                            .fader_r_db
                            .store(f32_to_bits(db_r), Ordering::Relaxed);
                    }
                }
            }
            if resp_r.dragged_by(egui::PointerButton::Primary) {
                if let Some(pos) = resp_r.interact_pointer_pos() {
                    let norm = 1.0 - ((pos.y - top_y) / fader_track_h).clamp(0.0, 1.0);
                    let new_db = fader_norm_to_db(norm);
                    let delta = new_db - db_r;
                    db_r = new_db;
                    atomics
                        .fader_r_db
                        .store(f32_to_bits(db_r), Ordering::Relaxed);
                    if linked {
                        db_l = (db_l + delta).clamp(-60.0, 24.0);
                        atomics
                            .fader_l_db
                            .store(f32_to_bits(db_l), Ordering::Relaxed);
                    }
                }
            }
        }

        let draw_thumb = |fx: f32, db_val: f32| {
            let norm = db_to_fader_norm(db_val);
            let ty = bot_y - norm * fader_track_h;
            let tr = Rect::from_center_size(Pos2::new(fx, ty), Vec2::new(11.0, 15.0));
            painter.rect_filled(tr, Rounding::same(2.0), Color32::from_rgb(232, 236, 242));
            painter.rect_stroke(
                tr,
                Rounding::same(2.0),
                Stroke::new(1.0_f32, Color32::from_rgb(28, 32, 38)),
            );
            painter.line_segment(
                [Pos2::new(tr.left() + 2.0, ty), Pos2::new(tr.right() - 2.0, ty)],
                Stroke::new(1.2_f32, Color32::from_rgb(45, 50, 58)),
            );
        };

        draw_thumb(fader_l_x, db_l);
        draw_thumb(fader_r_x, db_r);

        if show_db_ticks {
            let tick_x = fader_r_x + 8.0;
            let ticks: [(f32, &str); 8] = [
                (24.0, "+24"),
                (12.0, "+12"),
                (6.0, "+6"),
                (0.0, "0"),
                (-6.0, "-6"),
                (-12.0, "-12"),
                (-24.0, "-24"),
                (-60.0, "-60"),
            ];
            for (db_t, label) in ticks {
                let ty = bot_y - db_to_fader_norm(db_t) * fader_track_h;
                painter.text(
                    Pos2::new(tick_x, ty),
                    egui::Align2::LEFT_CENTER,
                    label,
                    FontId::monospace(8.5),
                    Color32::from_rgb(20, 22, 26),
                );
            }
        }

        resp_l.union(resp_r)
    }

    pub(crate) fn draw_db_and_link_row(
        ui: &mut egui::Ui,
        id_salt: &str,
        strip_w: f32,
        atomics: &ChannelAtomics,
    ) {
        let row_h = 18.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::new(strip_w, row_h), Sense::hover());

        let db_l = bits_to_f32(atomics.fader_l_db.load(Ordering::Relaxed));
        let db_r = bits_to_f32(atomics.fader_r_db.load(Ordering::Relaxed));
        let linked = atomics.linked.load(Ordering::Relaxed);

        let box_w = 34.0;
        let lock_w = 15.0;
        let gap = ((strip_w - (box_w * 2.0 + lock_w)) / 4.0).max(2.0);

        let left_box = Rect::from_min_size(
            Pos2::new(rect.left() + gap, rect.top() + 1.0),
            Vec2::new(box_w, row_h - 2.0),
        );
        let lock_rect = Rect::from_min_size(
            Pos2::new(left_box.right() + gap, rect.top() + 1.0),
            Vec2::new(lock_w, row_h - 2.0),
        );
        let right_box = Rect::from_min_size(
            Pos2::new(lock_rect.right() + gap, rect.top() + 1.0),
            Vec2::new(box_w, row_h - 2.0),
        );

        let lock_resp = ui
            .interact(
                lock_rect,
                ui.id().with((id_salt, "fader_link_lock")),
                Sense::click(),
            )
            .on_hover_text(if linked {
                "Stereo Faders Linked (Click to unlock L/R)"
            } else {
                "Stereo Faders Unlocked (Click to link L/R)"
            });
        if lock_resp.clicked() {
            atomics.linked.store(!linked, Ordering::Relaxed);
        }

        let painter = ui.painter();

        for (b_rect, val) in [(left_box, db_l), (right_box, db_r)] {
            painter.rect_filled(b_rect, Rounding::same(2.0), Color32::from_rgb(16, 46, 56));
            painter.text(
                b_rect.center(),
                egui::Align2::CENTER_CENTER,
                format!("{:.1}", val),
                FontId::monospace(9.5),
                Color32::from_rgb(120, 235, 245),
            );
        }

        let lock_col = if linked {
            Color32::from_rgb(32, 72, 118)
        } else {
            Color32::from_rgb(80, 84, 92)
        };
        painter.rect_filled(lock_rect, Rounding::same(2.0), lock_col);
        painter.rect_stroke(
            lock_rect,
            Rounding::same(2.0),
            Stroke::new(1.0_f32, Color32::from_rgb(35, 38, 44)),
        );
        let body = Rect::from_center_size(
            Pos2::new(lock_rect.center().x, lock_rect.center().y + 2.2),
            Vec2::new(7.5, 5.5),
        );
        painter.rect_filled(body, Rounding::same(1.0), Color32::from_rgb(235, 240, 248));
        let shackle_x = if linked {
            lock_rect.center().x
        } else {
            lock_rect.center().x + 2.0
        };
        painter.circle_stroke(
            Pos2::new(shackle_x, lock_rect.center().y - 1.5),
            2.5,
            Stroke::new(1.2_f32, Color32::from_rgb(235, 240, 248)),
        );
    }

    // ========================================================================
    // RABIT-STYLE BORDERLESS TITLE BAR (LOGO + TABS + DRAG + WINDOW CONTROLS)
    // ========================================================================
    pub(crate) fn render_title_bar(&mut self, ctx: &egui::Context) {
        let pal = self.active_palette();
        let logo_tex = self.ensure_logo_texture(ctx);
        let bar_h = 32.0;

        egui::TopBottomPanel::top("rsynth_title_bar")
            .exact_height(bar_h)
            .frame(
                egui::Frame::none()
                    .fill(pal.bg)
                    .stroke(Stroke::new(1.0_f32, pal.border_subtle))
                    .inner_margin(egui::Margin::ZERO),
            )
            .show(ctx, |ui| {
                let bar_rect = ui.max_rect();
                ui.allocate_ui_with_layout(
                    Vec2::new(bar_rect.width(), bar_h),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.add_space(10.0);

                        // Brand logo + "rSynth" (draggable)
                        let brand_font = FontId::proportional(14.5);
                        let brand_galley = ui.painter().layout_no_wrap(
                            "rSynth".to_string(),
                            brand_font,
                            pal.text,
                        );
                        let logo_size = 20.0;
                        let logo_gap = 7.0;
                        let brand_w = logo_size + logo_gap + brand_galley.size().x + 16.0;
                        let (brand_r, brand_resp) =
                            ui.allocate_exact_size(Vec2::new(brand_w, bar_h), Sense::drag());
                        if brand_resp.drag_started_by(egui::PointerButton::Primary) {
                            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                        }
                        let mut x_cur = brand_r.left();
                        let img_rect = Rect::from_center_size(
                            Pos2::new(x_cur + logo_size * 0.5, bar_rect.center().y),
                            Vec2::splat(logo_size),
                        );
                        ui.painter().image(
                            logo_tex.id(),
                            img_rect,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                        x_cur += logo_size + logo_gap;
                        let text_pos =
                            Pos2::new(x_cur, bar_rect.center().y - brand_galley.size().y * 0.5);
                        ui.painter()
                            .galley(text_pos, brand_galley.clone(), pal.text);
                        ui.painter()
                            .galley(Pos2::new(text_pos.x + 0.4, text_pos.y), brand_galley, pal.text);

                        // Navigation tabs replacing Rabit's top-bar menus (full-height, top accent bar, vertically centered)
                        let tabs_scope = ui.allocate_ui_with_layout(
                            Vec2::new(ui.available_width(), bar_h),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                for (tab, label) in [
                                    (ActiveTab::Mixer, "Mixer"),
                                    (ActiveTab::Sf2Explorer, "SF"),
                                    (ActiveTab::MidiPlayer, "MIDI"),
                                    (ActiveTab::Config, "Config"),
                                ] {
                                    let active = self.active_tab == tab;
                                    let fg = if active { pal.text } else { pal.text_muted };
                                    let galley = ui.painter().layout_no_wrap(
                                        label.to_string(),
                                        FontId::proportional(13.0),
                                        fg,
                                    );
                                    let tab_w = (galley.size().x + 26.0).max(52.0);
                                    let (tab_r, tab_resp) = ui.allocate_exact_size(
                                        Vec2::new(tab_w, bar_h),
                                        Sense::click(),
                                    );
                                    if ui.is_rect_visible(tab_r) {
                                        let p = ui.painter();
                                        if active {
                                            p.rect_filled(tab_r, Rounding::ZERO, pal.surface);
                                            p.rect_filled(
                                                Rect::from_min_max(
                                                    tab_r.left_top(),
                                                    Pos2::new(tab_r.right(), tab_r.top() + 2.5),
                                                ),
                                                Rounding::ZERO,
                                                pal.accent,
                                            );
                                            p.rect_filled(
                                                Rect::from_min_max(
                                                    Pos2::new(tab_r.left(), tab_r.bottom() - 1.5),
                                                    tab_r.right_bottom(),
                                                ),
                                                Rounding::ZERO,
                                                pal.accent,
                                            );
                                        } else if tab_resp.hovered() {
                                            p.rect_filled(
                                                tab_r,
                                                Rounding::ZERO,
                                                Color32::from_rgba_unmultiplied(
                                                    pal.surface.r(),
                                                    pal.surface.g(),
                                                    pal.surface.b(),
                                                    150,
                                                ),
                                            );
                                        }
                                        let text_fg = if active || tab_resp.hovered() {
                                            pal.text
                                        } else {
                                            pal.text_muted
                                        };
                                        let pos = Pos2::new(
                                            tab_r.center().x - galley.size().x * 0.5,
                                            bar_rect.center().y - galley.size().y * 0.5 + 0.5,
                                        );
                                        p.galley(pos, galley.clone(), text_fg);
                                        if active {
                                            p.galley(Pos2::new(pos.x + 0.3, pos.y), galley, text_fg);
                                        }
                                    }
                                    if tab_resp.clicked() {
                                        self.active_tab = tab;
                                        if tab == ActiveTab::Config {
                                            self.refresh_audio_devices();
                                            self.refresh_midi_ports(false);
                                        }
                                    }
                                }
                            },
                        );
                        let tabs_right_x = tabs_scope.response.rect.right();

                        // Window control buttons right-aligned (Minimize, Close)
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;

                            let (close_r, close_resp) =
                                ui.allocate_exact_size(Vec2::new(40.0, bar_h), Sense::click());
                            if close_resp.hovered() {
                                ui.painter().rect_filled(
                                    close_r,
                                    Rounding::ZERO,
                                    Color32::from_rgb(0xDC, 0x26, 0x26),
                                );
                            }
                            draw_window_close_icon(
                                ui.painter(),
                                close_r.center(),
                                if close_resp.hovered() {
                                    Color32::WHITE
                                } else {
                                    pal.text
                                },
                            );
                            if close_resp.on_hover_text("Close").clicked() {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            }

                            let (min_r, min_resp) =
                                ui.allocate_exact_size(Vec2::new(38.0, bar_h), Sense::click());
                            if min_resp.hovered() {
                                ui.painter()
                                    .rect_filled(min_r, Rounding::ZERO, pal.surface);
                            }
                            draw_window_minimize_icon(ui.painter(), min_r.center(), pal.text);
                            if min_resp.on_hover_text("Minimize").clicked() {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                            }

                            // Remaining draggable center region displaying ONLY active profile/session name (blank if none)
                            let drag_w = (min_r.left() - tabs_right_x).max(0.0);
                            if drag_w > 8.0 {
                                let (drag_r, drag_resp) =
                                    ui.allocate_exact_size(Vec2::new(drag_w, bar_h), Sense::drag());
                                if drag_resp.drag_started_by(egui::PointerButton::Primary) {
                                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                                }
                                if let Some(s_name) = &self.session_name {
                                    if !s_name.trim().is_empty() {
                                        let tg = ui.painter().layout_no_wrap(
                                            s_name.clone(),
                                            FontId::proportional(12.0),
                                            pal.text_muted,
                                        );
                                        let cx = bar_rect.center().x.clamp(
                                            drag_r.left() + tg.size().x * 0.5 + 8.0,
                                            (drag_r.right() - tg.size().x * 0.5 - 8.0)
                                                .max(drag_r.left() + tg.size().x * 0.5 + 8.0),
                                        );
                                        let pos = Pos2::new(
                                            cx - tg.size().x * 0.5,
                                            bar_rect.center().y - tg.size().y * 0.5 + 0.5,
                                        );
                                        if drag_r.width() >= tg.size().x + 16.0 {
                                            ui.painter().galley(pos, tg, pal.text_muted);
                                        }
                                    }
                                }
                            }
                        });
                    },
                );
            });
    }

    // ========================================================================
    // TOP TOOLBAR (SOUNDFONT / SESSION / MIDI STATUS / SAMPLE RATE)
    // ========================================================================
    pub(crate) fn render_top_bar(&mut self, ctx: &egui::Context) {
        let pal = self.active_palette();
        let top_resp = egui::TopBottomPanel::top("top_bar")
            .exact_height(32.0)
            .frame(
                egui::Frame::none()
                    .fill(pal.header_bg)
                    .stroke(Stroke::new(1.0_f32, pal.border_subtle))
                    .inner_margin(egui::Margin::symmetric(8.0, 4.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;

                    let load_sf2_resp = modern_secondary_button(
                        ui,
                        &pal,
                        "Load .SF2/3",
                        Vec2::new(82.0, 22.0),
                    )
                    .on_hover_text(
                        "Left-click: Browse for SoundFont (.sf2 / .sf3)\nRight-click: Load built-in GeneralUser GS",
                    );
                    if load_sf2_resp.clicked() {
                        self.pending_file_dialog = Some(PendingFileDialog::LoadGlobalSf2);
                    }
                    load_sf2_resp.context_menu(|ui| {
                        if ui.button("Load built-in GeneralUser GS").clicked() {
                            self.load_embedded_generaluser_global();
                            ui.close_menu();
                        }
                    });

                    let sf2_label = self
                        .global_sf2_path
                        .as_deref()
                        .map(format_sf2_display_name)
                        .unwrap_or_else(|| "No .SF2/3 Loaded".to_string());
                    let sf2_lbl_resp = ui.label(
                        egui::RichText::new(sf2_label)
                            .size(11.5)
                            .color(pal.text_muted),
                    );
                    self.drop_zones.global_sf2_rect =
                        Some(load_sf2_resp.rect.union(sf2_lbl_resp.rect));

                    ui.separator();

                    if modern_secondary_button(ui, &pal, "Save Session", Vec2::new(86.0, 22.0))
                        .clicked()
                    {
                        self.pending_file_dialog = Some(PendingFileDialog::SaveSession);
                    }

                    if modern_secondary_button(ui, &pal, "Load Session", Vec2::new(86.0, 22.0))
                        .clicked()
                    {
                        self.pending_file_dialog = Some(PendingFileDialog::LoadSession);
                    }

                    if self.shared.debug.is_enabled() {
                        ui.separator();
                        let dbg_label = if self.show_debug_window {
                            "Debug Log •"
                        } else {
                            "Debug Log"
                        };
                        if modern_secondary_button(ui, &pal, dbg_label, Vec2::new(74.0, 22.0))
                            .clicked()
                        {
                            self.show_debug_window = !self.show_debug_window;
                        }
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new(format!("{} Hz", self.sample_rate as u32))
                                .size(11.5)
                                .strong()
                                .color(pal.lcd_text),
                        );

                        ui.separator();

                        let local_file_active = self.shared.midi_playing.load(Ordering::Relaxed)
                            || self.shared.midi_paused.load(Ordering::Relaxed);
                        let rabit_connected = self.shared.rabit_connected.load(Ordering::Relaxed);
                        let rabit_ignore = self.config.rabit_ignore_other_midi;
                        let hw_port_name = self
                            .selected_midi_port
                            .and_then(|idx| self.midi_port_names.get(idx))
                            .map(|s| s.as_str());

                        if local_file_active {
                            ui.label(
                                egui::RichText::new("MIDI: Local File")
                                    .size(11.0)
                                    .color(pal.lcd_text),
                            );
                        } else if rabit_connected && !rabit_ignore && hw_port_name.is_some() {
                            let dev_name = hw_port_name.unwrap_or("MIDI Device");
                            ui.label(
                                egui::RichText::new("MIDI: Mixed")
                                    .size(11.0)
                                    .color(pal.text_muted),
                            )
                            .on_hover_text(format!("Listening to {} and Rabit", dev_name));
                        } else if rabit_connected {
                            let tip = if rabit_ignore {
                                "Listening to Rabit Direct Link (ignoring other MIDI inputs)"
                            } else {
                                "Listening to Rabit Direct Link"
                            };
                            let prefix_col = pal.text_muted;
                            let rabit_col = Color32::from_rgb(0xE0, 0x28, 0xC0);
                            let font = FontId::proportional(11.0);
                            let prefix_galley = ui.painter().layout_no_wrap(
                                "MIDI: ".to_string(),
                                font.clone(),
                                prefix_col,
                            );
                            let rabit_galley = ui.painter().layout_no_wrap(
                                "Rabit".to_string(),
                                font,
                                rabit_col,
                            );
                            let total_w = prefix_galley.size().x + rabit_galley.size().x + 1.0;
                            let total_h = prefix_galley.size().y.max(rabit_galley.size().y);
                            let (rect, resp) =
                                ui.allocate_exact_size(Vec2::new(total_w, total_h), Sense::hover());
                            if ui.is_rect_visible(rect) {
                                let p = ui.painter();
                                p.galley(rect.min, prefix_galley.clone(), prefix_col);
                                let rx = rect.min.x + prefix_galley.size().x;
                                p.galley(
                                    Pos2::new(rx, rect.min.y),
                                    rabit_galley.clone(),
                                    rabit_col,
                                );
                                p.galley(
                                    Pos2::new(rx + 0.65, rect.min.y),
                                    rabit_galley,
                                    rabit_col,
                                );
                            }
                            resp.on_hover_text(tip);
                        } else if let Some(dev_name) = hw_port_name {
                            ui.label(
                                egui::RichText::new(format!("MIDI: {}", dev_name))
                                    .size(11.0)
                                    .color(pal.text_muted),
                            );
                        } else {
                            ui.label(
                                egui::RichText::new("MIDI: None")
                                    .size(11.0)
                                    .color(pal.text_muted),
                            );
                        }

                        let now_ms = self.shared.elapsed_ms();
                        let last_g_ms = self
                            .shared
                            .global_midi_activity_ms
                            .load(Ordering::Relaxed);
                        let g_active = !local_file_active
                            && last_g_ms > 0
                            && now_ms.saturating_sub(last_g_ms) < 130;
                        let (led_rect, _) =
                            ui.allocate_exact_size(Vec2::new(10.0, 10.0), Sense::hover());
                        ui.painter().circle_filled(
                            led_rect.center(),
                            4.2,
                            if g_active { pal.led_active } else { pal.led_idle },
                        );
                    });
                });
            });

        if let Some((frac, indeterminate)) = self.sf_load_progress() {
            let panel_rect = top_resp.response.rect;
            let bar_h = 2.0_f32;
            let y_bottom = panel_rect.bottom();
            let y_top = y_bottom - bar_h;
            let full_rect = egui::Rect::from_min_max(
                Pos2::new(panel_rect.left(), y_top),
                Pos2::new(panel_rect.right(), y_bottom),
            );
            let painter = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("sf_load_progress_bar"),
            ));
            let track_col = Color32::from_rgb(56, 20, 44);
            let magenta = Color32::from_rgb(0xF5, 0x28, 0xAF);
            painter.rect_filled(full_rect, Rounding::ZERO, track_col);
            let total_w = full_rect.width().max(1.0);
            if indeterminate {
                let seg_w = (total_w * 0.25).max(36.0);
                let t = (ctx.input(|i| i.time) * 1.1).fract() as f32;
                let x0 = full_rect.left() + (total_w + seg_w) * t - seg_w;
                let clamped_l = x0.max(full_rect.left());
                let clamped_r = (x0 + seg_w).min(full_rect.right());
                if clamped_r > clamped_l {
                    painter.rect_filled(
                        egui::Rect::from_min_max(
                            Pos2::new(clamped_l, y_top),
                            Pos2::new(clamped_r, y_bottom),
                        ),
                        Rounding::ZERO,
                        magenta,
                    );
                }
            } else {
                let fill_w = (total_w * frac.clamp(0.0, 1.0)).max(2.0);
                painter.rect_filled(
                    egui::Rect::from_min_max(
                        Pos2::new(full_rect.left(), y_top),
                        Pos2::new((full_rect.left() + fill_w).min(full_rect.right()), y_bottom),
                    ),
                    Rounding::ZERO,
                    magenta,
                );
            }
        }
    }

    // ========================================================================
    // BOTTOM TELEMETRY & MIDI PANIC STATUS BAR (SHARED BY ALL TABS)
    // ========================================================================
    pub(crate) fn render_bottom_status_bar(&mut self, ctx: &egui::Context) {
        self.telemetry.poll();
        let pal = self.active_palette();

        egui::TopBottomPanel::bottom("mixer_status_bar")
            .exact_height(26.0)
            .frame(
                egui::Frame::none()
                    .fill(pal.footer_bg)
                    .stroke(Stroke::new(1.0_f32, pal.border_subtle))
                    .inner_margin(egui::Margin::symmetric(10.0, 3.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    let poly = self.shared.active_polyphony.load(Ordering::Relaxed);
                    ui.label(
                        egui::RichText::new(format!("CPU: {:.1}%", self.telemetry.cpu_percent))
                            .size(11.0)
                            .monospace()
                            .color(pal.led_active),
                    );
                    ui.separator();
                    ui.label(
                        egui::RichText::new(format!("Memory: {:.1} MB", self.telemetry.ram_mb))
                            .size(11.0)
                            .monospace()
                            .color(pal.accent_hover),
                    );
                    ui.separator();
                    ui.label(
                        egui::RichText::new(format!("Polyphony: {} voices", poly))
                            .size(11.0)
                            .monospace()
                            .color(pal.text_muted),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(2.0);
                        if modern_danger_button(ui, &pal, "MIDI Panic", Vec2::new(72.0, 18.0))
                            .on_hover_text(
                                "Immediately silence all playing notes across all channels",
                            )
                            .clicked()
                        {
                            let _ = self.audio_tx.send(AudioCmd::AllNotesOff);
                        }
                    });
                });
            });
    }

    pub(crate) fn render_popups(&mut self, ctx: &egui::Context) {
        self.render_fx_popups(ctx);
        self.render_modal_popups(ctx);
    }
}
