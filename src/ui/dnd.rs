use std::path::{Path, PathBuf};

use eframe::egui::{self, Color32, FontId, Pos2, Rect, Rounding, Stroke, Vec2};

use crate::config::*;
use crate::vst::verify_static_vst2_dll;
use crate::RophSynthApp;

#[derive(Default)]
pub(crate) struct UiDropZones {
    pub(crate) global_sf2_rect: Option<Rect>,
    pub(crate) master_strip_rect: Option<Rect>,
    pub(crate) channel_strip_rects: [Option<Rect>; NUM_CHANNELS],
    pub(crate) midi_playlist_rect: Option<Rect>,
    pub(crate) channel_fx_window_rect: Option<Rect>,
    pub(crate) master_fx_window_rect: Option<Rect>,
    pub(crate) channel_vst_row_rects: Vec<(usize, Rect)>,
    pub(crate) master_vst_row_rects: Vec<(usize, Rect)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum DropFileKind {
    Sf2,
    MidiOrTbt,
    ValidVst2Dll,
    IgnoredDll,
    ReverbPreset,
    EqPreset,
    VstPreset,
    SessionJson,
    Unsupported,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum DropTarget {
    GlobalSf2,
    ChannelSf2(usize),
    ExplorerSf2,
    MidiPlayNow,
    MidiAddToPlaylist,
    ChannelVst(usize),
    MasterVst,
    ChannelReverbPreset(usize),
    ChannelEqPreset(usize),
    ChannelVstPreset(usize, Option<usize>),
    MasterVstPreset(Option<usize>),
    SessionJson,
}

impl RophSynthApp {
    pub(crate) fn classify_drop_path(&mut self, path: &Path) -> DropFileKind {
        let fname_lower = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let ext_lower = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        if matches!(ext_lower.as_str(), "sf2" | "sf3") {
            return DropFileKind::Sf2;
        }
        if matches!(ext_lower.as_str(), "mid" | "midi" | "tbt") {
            return DropFileKind::MidiOrTbt;
        }
        if fname_lower.ends_with(".reverb.json") || ext_lower == "vfxb" {
            return DropFileKind::ReverbPreset;
        }
        if fname_lower.ends_with(".eq.json") {
            return DropFileKind::EqPreset;
        }
        if fname_lower.ends_with(".vst.json") {
            return DropFileKind::VstPreset;
        }
        if ext_lower == "json" {
            return DropFileKind::SessionJson;
        }
        if ext_lower == "dll" {
            let is_vst = if let Some(&cached) = self.dll_vst_verify_cache.get(path) {
                cached
            } else {
                if self.dll_vst_verify_cache.len() > 128 {
                    self.dll_vst_verify_cache.clear();
                }
                let ok = verify_static_vst2_dll(path).is_ok();
                self.dll_vst_verify_cache.insert(path.to_path_buf(), ok);
                ok
            };
            return if is_vst {
                DropFileKind::ValidVst2Dll
            } else {
                DropFileKind::IgnoredDll
            };
        }
        DropFileKind::Unsupported
    }

    pub(crate) fn has_blocking_modal(&self) -> bool {
        self.prompt_restore_autosave.is_some()
            || self.prompt_resume_last_session.is_some()
            || self.prompt_unsaved_exit
            || self.prompt_missing_midi_output
            || self.prompt_debug_enabled
            || self.prompt_first_run_generaluser
    }

    pub(crate) fn resolve_drop_target(
        &self,
        kind: DropFileKind,
        pointer_pos: Option<Pos2>,
    ) -> Option<DropTarget> {
        if self.has_blocking_modal() {
            return None;
        }

        let pos_in = |rect_opt: Option<Rect>| -> bool {
            matches!((pointer_pos, rect_opt), (Some(p), Some(r)) if r.contains(p))
        };

        let in_master_fx = self.show_master_fx_drawer && pos_in(self.drop_zones.master_fx_window_rect);
        let in_channel_fx =
            self.open_fx_drawer_ch.is_some() && pos_in(self.drop_zones.channel_fx_window_rect);

        match kind {
            DropFileKind::IgnoredDll | DropFileKind::Unsupported => None,
            DropFileKind::ValidVst2Dll => {
                if in_master_fx {
                    return Some(DropTarget::MasterVst);
                }
                if in_channel_fx {
                    if let Some(ch) = self.open_fx_drawer_ch {
                        return Some(DropTarget::ChannelVst(ch));
                    }
                }
                if self.active_tab == ActiveTab::Mixer {
                    for ch in 0..NUM_CHANNELS {
                        if pos_in(self.drop_zones.channel_strip_rects[ch]) {
                            return Some(DropTarget::ChannelVst(ch));
                        }
                    }
                    if pos_in(self.drop_zones.master_strip_rect) {
                        return Some(DropTarget::MasterVst);
                    }
                }
                if pointer_pos.is_none() {
                    if let Some(ch) = self.open_fx_drawer_ch {
                        return Some(DropTarget::ChannelVst(ch));
                    }
                    if self.show_master_fx_drawer {
                        return Some(DropTarget::MasterVst);
                    }
                }
                None
            }
            DropFileKind::Sf2 => {
                if pos_in(self.drop_zones.global_sf2_rect) {
                    return Some(DropTarget::GlobalSf2);
                }
                match self.active_tab {
                    ActiveTab::Mixer => {
                        if !in_channel_fx && !in_master_fx {
                            for ch in 0..NUM_CHANNELS {
                                if pos_in(self.drop_zones.channel_strip_rects[ch]) {
                                    return Some(DropTarget::ChannelSf2(ch));
                                }
                            }
                        }
                        Some(DropTarget::GlobalSf2)
                    }
                    ActiveTab::Sf2Explorer => Some(DropTarget::ExplorerSf2),
                    ActiveTab::MidiPlayer => Some(DropTarget::GlobalSf2),
                    ActiveTab::Config => None,
                }
            }
            DropFileKind::MidiOrTbt => {
                if self.active_tab == ActiveTab::MidiPlayer
                    && pos_in(self.drop_zones.midi_playlist_rect)
                {
                    Some(DropTarget::MidiAddToPlaylist)
                } else {
                    Some(DropTarget::MidiPlayNow)
                }
            }
            DropFileKind::ReverbPreset => {
                if in_channel_fx {
                    if let Some(ch) = self.open_fx_drawer_ch {
                        return Some(DropTarget::ChannelReverbPreset(ch));
                    }
                }
                if self.active_tab == ActiveTab::Mixer && !in_master_fx {
                    for ch in 0..NUM_CHANNELS {
                        if pos_in(self.drop_zones.channel_strip_rects[ch]) {
                            return Some(DropTarget::ChannelReverbPreset(ch));
                        }
                    }
                }
                if let Some(ch) = self.open_fx_drawer_ch {
                    return Some(DropTarget::ChannelReverbPreset(ch));
                }
                None
            }
            DropFileKind::EqPreset => {
                if in_channel_fx {
                    if let Some(ch) = self.open_fx_drawer_ch {
                        return Some(DropTarget::ChannelEqPreset(ch));
                    }
                }
                if self.active_tab == ActiveTab::Mixer && !in_master_fx {
                    for ch in 0..NUM_CHANNELS {
                        if pos_in(self.drop_zones.channel_strip_rects[ch]) {
                            return Some(DropTarget::ChannelEqPreset(ch));
                        }
                    }
                }
                if let Some(ch) = self.open_fx_drawer_ch {
                    return Some(DropTarget::ChannelEqPreset(ch));
                }
                None
            }
            DropFileKind::VstPreset => {
                if in_master_fx {
                    let slot_hit = pointer_pos.and_then(|p| {
                        self.drop_zones
                            .master_vst_row_rects
                            .iter()
                            .find(|(_, r)| r.contains(p))
                            .map(|(idx, _)| *idx)
                    });
                    return Some(DropTarget::MasterVstPreset(slot_hit));
                }
                if in_channel_fx {
                    if let Some(ch) = self.open_fx_drawer_ch {
                        let slot_hit = pointer_pos.and_then(|p| {
                            self.drop_zones
                                .channel_vst_row_rects
                                .iter()
                                .find(|(_, r)| r.contains(p))
                                .map(|(idx, _)| *idx)
                        });
                        return Some(DropTarget::ChannelVstPreset(ch, slot_hit));
                    }
                }
                if self.active_tab == ActiveTab::Mixer && !in_master_fx && !in_channel_fx {
                    for ch in 0..NUM_CHANNELS {
                        if !self.channel_vst_ui[ch].is_empty()
                            && pos_in(self.drop_zones.channel_strip_rects[ch])
                        {
                            return Some(DropTarget::ChannelVstPreset(ch, None));
                        }
                    }
                    if !self.master_vst_ui.is_empty()
                        && pos_in(self.drop_zones.master_strip_rect)
                    {
                        return Some(DropTarget::MasterVstPreset(None));
                    }
                }
                None
            }
            DropFileKind::SessionJson => Some(DropTarget::SessionJson),
        }
    }

    fn describe_drop_highlight(
        &self,
        ctx: &egui::Context,
        target: DropTarget,
        file_count: usize,
    ) -> (Rect, Color32, String) {
        let screen = ctx.screen_rect();
        let main_rect = Rect::from_min_max(
            Pos2::new(screen.left() + 4.0, screen.top() + 34.0),
            Pos2::new(screen.right() - 4.0, screen.bottom() - 28.0),
        );
        let plural = if file_count > 1 {
            format!(" ({} files)", file_count)
        } else {
            String::new()
        };

        match target {
            DropTarget::GlobalSf2 => {
                let rect = self.drop_zones.global_sf2_rect.unwrap_or(main_rect);
                (
                    rect.expand(3.0),
                    Color32::from_rgb(72, 198, 245),
                    "Drop .SF2/.SF3 -> Global SoundFont".to_string(),
                )
            }
            DropTarget::ChannelSf2(ch) => {
                let rect = self.drop_zones.channel_strip_rects[ch].unwrap_or(main_rect);
                (
                    rect,
                    Color32::from_rgb(245, 178, 52),
                    format!("Drop .SF2/.SF3 -> Ch {:02}", ch + 1),
                )
            }
            DropTarget::ExplorerSf2 => (
                main_rect,
                Color32::from_rgb(72, 198, 245),
                "Drop .SF2/.SF3 -> SoundFont Explorer".to_string(),
            ),
            DropTarget::MidiAddToPlaylist => {
                let rect = self.drop_zones.midi_playlist_rect.unwrap_or(main_rect);
                (
                    rect,
                    Color32::from_rgb(70, 225, 145),
                    format!("Drop to Add to Playlist{}", plural),
                )
            }
            DropTarget::MidiPlayNow => (
                main_rect,
                Color32::from_rgb(70, 225, 145),
                format!("Drop to Open & Play MIDI / TabIt{}", plural),
            ),
            DropTarget::ChannelVst(ch) => {
                let rect = if self.open_fx_drawer_ch == Some(ch) {
                    self.drop_zones
                        .channel_fx_window_rect
                        .or(self.drop_zones.channel_strip_rects[ch])
                        .unwrap_or(main_rect)
                } else {
                    self.drop_zones.channel_strip_rects[ch].unwrap_or(main_rect)
                };
                (
                    rect,
                    Color32::from_rgb(225, 95, 130),
                    format!("Drop VST2 -> Ch {:02} FX{}", ch + 1, plural),
                )
            }
            DropTarget::MasterVst => {
                let rect = if self.show_master_fx_drawer {
                    self.drop_zones
                        .master_fx_window_rect
                        .or(self.drop_zones.master_strip_rect)
                        .unwrap_or(main_rect)
                } else {
                    self.drop_zones.master_strip_rect.unwrap_or(main_rect)
                };
                (
                    rect,
                    Color32::from_rgb(225, 95, 130),
                    format!("Drop VST2 -> Master FX{}", plural),
                )
            }
            DropTarget::ChannelReverbPreset(ch) => {
                let rect = if self.open_fx_drawer_ch == Some(ch) {
                    self.drop_zones
                        .channel_fx_window_rect
                        .or(self.drop_zones.channel_strip_rects[ch])
                        .unwrap_or(main_rect)
                } else {
                    self.drop_zones.channel_strip_rects[ch].unwrap_or(main_rect)
                };
                (
                    rect,
                    Color32::from_rgb(135, 195, 250),
                    format!("Drop Reverb Preset -> Ch {:02}", ch + 1),
                )
            }
            DropTarget::ChannelEqPreset(ch) => {
                let rect = if self.open_fx_drawer_ch == Some(ch) {
                    self.drop_zones
                        .channel_fx_window_rect
                        .or(self.drop_zones.channel_strip_rects[ch])
                        .unwrap_or(main_rect)
                } else {
                    self.drop_zones.channel_strip_rects[ch].unwrap_or(main_rect)
                };
                (
                    rect,
                    Color32::from_rgb(135, 225, 210),
                    format!("Drop EQ Preset -> Ch {:02}", ch + 1),
                )
            }
            DropTarget::ChannelVstPreset(ch, slot_opt) => {
                let slot_rect = slot_opt.and_then(|idx| {
                    self.drop_zones
                        .channel_vst_row_rects
                        .iter()
                        .find(|(i, _)| *i == idx)
                        .map(|(_, r)| *r)
                });
                let rect = if self.open_fx_drawer_ch == Some(ch) {
                    slot_rect
                        .or(self.drop_zones.channel_fx_window_rect)
                        .or(self.drop_zones.channel_strip_rects[ch])
                        .unwrap_or(main_rect)
                } else {
                    self.drop_zones.channel_strip_rects[ch].unwrap_or(main_rect)
                };
                (
                    rect,
                    Color32::from_rgb(235, 185, 85),
                    format!("Drop VST2 Preset -> Ch {:02}", ch + 1),
                )
            }
            DropTarget::MasterVstPreset(slot_opt) => {
                let slot_rect = slot_opt.and_then(|idx| {
                    self.drop_zones
                        .master_vst_row_rects
                        .iter()
                        .find(|(i, _)| *i == idx)
                        .map(|(_, r)| *r)
                });
                let rect = if self.show_master_fx_drawer {
                    slot_rect
                        .or(self.drop_zones.master_fx_window_rect)
                        .or(self.drop_zones.master_strip_rect)
                        .unwrap_or(main_rect)
                } else {
                    self.drop_zones.master_strip_rect.unwrap_or(main_rect)
                };
                (
                    rect,
                    Color32::from_rgb(235, 185, 85),
                    "Drop VST2 Preset -> Master FX".to_string(),
                )
            }
            DropTarget::SessionJson => (
                main_rect,
                Color32::from_rgb(125, 215, 248),
                "Drop to Load rSynth Session".to_string(),
            ),
        }
    }

    pub(crate) fn render_drag_and_drop_overlay(&mut self, ctx: &egui::Context) {
        if self.has_blocking_modal() {
            return;
        }

        let (hovered_paths, pointer_pos): (Vec<PathBuf>, Option<Pos2>) = ctx.input(|i| {
            let paths = i
                .raw
                .hovered_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect();
            let pos = i.pointer.hover_pos().or_else(|| i.pointer.latest_pos());
            (paths, pos)
        });

        let Some(first_path) = hovered_paths.first() else {
            return;
        };
        let kind = self.classify_drop_path(first_path);
        let Some(target) = self.resolve_drop_target(kind, pointer_pos) else {
            return;
        };

        let (rect, accent, label) =
            self.describe_drop_highlight(ctx, target, hovered_paths.len());
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new("rsynth_dnd_overlay"),
        ));

        let fill = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 34);
        painter.rect_filled(rect, Rounding::same(4.0), fill);
        painter.rect_stroke(rect, Rounding::same(4.0), Stroke::new(2.2_f32, accent));

