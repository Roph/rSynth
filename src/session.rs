use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use crossbeam_channel::unbounded;
use serde::{Deserialize, Serialize};

use crate::config::*;
use crate::midi_engine::{AudioCmd, RepeatMode};
use crate::vst::{verify_static_vst2_dll, TrackVstSlot, VstCapturedState};
use crate::RophSynthApp;

pub(crate) fn default_reverb_feedback() -> f32 {
    0.75
}

pub(crate) fn default_eq_bands() -> Vec<f32> {
    vec![0.0; 12]
}

pub(crate) fn default_repeat_all() -> u32 {
    1
}

pub(crate) fn default_tempo_pct() -> f32 {
    100.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct AutosaveFileData {
    pub(crate) dirty: bool,
    #[serde(default)]
    pub(crate) source_session_path: Option<String>,
    #[serde(default)]
    pub(crate) source_session_name: Option<String>,
    pub(crate) session: MixerSessionData,
}

// ============================================================================
// PRESET & SESSION SERIALIZATION STRUCTURES
// ============================================================================
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct VstSlotSessionData {
    pub(crate) dll_path: String,
    pub(crate) bypassed: bool,
    #[serde(default)]
    pub(crate) state: Option<VstCapturedState>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct VstPresetFileData {
    pub(crate) vst_name: String,
    #[serde(default)]
    pub(crate) dll_path: Option<String>,
    pub(crate) state: VstCapturedState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ReverbPresetData {
    #[serde(default)]
    pub(crate) reverb_algo: u32,
    pub(crate) reverb_mix: f32,
    #[serde(default)]
    pub(crate) reverb_dry_db: f32,
    pub(crate) reverb_size: f32,
    pub(crate) reverb_width: f32,
    pub(crate) reverb_damp: f32,
    #[serde(default = "default_reverb_feedback")]
    pub(crate) reverb_feedback: f32,
}

/// Parses a VSampler `.vfxb` bank file (big-endian Steinberg VST2 FXB/FXP) and
/// strictly validates that it belongs to VSampler's Freeverb plugin (`vRps`).
/// Returns `(preset_name, ReverbPresetData)` entries using Freeverb's classic
/// `scalewet = 3.0` and `scaledry = 2.0` dB mapping.
pub(crate) fn parse_vsampler_reverb_vfxb(bytes: &[u8]) -> Result<Vec<(String, ReverbPresetData)>, String> {
    let read_u32_be = |off: usize| -> Result<u32, String> {
        let slice = bytes
            .get(off..off + 4)
            .ok_or_else(|| "Truncated .vfxb file header.".to_string())?;
        Ok(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
    };
    let read_f32_be = |off: usize| -> Result<f32, String> {
        Ok(f32::from_bits(read_u32_be(off)?))
    };

    if bytes.len() < 156 {
        return Err("File is too small to be a valid VSampler .vfxb bank.".to_string());
    }
    if &bytes[0..4] != b"CcnK" || &bytes[8..12] != b"FxBk" {
        return Err("File is not a valid VST2/VSampler FXB bank (.vfxb).".to_string());
    }
    let fx_id = &bytes[16..20];
    if fx_id != b"vRps" {
        let id_txt = String::from_utf8_lossy(fx_id);
        return Err(format!(
            "This .vfxb file is for VSampler effect '{}', not Reverb ('vRps').",
            id_txt
        ));
    }

    let num_programs = read_u32_be(24)? as usize;
    if num_programs == 0 || num_programs > 256 {
        return Err(format!(
            "Invalid program count ({}) in .vfxb reverb bank.",
            num_programs
        ));
    }

    let mut presets = Vec::with_capacity(num_programs);
    let mut pos = 156usize;
    for i in 0..num_programs {
        if pos + 56 > bytes.len() {
            return Err(format!("Unexpected end of .vfxb file at preset {}.", i));
        }
        if &bytes[pos..pos + 4] != b"CcnK" || &bytes[pos + 8..pos + 12] != b"FxCk" {
            return Err(format!(
                "Invalid preset chunk header at index {} in .vfxb file.",
                i
            ));
        }
        if &bytes[pos + 16..pos + 20] != b"vRps" {
            return Err(format!(
                "Preset {} in .vfxb file does not belong to VSampler Reverb ('vRps').",
                i
            ));
        }
        let byte_size = read_u32_be(pos + 4)? as usize;
        let num_params = read_u32_be(pos + 24)? as usize;
        if num_params != 6 {
            return Err(format!(
                "Unexpected parameter count ({}) in .vfxb reverb preset {} (expected 6).",
                num_params, i
            ));
        }
        let params_end = pos + 56 + num_params * 4;
        if params_end > bytes.len() {
            return Err(format!("Truncated parameter data in .vfxb preset {}.", i));
        }

        let name_slice = &bytes[pos + 28..pos + 56];
        let nul_pos = name_slice.iter().position(|&b| b == 0).unwrap_or(name_slice.len());
        let raw_name = String::from_utf8_lossy(&name_slice[..nul_pos]).trim().to_string();
        let name = if raw_name.is_empty() {
            format!("Preset {}", i + 1)
        } else {
            raw_name
        };

        let mut p = [0.0_f32; 6];
        for (idx, dst) in p.iter_mut().enumerate() {
            let v = read_f32_be(pos + 56 + idx * 4)?;
            if !v.is_finite() || !(-0.01..=1.01).contains(&v) {
                return Err(format!(
                    "Out-of-range parameter value ({}) in .vfxb preset '{}'.",
                    v, name
                ));
            }
            *dst = v.clamp(0.0, 1.0);
        }

        let wet_db = if p[3] <= 1.0e-4 {
            -60.0
        } else {
            (20.0 * (p[3] * 3.0).log10()).clamp(-60.0, 12.0)
        };
        let dry_db = if p[4] <= 1.0e-4 {
            -60.0
        } else {
            (20.0 * (p[4] * 2.0).log10()).clamp(-60.0, 12.0)
        };

        presets.push((
            name,
            ReverbPresetData {
                reverb_algo: 0, // Freeverb Studio Hall
                reverb_size: p[0],
                reverb_damp: p[1],
                reverb_width: p[2],
                reverb_mix: wet_db,
                reverb_dry_db: dry_db,
                reverb_feedback: p[5],
            },
        ));

        // VSampler leaves byteSize == 0 in its FXB/FXP headers, so advance by
        // the exact chunk payload size unless a standard non-zero size is given.
        pos = if byte_size == 0 {
            params_end
        } else {
            (pos + 8 + byte_size).max(params_end)
        };
    }

    Ok(presets)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct EqPresetData {
    #[serde(default)]
    pub(crate) eq_preamp_db: f32,
    #[serde(default = "default_eq_bands")]
    pub(crate) eq_bands_db: Vec<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ChannelSessionData {
    pub(crate) fader_l_db: f32,
    pub(crate) fader_r_db: f32,
    pub(crate) linked: bool,
    pub(crate) pan: f32,
    pub(crate) mute: bool,
    pub(crate) solo: bool,
    #[serde(default)]
    pub(crate) emphasis: bool,
    pub(crate) limiter: bool,
    pub(crate) fx_enabled: bool,
    #[serde(default = "default_true")]
    pub(crate) reverb_enabled: bool,
    #[serde(default)]
    pub(crate) reverb_algo: u32,
    pub(crate) reverb_mix: f32,
    #[serde(default)]
    pub(crate) reverb_dry_db: f32,
    pub(crate) reverb_size: f32,
    pub(crate) reverb_width: f32,
    pub(crate) reverb_damp: f32,
    #[serde(default = "default_reverb_feedback")]
    pub(crate) reverb_feedback: f32,
    #[serde(default = "default_true")]
    pub(crate) eq_enabled: bool,
    #[serde(default)]
    pub(crate) eq_preamp_db: f32,
    #[serde(default = "default_eq_bands")]
    pub(crate) eq_bands_db: Vec<f32>,
    #[serde(default)]
    pub(crate) custom_sf2_path: Option<String>,
    #[serde(default)]
    pub(crate) locked_preset: Option<(u16, u8)>,
    #[serde(default)]
    pub(crate) vsti_slot: Option<VstSlotSessionData>,
    #[serde(default)]
    pub(crate) vst_slots: Vec<VstSlotSessionData>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct MixerSessionData {
    pub(crate) global_sf2_path: Option<String>,
    pub(crate) master_fader_l_db: f32,
    pub(crate) master_fader_r_db: f32,
    pub(crate) master_linked: bool,
    pub(crate) master_pan: f32,
    pub(crate) master_mute: bool,
    pub(crate) master_limiter: bool,
    pub(crate) soft_limiter_mode: bool,
    pub(crate) cc_map: Vec<u8>,
    pub(crate) channels: Vec<ChannelSessionData>,
    #[serde(default)]
    pub(crate) master_vst_slots: Vec<VstSlotSessionData>,
    #[serde(default)]
    pub(crate) midi_playlist: Vec<String>,
    #[serde(default)]
    pub(crate) midi_selected_idx: Option<usize>,
    #[serde(default = "default_true")]
    pub(crate) midi_autoplay: bool,
    #[serde(default)]
    pub(crate) midi_shuffle: bool,
    #[serde(default = "default_repeat_all")]
    pub(crate) midi_repeat_mode: u32,
    #[serde(default = "default_tempo_pct")]
    pub(crate) midi_tempo_pct: f32,
    #[serde(default)]
    pub(crate) midi_key_shift: i32,
}

impl RophSynthApp {
    // ========================================================================
    // SESSION SNAPSHOT, AUTOSAVE, SAVE & LOAD
    // ========================================================================
    pub(crate) fn capture_session_data(&self) -> MixerSessionData {
        let (tx, rx) = unbounded();
        let _ = self.audio_tx.send(AudioCmd::CaptureAllVstStates { reply: tx });
        let (ch_vst_states, m_vst_states) = rx
            .recv_timeout(std::time::Duration::from_millis(250))
            .unwrap_or_default();
        let (vsti_tx, vsti_rx) = unbounded();
        let _ = self
            .audio_tx
            .send(AudioCmd::CaptureAllVstiStates { reply: vsti_tx });
        let ch_vsti_states = vsti_rx
            .recv_timeout(std::time::Duration::from_millis(250))
            .unwrap_or_default();

        let cc_map: Vec<u8> = (0..128)
            .map(|i| (self.shared.cc_map[i].load(Ordering::Relaxed) & 0x7F) as u8)
            .collect();

        let channels: Vec<ChannelSessionData> = (0..NUM_CHANNELS)
            .map(|ch| {
                let c = &self.shared.channels[ch];
                let state_lookup = ch_vst_states.get(ch);
                let vst_slots = self.channel_vst_ui[ch]
                    .iter()
                    .map(|v| {
                        let st = state_lookup
                            .and_then(|list| list.iter().find(|(id, _)| *id == v.id))
                            .map(|(_, s)| s.clone());
                        VstSlotSessionData {
                            dll_path: v.dll_path.to_string_lossy().to_string(),
                            bypassed: v.bypassed.load(Ordering::Relaxed),
                            state: st,
                        }
                    })
                    .collect();
                let eq_bands_db: Vec<f32> = (0..12)
                    .map(|b| bits_to_f32(c.eq_bands_db[b].load(Ordering::Relaxed)))
                    .collect();
                ChannelSessionData {
                    fader_l_db: bits_to_f32(c.fader_l_db.load(Ordering::Relaxed)),
                    fader_r_db: bits_to_f32(c.fader_r_db.load(Ordering::Relaxed)),
                    linked: c.linked.load(Ordering::Relaxed),
                    pan: bits_to_f32(c.pan.load(Ordering::Relaxed)),
                    mute: c.mute.load(Ordering::Relaxed),
                    solo: c.solo.load(Ordering::Relaxed),
                    emphasis: c.emphasis.load(Ordering::Relaxed),
                    limiter: c.limiter.load(Ordering::Relaxed),
                    fx_enabled: c.fx_enabled.load(Ordering::Relaxed),
                    reverb_enabled: c.reverb_enabled.load(Ordering::Relaxed),
                    reverb_algo: c.reverb_algo.load(Ordering::Relaxed),
                    reverb_mix: bits_to_f32(c.reverb_mix.load(Ordering::Relaxed)),
                    reverb_dry_db: bits_to_f32(c.reverb_dry_db.load(Ordering::Relaxed)),
                    reverb_size: bits_to_f32(c.reverb_size.load(Ordering::Relaxed)),
                    reverb_width: bits_to_f32(c.reverb_width.load(Ordering::Relaxed)),
                    reverb_damp: bits_to_f32(c.reverb_damp.load(Ordering::Relaxed)),
                    reverb_feedback: bits_to_f32(c.reverb_feedback.load(Ordering::Relaxed)),
                    eq_enabled: c.eq_enabled.load(Ordering::Relaxed),
                    eq_preamp_db: bits_to_f32(c.eq_preamp_db.load(Ordering::Relaxed)),
                    eq_bands_db,
                    custom_sf2_path: self.channel_custom_sf2_path[ch]
                        .as_ref()
                        .map(|p| p.to_string_lossy().to_string()),
                    locked_preset: self.channel_locked_preset[ch],
                    vsti_slot: self.channel_vsti_ui[ch].as_ref().map(|v| {
                        let st = ch_vsti_states
                            .get(ch)
                            .and_then(|opt| opt.as_ref())
                            .filter(|(id, _)| *id == v.id)
                            .map(|(_, s)| s.clone());
                        VstSlotSessionData {
                            dll_path: v.dll_path.to_string_lossy().to_string(),
                            bypassed: v.bypassed.load(Ordering::Relaxed),
                            state: st,
                        }
                    }),
                    vst_slots,
                }
            })
            .collect();

        let master_vst_slots = self
            .master_vst_ui
            .iter()
            .map(|v| {
                let st = m_vst_states
                    .iter()
                    .find(|(id, _)| *id == v.id)
                    .map(|(_, s)| s.clone());
                VstSlotSessionData {
                    dll_path: v.dll_path.to_string_lossy().to_string(),
                    bypassed: v.bypassed.load(Ordering::Relaxed),
                    state: st,
                }
            })
            .collect();

        let m = &self.shared.master;
        MixerSessionData {
            global_sf2_path: self
                .global_sf2_path
                .as_ref()
                .map(|p| p.to_string_lossy().to_string()),
            master_fader_l_db: bits_to_f32(m.fader_l_db.load(Ordering::Relaxed)),
            master_fader_r_db: bits_to_f32(m.fader_r_db.load(Ordering::Relaxed)),
            master_linked: m.linked.load(Ordering::Relaxed),
            master_pan: bits_to_f32(m.pan.load(Ordering::Relaxed)),
            master_mute: m.mute.load(Ordering::Relaxed),
            master_limiter: m.limiter.load(Ordering::Relaxed),
            soft_limiter_mode: self.shared.soft_limiter_mode.load(Ordering::Relaxed),
            cc_map,
            channels,
            master_vst_slots,
            midi_playlist: self
                .midi_playlist
                .iter()
                .map(|p| p.to_string_lossy().to_string())
                .collect(),
            midi_selected_idx: self.midi_selected_idx,
            midi_autoplay: self.midi_autoplay,
            midi_shuffle: self.midi_shuffle,
            midi_repeat_mode: self.midi_repeat_mode as u32,
            midi_tempo_pct: bits_to_f32(self.shared.midi_tempo_pct_bits.load(Ordering::Relaxed)),
            midi_key_shift: self.shared.midi_key_shift.load(Ordering::Relaxed),
        }
    }

    pub(crate) fn write_autosave_file(&self, dirty: bool) {
        if (!self.config.autosave_enabled || self.config.autosave_minutes == 0) && dirty {
            return;
        }
        let payload = AutosaveFileData {
            dirty,
            source_session_path: self
                .session_path
                .as_ref()
                .map(|p| p.to_string_lossy().to_string()),
            source_session_name: self.session_name.clone(),
            session: self.capture_session_data(),
        };
        if let Ok(json) = serde_json::to_string_pretty(&payload) {
            let _ = write_atomic(&AppConfig::autosave_path(), json.as_bytes());
        }
    }

    pub(crate) fn clear_autosave_dirty_flag(&self) {
        let p = AppConfig::autosave_path();
        if p.exists() {
            if let Ok(txt) = fs::read_to_string(&p) {
                if let Ok(mut auto_data) = serde_json::from_str::<AutosaveFileData>(&txt) {
                    auto_data.dirty = false;
                    if let Ok(json) = serde_json::to_string_pretty(&auto_data) {
                        let _ = write_atomic(&p, json.as_bytes());
                    }
                }
            }
        }
    }

    pub(crate) fn save_session_to_path(&mut self, path: PathBuf) -> bool {
        let data = self.capture_session_data();
        if let Ok(json) = serde_json::to_string_pretty(&data) {
            if write_atomic(&path, json.as_bytes()).is_ok() {
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Session")
                    .to_string();
                self.session_name = Some(stem);
                self.session_path = Some(path.clone());
                self.saved_session_snapshot = Some(json);

                AppConfig::populate_dir_if_empty(&mut self.config.last_session_dir, &path);
                self.config.last_session_path = Some(path.to_string_lossy().to_string());
                self.config.save();
                return true;
            }
        }
        false
    }

    pub(crate) fn apply_session_data(&mut self, data: &MixerSessionData) {
        if let Some(g_path) = &data.global_sf2_path {
            if g_path == EMBEDDED_GENERALUSER_ID {
                self.load_embedded_generaluser_global();
            } else {
                let p = PathBuf::from(g_path);
                if p.exists() {
                    self.load_global_sf2_from_path(p);
                }
            }
        }

        let m = &self.shared.master;
        m.fader_l_db
            .store(f32_to_bits(data.master_fader_l_db), Ordering::Relaxed);
        m.fader_r_db
            .store(f32_to_bits(data.master_fader_r_db), Ordering::Relaxed);
        m.linked.store(data.master_linked, Ordering::Relaxed);
        m.pan.store(f32_to_bits(data.master_pan), Ordering::Relaxed);
        m.mute.store(data.master_mute, Ordering::Relaxed);
        m.limiter.store(data.master_limiter, Ordering::Relaxed);
        self.shared
            .soft_limiter_mode
            .store(data.soft_limiter_mode, Ordering::Relaxed);

        for (i, dst) in data.cc_map.iter().enumerate().take(128) {
            self.shared.cc_map[i].store((*dst & 0x7F) as u32, Ordering::Relaxed);
        }

        self.unload_all_master_vsts();
        for v in &data.master_vst_slots {
            let p = PathBuf::from(&v.dll_path);
            if p.exists() && verify_static_vst2_dll(&p).is_ok() {
                let id = self.next_vst_id;
                self.next_vst_id += 1;
                let byp = Arc::new(AtomicBool::new(v.bypassed));
                if let Ok((mut slot, editor_opt)) =
                    TrackVstSlot::load(id, &p, self.sample_rate, Arc::clone(&byp))
                {
                    if let Some(st) = &v.state {
                        slot.apply_state(st);
                    }
                    let name = slot.name.clone();
                    if let Some(ed) = editor_opt {
                        self.vst_gui_manager.register_editor(id, name.clone(), ed);
                    }
                    self.master_vst_ui.push(UiVstInfo {
                        id,
                        name,
                        dll_path: p,
                        bypassed: byp,
                    });
                    let _ = self.audio_tx.send(AudioCmd::AddMasterVst { slot });
                }
            }
        }

        for (ch, ch_data) in data.channels.iter().enumerate().take(NUM_CHANNELS) {
            let c = &self.shared.channels[ch];
            c.fader_l_db
                .store(f32_to_bits(ch_data.fader_l_db), Ordering::Relaxed);
            c.fader_r_db
                .store(f32_to_bits(ch_data.fader_r_db), Ordering::Relaxed);
            c.linked.store(ch_data.linked, Ordering::Relaxed);
            c.pan.store(f32_to_bits(ch_data.pan), Ordering::Relaxed);
            c.mute.store(ch_data.mute, Ordering::Relaxed);
            c.solo.store(ch_data.solo, Ordering::Relaxed);
            c.emphasis.store(ch_data.emphasis, Ordering::Relaxed);
            c.limiter.store(ch_data.limiter, Ordering::Relaxed);
            c.fx_enabled.store(ch_data.fx_enabled, Ordering::Relaxed);
            c.reverb_enabled
                .store(ch_data.reverb_enabled, Ordering::Relaxed);
            c.reverb_algo
                .store(ch_data.reverb_algo, Ordering::Relaxed);
            c.reverb_mix
                .store(f32_to_bits(ch_data.reverb_mix), Ordering::Relaxed);
            c.reverb_dry_db
                .store(f32_to_bits(ch_data.reverb_dry_db), Ordering::Relaxed);
            c.reverb_size
                .store(f32_to_bits(ch_data.reverb_size), Ordering::Relaxed);
            c.reverb_width
                .store(f32_to_bits(ch_data.reverb_width), Ordering::Relaxed);
            c.reverb_damp
                .store(f32_to_bits(ch_data.reverb_damp), Ordering::Relaxed);
            c.reverb_feedback
                .store(f32_to_bits(ch_data.reverb_feedback), Ordering::Relaxed);
            c.eq_enabled.store(ch_data.eq_enabled, Ordering::Relaxed);
            c.eq_preamp_db
                .store(f32_to_bits(ch_data.eq_preamp_db), Ordering::Relaxed);
            for b in 0..12 {
                let g = ch_data.eq_bands_db.get(b).copied().unwrap_or(0.0);
                c.eq_bands_db[b].store(f32_to_bits(g), Ordering::Relaxed);
            }

            if let Some(c_sf2_str) = &ch_data.custom_sf2_path {
                if c_sf2_str == EMBEDDED_GENERALUSER_ID {
                    self.load_embedded_generaluser_channel(ch);
                } else {
                    let p = PathBuf::from(c_sf2_str);
                    if p.exists() {
                        self.load_channel_custom_sf2(ch, p);
                    } else {
                        self.revert_channel_custom_sf2(ch);
                    }
                }
            } else {
                self.revert_channel_custom_sf2(ch);
            }

            if let Some(lock) = ch_data.locked_preset {
                self.channel_locked_preset[ch] = Some(lock);
                let _ = self
                    .audio_tx
                    .send(AudioCmd::SetChannelLock { ch, lock: Some(lock) });
            } else {
                self.release_channel_lock(ch);
            }

            self.unload_channel_vsti(ch);
            if let Some(vi) = &ch_data.vsti_slot {
                let p = PathBuf::from(&vi.dll_path);
                if p.exists() && verify_static_vst2_dll(&p).is_ok() {
                    let id = self.next_vst_id;
                    self.next_vst_id += 1;
                    let byp = Arc::new(AtomicBool::new(vi.bypassed));
                    if let Ok((mut slot, editor_opt)) =
                        TrackVstSlot::load_instrument(id, &p, self.sample_rate, Arc::clone(&byp))
                    {
                        if let Some(st) = &vi.state {
                            slot.apply_state(st);
                        }
                        let name = slot.name.clone();
                        if let Some(ed) = editor_opt {
                            self.vst_gui_manager.register_editor(id, name.clone(), ed);
                        }
                        self.channel_vsti_ui[ch] = Some(UiVstInfo {
                            id,
                            name,
                            dll_path: p,
                            bypassed: byp,
                        });
                        let _ = self.audio_tx.send(AudioCmd::SetChannelVsti { ch, slot });
                    }
                }
            }

            self.unload_all_channel_vsts(ch);
            for v in &ch_data.vst_slots {
                let p = PathBuf::from(&v.dll_path);
                if p.exists() && verify_static_vst2_dll(&p).is_ok() {
                    let id = self.next_vst_id;
                    self.next_vst_id += 1;
                    let byp = Arc::new(AtomicBool::new(v.bypassed));
                    if let Ok((mut slot, editor_opt)) =
                        TrackVstSlot::load(id, &p, self.sample_rate, Arc::clone(&byp))
                    {
                        if let Some(st) = &v.state {
                            slot.apply_state(st);
                        }
                        let name = slot.name.clone();
                        if let Some(ed) = editor_opt {
                            self.vst_gui_manager.register_editor(id, name.clone(), ed);
                        }
                        self.channel_vst_ui[ch].push(UiVstInfo {
                            id,
                            name,
                            dll_path: p,
                            bypassed: byp,
                        });
                        let _ = self.audio_tx.send(AudioCmd::AddChannelVst { ch, slot });
                    }
                }
            }
        }

        // Restore MIDI Playlist & Player Settings
        self.midi_autoplay = data.midi_autoplay;
        self.midi_shuffle = data.midi_shuffle;
        self.midi_repeat_mode = RepeatMode::from_u32(data.midi_repeat_mode);
        self.shared.midi_tempo_pct_bits.store(
            f32_to_bits(data.midi_tempo_pct.clamp(25.0, 250.0)),
            Ordering::Relaxed,
        );
        self.shared
            .midi_key_shift
            .store(data.midi_key_shift.clamp(-24, 24), Ordering::Relaxed);

        self.midi_playlist = data
            .midi_playlist
            .iter()
            .map(PathBuf::from)
            .filter(|p| is_embedded_midi_path(p) || p.exists())
            .collect();
        self.midi_selected_idx = None;
        self.midi_loaded_song = None;
        let _ = self.audio_tx.send(AudioCmd::ClearMidiSong);

        if let Some(sel) = data.midi_selected_idx {
            if sel < self.midi_playlist.len() {
                self.load_midi_at_playlist_index(sel, false);
            }
        } else if !self.midi_playlist.is_empty() {
            self.load_midi_at_playlist_index(0, false);
        }
    }

    pub(crate) fn load_session_from_path(&mut self, path: PathBuf) {
        let Ok(text) = fs::read_to_string(&path) else {
            return;
        };
        let Ok(data) = serde_json::from_str::<MixerSessionData>(&text) else {
            return;
        };

        self.apply_session_data(&data);

        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Session")
            .to_string();
        self.session_name = Some(stem);
        self.session_path = Some(path.clone());
        if self.sf_active_loads.is_empty() {
            self.pending_session_snapshot = false;
            if let Ok(canonical_json) = serde_json::to_string_pretty(&self.capture_session_data()) {
                self.saved_session_snapshot = Some(canonical_json);
            }
        } else {
            self.pending_session_snapshot = true;
            if let Ok(canonical_json) = serde_json::to_string_pretty(&self.capture_session_data()) {
                self.saved_session_snapshot = Some(canonical_json);
            }
        }

        AppConfig::populate_dir_if_empty(&mut self.config.last_session_dir, &path);
        self.config.last_session_path = Some(path.to_string_lossy().to_string());
        self.config.save();
    }

    pub(crate) fn restore_from_autosave(&mut self, auto_data: AutosaveFileData) {
        self.apply_session_data(&auto_data.session);

        if let Some(src_path_str) = auto_data.source_session_path {
            let p = PathBuf::from(&src_path_str);
            if p.exists() {
                self.session_path = Some(p.clone());
                self.session_name = auto_data.source_session_name.or_else(|| {
                    p.file_stem()
                        .and_then(|s| s.to_str())
                        .map(|s| s.to_string())
                });
                if let Ok(disk_txt) = fs::read_to_string(&p) {
                    if let Ok(disk_data) = serde_json::from_str::<MixerSessionData>(&disk_txt) {
                        if let Ok(canonical) = serde_json::to_string_pretty(&disk_data) {
                            self.saved_session_snapshot = Some(canonical);
                        }
                    }
                }
            }
        }
        self.last_autosave_tick = Instant::now();
    }

    pub(crate) fn load_default_demo_session(&mut self) {
        let Ok(data) = serde_json::from_slice::<MixerSessionData>(EMBEDDED_DEMO_SESSION_JSON)
        else {
            show_windows_error_dialog(
                "Demo Session Error",
                "Failed to parse the embedded demo session.",
            );
            return;
        };

        self.apply_session_data(&data);
        self.midi_playlist = vec![PathBuf::from(EMBEDDED_DEMO_MIDI_ID)];
        self.active_tab = crate::ActiveTab::Mixer;
        self.session_path = None;
        self.session_name = Some("Kazenone (Demo)".to_string());
        self.load_midi_at_playlist_index(0, true);
        if self.sf_active_loads.is_empty() {
            self.pending_session_snapshot = false;
            if let Ok(canonical_json) = serde_json::to_string_pretty(&self.capture_session_data()) {
                self.saved_session_snapshot = Some(canonical_json);
            }
        } else {
            self.pending_session_snapshot = true;
            if let Ok(canonical_json) = serde_json::to_string_pretty(&self.capture_session_data()) {
                self.saved_session_snapshot = Some(canonical_json);
            }
        }
        self.last_autosave_tick = Instant::now();
    }

    pub(crate) fn has_unsaved_session_changes(&self) -> bool {
        let Some(saved) = &self.saved_session_snapshot else {
            return false;
        };
        if let Ok(current) = serde_json::to_string_pretty(&self.capture_session_data()) {
            current != *saved
        } else {
            false
        }
    }
}

/// Write `bytes` to a sibling temp file and rename it over `path`, so a crash
/// mid-write can never leave a truncated file behind.
pub(crate) fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut tmp_name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    tmp_name.push(".tmp");
    let tmp = path.with_file_name(tmp_name);
    let result = (|| {
        use std::io::Write;
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod atomic_write_tests {
    use super::write_atomic;

    #[test]
    fn write_atomic_replaces_file_and_leaves_no_tmp() {
        let dir = std::env::temp_dir().join(format!("rsynth_atomic_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("s.json");
        write_atomic(&p, b"one").unwrap();
        write_atomic(&p, b"two").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"two");
        assert!(!dir.join("s.json.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