        let galley = painter.layout_no_wrap(label, FontId::proportional(12.5), Color32::WHITE);
        let pad = Vec2::new(14.0, 8.0);
        let badge_size = galley.size() + pad;
        let badge_rect = Rect::from_center_size(rect.center(), badge_size);
        painter.rect_filled(
            badge_rect,
            Rounding::same(4.0),
            Color32::from_rgba_unmultiplied(14, 20, 28, 236),
        );
        painter.rect_stroke(badge_rect, Rounding::same(4.0), Stroke::new(1.5_f32, accent));
        painter.galley(badge_rect.min + pad * 0.5, galley, Color32::WHITE);
    }

    pub(crate) fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let (dropped_paths, pointer_pos): (Vec<PathBuf>, Option<Pos2>) = ctx.input(|i| {
            let paths = i
                .raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect();
            let pos = i.pointer.hover_pos().or_else(|| i.pointer.latest_pos());
            (paths, pos)
        });

        if dropped_paths.is_empty() || self.has_blocking_modal() {
            return;
        }

        let mut midi_batch: Vec<PathBuf> = Vec::new();
        let mut midi_target: Option<DropTarget> = None;

        for path in dropped_paths {
            let kind = self.classify_drop_path(&path);
            let Some(target) = self.resolve_drop_target(kind, pointer_pos) else {
                continue;
            };

            match target {
                DropTarget::GlobalSf2 => self.load_global_sf2_from_path(path),
                DropTarget::ChannelSf2(ch) => self.load_channel_custom_sf2(ch, path),
                DropTarget::ExplorerSf2 => self.load_explorer_sf2_from_path(path),
                DropTarget::MidiPlayNow | DropTarget::MidiAddToPlaylist => {
                    if midi_target.is_none() {
                        midi_target = Some(target);
                    }
                    midi_batch.push(path);
                }
                DropTarget::ChannelVst(ch) => {
                    self.load_channel_vst_from_path(ch, path, true);
                }
                DropTarget::MasterVst => {
                    self.load_master_vst_from_path(path, true);
                }
                DropTarget::ChannelReverbPreset(ch) => {
                    self.load_reverb_preset_from_path(ch, path);
                }
                DropTarget::ChannelEqPreset(ch) => {
                    self.load_eq_preset_from_path(ch, path);
                }
                DropTarget::ChannelVstPreset(ch, slot_opt) => {
                    self.load_channel_vst_preset_from_path(ch, slot_opt, path);
                }
                DropTarget::MasterVstPreset(slot_opt) => {
                    self.load_master_vst_preset_from_path(slot_opt, path);
                }
                DropTarget::SessionJson => {
                    self.load_session_from_path(path);
                }
            }
        }

        if !midi_batch.is_empty() {
            let play_now = matches!(midi_target, Some(DropTarget::MidiPlayNow));
            if play_now {
                self.active_tab = ActiveTab::MidiPlayer;
            }
            self.add_midi_files_to_playlist(midi_batch, play_now);
        }
    }
}
