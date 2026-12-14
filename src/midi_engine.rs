use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;

use crossbeam_channel::{unbounded, Sender};
use hound::{SampleFormat, WavSpec, WavWriter};
use midly::{Format, MetaMessage, MidiMessage, Smf, Timing, TrackEventKind};
use rustysynth::{SoundFont, Synthesizer, SynthesizerSettings};
use serde::{Deserialize, Serialize};

use crate::config::*;
use crate::dsp::*;
use crate::tbt;
use crate::vst::{TrackVstSlot, VstCapturedState};

// ============================================================================
// STANDARD MIDI FILE (.MID) PARSER & SEQUENCER DATA STRUCTURES
// ============================================================================
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum RepeatMode {
    Off = 0,
    All = 1,
    Song = 2,
}

impl RepeatMode {
    pub(crate) fn from_u32(v: u32) -> Self {
        match v {
            1 => Self::All,
            2 => Self::Song,
            _ => Self::Off,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::All => "ALL",
            Self::Song => "SONG",
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) enum ParsedMidiPayload {
    Midi { status: u8, data1: u8, data2: u8 },
    Tempo { us_per_quarter: u32 },
}

#[derive(Debug, Clone)]
pub(crate) struct TimedMidiEvent {
    pub(crate) time_sec: f64,
    pub(crate) tick: u64,
    pub(crate) payload: ParsedMidiPayload,
}

#[derive(Debug, Clone)]
pub(crate) struct LoadedMidiSong {
    pub(crate) file_name: String,
    pub(crate) file_path: PathBuf,
    pub(crate) duration_sec: f64,
    pub(crate) initial_bpm: f32,
    pub(crate) ticks_per_beat: u32,
    pub(crate) events: Vec<TimedMidiEvent>,
}

pub(crate) fn parse_standard_midi_file(path: &Path) -> Result<LoadedMidiSong, String> {
    let is_tbt = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|ext| ext.eq_ignore_ascii_case("tbt"))
        .unwrap_or(false);

    let (bytes, tbt_title_opt) = if is_tbt {
        let converted = tbt::load_tbt_as_midi_bytes(path)?;
        let title_override = if !converted.metadata.title.trim().is_empty() {
            if !converted.metadata.artist.trim().is_empty() {
                Some(format!(
                    "{} - {}",
                    converted.metadata.artist.trim(),
                    converted.metadata.title.trim()
                ))
            } else {
                Some(converted.metadata.title.trim().to_string())
            }
        } else {
            None
        };
        (converted.midi_bytes, title_override)
    } else {
        let raw = fs::read(path).map_err(|e| format!("Failed to read MIDI file: {}", e))?;
        (raw, None)
    };

    let smf = Smf::parse(&bytes).map_err(|e| format!("Invalid Standard MIDI File: {}", e))?;

    let tpq = match smf.header.timing {
        Timing::Metrical(t) => t.as_int().max(1) as u32,
        Timing::Timecode(fps, subframe) => {
            let frames = fps.as_int().max(1) as u32;
            let subs = subframe.max(1) as u32;
            (frames * subs) / 2
        }
    };

    #[derive(Clone)]
    struct RawTickEvent {
        tick: u64,
        order: usize,
        payload: ParsedMidiPayload,
    }

    let mut raw_events: Vec<RawTickEvent> = Vec::new();
    let mut seq_counter = 0usize;

    for track in &smf.tracks {
        let mut abs_tick: u64 = 0;
        for ev in track {
            abs_tick += ev.delta.as_int() as u64;
            seq_counter += 1;
            match ev.kind {
                TrackEventKind::Midi { channel, message } => {
                    let ch = channel.as_int() & 0x0F;
                    let (status, d1, d2) = match message {
                        MidiMessage::NoteOff { key, vel } => {
                            (0x80 | ch, key.as_int() & 0x7F, vel.as_int() & 0x7F)
                        }
                        MidiMessage::NoteOn { key, vel } => {
                            (0x90 | ch, key.as_int() & 0x7F, vel.as_int() & 0x7F)
                        }
                        MidiMessage::Aftertouch { key, vel } => {
                            (0xA0 | ch, key.as_int() & 0x7F, vel.as_int() & 0x7F)
                        }
                        MidiMessage::Controller { controller, value } => {
                            (0xB0 | ch, controller.as_int() & 0x7F, value.as_int() & 0x7F)
                        }
                        MidiMessage::ProgramChange { program } => {
                            (0xC0 | ch, program.as_int() & 0x7F, 0)
                        }
                        MidiMessage::ChannelAftertouch { vel } => {
                            (0xD0 | ch, vel.as_int() & 0x7F, 0)
                        }
                        MidiMessage::PitchBend { bend } => {
                            let val = (bend.as_int() + 8192).clamp(0, 16383) as u16;
                            let lsb = (val & 0x7F) as u8;
                            let msb = ((val >> 7) & 0x7F) as u8;
                            (0xE0 | ch, lsb, msb)
                        }
                    };
                    raw_events.push(RawTickEvent {
                        tick: abs_tick,
                        order: seq_counter,
                        payload: ParsedMidiPayload::Midi {
                            status,
                            data1: d1,
                            data2: d2,
                        },
                    });
                }
                TrackEventKind::Meta(MetaMessage::Tempo(us)) => {
                    raw_events.push(RawTickEvent {
                        tick: abs_tick,
                        order: seq_counter,
                        payload: ParsedMidiPayload::Tempo {
                            us_per_quarter: us.as_int().max(1),
                        },
                    });
                }
                _ => {}
            }
        }
    }

    raw_events.sort_by_key(|e| (e.tick, e.order));

    let mut current_us_per_qn: u32 = 500_000;
    let mut initial_bpm: f32 = 120.0;
    let mut found_first_tempo = false;
    let mut prev_tick: u64 = 0;
    let mut current_sec: f64 = 0.0;

    let mut events = Vec::with_capacity(raw_events.len());
    for re in raw_events {
        let delta_ticks = re.tick.saturating_sub(prev_tick);
        if delta_ticks > 0 {
            let sec_per_tick = (current_us_per_qn as f64 / 1_000_000.0) / (tpq as f64);
            current_sec += (delta_ticks as f64) * sec_per_tick;
            prev_tick = re.tick;
        }
        if let ParsedMidiPayload::Tempo { us_per_quarter } = re.payload {
            current_us_per_qn = us_per_quarter;
            if !found_first_tempo {
                initial_bpm = (60_000_000.0 / (us_per_quarter as f32)).clamp(20.0, 400.0);
                found_first_tempo = true;
            }
        }
        events.push(TimedMidiEvent {
            time_sec: current_sec,
            tick: re.tick,
            payload: re.payload,
        });
    }

    let duration_sec = events.last().map(|e| e.time_sec + 0.25).unwrap_or(0.0);
    let file_name = tbt_title_opt.unwrap_or_else(|| {
        path.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("song.mid")
            .to_string()
    });

    if smf.header.format == Format::Sequential && events.is_empty() {
        return Err("MIDI file contains no playable events.".to_string());
    }

    Ok(LoadedMidiSong {
        file_name,
        file_path: path.to_path_buf(),
        duration_sec,
        initial_bpm,
        ticks_per_beat: tpq,
        events,
    })
}

pub(crate) fn format_mm_ss(sec: f64) -> String {
    let total = sec.max(0.0).floor() as u64;
    let mins = total / 60;
    let secs = total % 60;
    format!("{:02}:{:02}", mins, secs)
}

// ============================================================================
// SOUNDFONT METADATA, KEY-RANGE & ZONE-AWARE LOW-VELOCITY PROTECTION
// ============================================================================
#[derive(Clone, Debug)]
pub(crate) struct Sf2PresetMetadata {
    pub(crate) name: String,
    pub(crate) bank: u16,
    pub(crate) patch: u8,
    pub(crate) key_zones: Vec<(u8, u8)>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Sf2Catalog {
    pub(crate) banks: Vec<u16>,
    pub(crate) presets: HashMap<(u16, u8), Sf2PresetMetadata>,
}

impl Sf2Catalog {
    pub(crate) fn from_soundfont(sf2: &SoundFont) -> Self {
        let mut banks_set = BTreeSet::new();
        let mut presets = HashMap::new();
        let instruments = sf2.get_instruments();

        for preset in sf2.get_presets() {
            let bank = preset.get_bank_number().max(0) as u16;
            let patch = preset.get_patch_number().clamp(0, 127) as u8;
            banks_set.insert(bank);

            let mut zones: Vec<(u8, u8)> = Vec::new();
            for p_reg in preset.get_regions() {
                let p_lo = p_reg.get_key_range_start().clamp(0, 127) as u8;
                let p_hi = p_reg.get_key_range_end().clamp(0, 127) as u8;
                let inst_idx = p_reg.get_instrument_id();
                if inst_idx < instruments.len() {
                    let inst = &instruments[inst_idx];
                    for i_reg in inst.get_regions() {
                        let i_lo = i_reg.get_key_range_start().clamp(0, 127) as u8;
                        let i_hi = i_reg.get_key_range_end().clamp(0, 127) as u8;
                        let lo = p_lo.max(i_lo);
                        let hi = p_hi.min(i_hi);
                        if lo <= hi {
                            zones.push((lo, hi));
                        }
                    }
                } else if p_lo <= p_hi {
                    zones.push((p_lo, p_hi));
                }
            }

            zones.sort_by_key(|z| (z.0, z.1));
            zones.dedup();
            if zones.is_empty() {
                zones.push((0, 127));
            }

            presets.insert(
                (bank, patch),
                Sf2PresetMetadata {
                    name: preset.get_name().trim().to_string(),
                    bank,
                    patch,
                    key_zones: zones,
                },
            );
        }

        let mut banks: Vec<u16> = banks_set.into_iter().collect();
        if banks.is_empty() {
            banks.push(0);
        }

        Self { banks, presets }
    }
}

pub(crate) fn compute_zone_safe_velocity(
    sf2: &SoundFont,
    bank: u16,
    patch: u8,
    key: u8,
    raw_vel: u8,
) -> (u8, f32) {
    if raw_vel == 0 {
        return (0, 1.0);
    }

    let instruments = sf2.get_instruments();
    let Some(preset) = sf2
        .get_presets()
        .iter()
        .find(|p| p.get_bank_number() == bank as i32 && p.get_patch_number() == patch as i32)
        .or_else(|| {
            sf2.get_presets()
                .iter()
                .find(|p| p.get_bank_number() == 0 && p.get_patch_number() == patch as i32)
        })
    else {
        let min_v = 14u8;
        if raw_vel < min_v {
            let gain = (raw_vel as f32 / min_v as f32).powi(2);
            return (min_v, gain);
        }
        return (raw_vel, 1.0);
    };

    let mut max_zone_att_db = 0.0_f32;
    let mut strict_vel_cap = 127u8;
    let mut found_zone = false;

    for p_reg in preset.get_regions() {
        let p_klo = p_reg.get_key_range_start();
        let p_khi = p_reg.get_key_range_end();
        let p_vlo = p_reg.get_velocity_range_start();
        let p_vhi = p_reg.get_velocity_range_end();
        if (key as i32) < p_klo
            || (key as i32) > p_khi
            || (raw_vel as i32) < p_vlo
            || (raw_vel as i32) > p_vhi
        {
            continue;
        }
        let p_att = p_reg.get_initial_attenuation();
        let inst_idx = p_reg.get_instrument_id();
        if inst_idx < instruments.len() {
            let inst = &instruments[inst_idx];
            for i_reg in inst.get_regions() {
                let i_klo = i_reg.get_key_range_start();
                let i_khi = i_reg.get_key_range_end();
                let i_vlo = i_reg.get_velocity_range_start();
                let i_vhi = i_reg.get_velocity_range_end();
                if (key as i32) >= i_klo
                    && (key as i32) <= i_khi
                    && (raw_vel as i32) >= i_vlo
                    && (raw_vel as i32) <= i_vhi
                {
                    found_zone = true;
                    let zone_att = (p_att + i_reg.get_initial_attenuation()).max(0.0);
                    max_zone_att_db = max_zone_att_db.max(zone_att);
                    let zone_hi = p_vhi.min(i_vhi).clamp(1, 127) as u8;
                    strict_vel_cap = strict_vel_cap.min(zone_hi);
                }
            }
        }
    }

    if !found_zone {
        return (raw_vel, 1.0);
    }

    let allowed_vel_att = (58.0 - max_zone_att_db).max(6.0);
    let required_min_vel = (127.0 * 10.0_f32.powf(-allowed_vel_att / 40.0)).ceil() as u8;

    let target_vel = required_min_vel
        .min(strict_vel_cap)
        .max(raw_vel)
        .clamp(1, 127);

    if target_vel > raw_vel {
        let gain = (raw_vel as f32 / target_vel as f32).powi(2);
        (target_vel, gain)
    } else {
        (raw_vel, 1.0)
    }
}

pub(crate) fn inspect_sf2_note_zones(
    sf2: &SoundFont,
    bank: u16,
    patch: u8,
    key: u8,
    vel: u8,
) -> String {
    let instruments = sf2.get_instruments();
    let Some(preset) = sf2
        .get_presets()
        .iter()
        .find(|p| p.get_bank_number() == bank as i32 && p.get_patch_number() == patch as i32)
        .or_else(|| {
            sf2.get_presets()
                .iter()
                .find(|p| p.get_bank_number() == 0 && p.get_patch_number() == patch as i32)
        })
    else {
        return format!("No preset found for B{}:P{}", bank, patch);
    };

    let mut matches = Vec::new();
    for p_reg in preset.get_regions() {
        let p_klo = p_reg.get_key_range_start();
        let p_khi = p_reg.get_key_range_end();
        let p_vlo = p_reg.get_velocity_range_start();
        let p_vhi = p_reg.get_velocity_range_end();
        if (key as i32) < p_klo
            || (key as i32) > p_khi
            || (vel as i32) < p_vlo
            || (vel as i32) > p_vhi
        {
            continue;
        }
        let p_att = p_reg.get_initial_attenuation();
        let inst_idx = p_reg.get_instrument_id();
        if inst_idx < instruments.len() {
            let inst = &instruments[inst_idx];
            for i_reg in inst.get_regions() {
                let i_klo = i_reg.get_key_range_start();
                let i_khi = i_reg.get_key_range_end();
                let i_vlo = i_reg.get_velocity_range_start();
                let i_vhi = i_reg.get_velocity_range_end();
                if (key as i32) >= i_klo
                    && (key as i32) <= i_khi
                    && (vel as i32) >= i_vlo
                    && (vel as i32) <= i_vhi
                {
                    let i_att = i_reg.get_initial_attenuation();
                    let vel_att = if vel > 0 {
                        -40.0 * ((vel as f32) / 127.0).log10()
                    } else {
                        96.0
                    };
                    matches.push(format!(
                        "Inst='{}' velRange={}..{} presetAtt={:.1}dB instAtt={:.1}dB velAtt={:.1}dB totalAtt={:.1}dB",
                        inst.get_name().trim(),
                        i_vlo,
                        i_vhi,
                        p_att,
                        i_att,
                        vel_att,
                        p_att + i_att + vel_att
                    ));
                }
            }
        }
    }

    if matches.is_empty() {
        format!(
            "Preset '{}' (B{}:P{}) has NO matching zone for key={} vel={}",
            preset.get_name().trim(),
            bank,
            patch,
            key,
            vel
        )
    } else {
        format!(
            "Preset '{}' (B{}:P{}) matched {} zone(s): {}",
            preset.get_name().trim(),
            bank,
            patch,
            matches.len(),
            matches.join(" | ")
        )
    }
}

#[inline]
pub(crate) fn resolve_midi_bank(ch: usize, bank_msb: u8, bank_lsb: u8) -> u16 {
    if ch == 9 {
        128
    } else if bank_msb > 0 {
        bank_msb as u16
    } else {
        bank_lsb as u16
    }
}

pub(crate) fn lookup_preset_name(sf2: &SoundFont, bank: u16, patch: u8, ch: usize) -> String {
    if let Some(p) = sf2
        .get_presets()
        .iter()
        .find(|p| p.get_bank_number() == bank as i32 && p.get_patch_number() == patch as i32)
    {
        return p.get_name().trim().to_string();
    }
    if bank != 0 {
        if let Some(p) = sf2
            .get_presets()
            .iter()
            .find(|p| p.get_bank_number() == 0 && p.get_patch_number() == patch as i32)
        {
            return p.get_name().trim().to_string();
        }
    }
    if ch == 9 {
        "STANDARD".to_string()
    } else {
        format!("Piano {}", patch + 1)
    }
}

// ============================================================================
// AUDIO COMMANDS, DEFERRED FILE DIALOGS & UI SLOT METADATA
// ============================================================================
pub(crate) enum AudioCmd {
    LoadGlobalSf2 {
        sf2: Arc<SoundFont>,
    },
    LoadChannelSf2 {
        ch: usize,
        sf2: Option<Arc<SoundFont>>,
    },
    SetChannelLock {
        ch: usize,
        lock: Option<(u16, u8)>,
    },
    SetAuditionSf2 {
        sf2: Arc<SoundFont>,
        bank: u16,
        patch: u8,
    },
    AuditionNoteOn {
        key: i32,
        vel: i32,
    },
    AuditionNoteOff {
        key: i32,
    },
    AddChannelVst {
        ch: usize,
        slot: TrackVstSlot,
    },
    DetachChannelVst {
        ch: usize,
        slot_id: u64,
        reply: Sender<Option<TrackVstSlot>>,
    },
    MoveChannelVst {
        ch: usize,
        index: usize,
        delta: isize,
    },
    DetachAllChannelVsts {
        ch: usize,
        reply: Sender<Vec<TrackVstSlot>>,
    },
    CaptureChannelVstState {
        ch: usize,
        slot_id: u64,
        reply: Sender<Option<VstCapturedState>>,
    },
    ApplyChannelVstState {
        ch: usize,
        slot_id: u64,
        state: VstCapturedState,
    },
    AddMasterVst {
        slot: TrackVstSlot,
    },
    DetachMasterVst {
        slot_id: u64,
        reply: Sender<Option<TrackVstSlot>>,
    },
    MoveMasterVst {
        index: usize,
        delta: isize,
    },
    DetachAllMasterVsts {
        reply: Sender<Vec<TrackVstSlot>>,
    },
    CaptureMasterVstState {
        slot_id: u64,
        reply: Sender<Option<VstCapturedState>>,
    },
    ApplyMasterVstState {
        slot_id: u64,
        state: VstCapturedState,
    },
    CaptureAllVstStates {
        reply: Sender<(
            Vec<Vec<(u64, VstCapturedState)>>,
            Vec<(u64, VstCapturedState)>,
        )>,
    },
    StartRecording {
        path: PathBuf,
    },
    StopRecording {
        save_to: Option<PathBuf>,
    },
    AllNotesOff,
    ResetMidiEngineState,
    RabitDisconnectedPanic,

    // MIDI File Player Commands
    LoadMidiSong {
        song: Arc<LoadedMidiSong>,
        auto_play: bool,
    },
    ClearMidiSong,
    MidiPlay,
    MidiPause,
    MidiStop,
    MidiSeek {
        target_sec: f64,
    },
    SetMidiOutEnabled(bool),
}

// ============================================================================
// PER-CHANNEL SYNTH REBUILD HELPER
// ============================================================================
pub(crate) fn rebuild_channel_synth(
    ch: usize,
    synths_arr: &mut [Option<Synthesizer>; NUM_CHANNELS],
    g_sf2: &Option<Arc<SoundFont>>,
    c_sf2s: &[Option<Arc<SoundFont>>; NUM_CHANNELS],
    locked_arr: &[Option<(u16, u8)>; NUM_CHANNELS],
    b_msb: &[u8; NUM_CHANNELS],
    b_lsb: &[u8; NUM_CHANNELS],
    prog: &[u8; NUM_CHANNELS],
    shared_audio: &SharedMixerState,
    sample_rate_hz: f32,
) {
    let effective_sf2 = c_sf2s[ch].as_ref().or(g_sf2.as_ref());
    if let Some(sf2) = effective_sf2 {
        let settings = SynthesizerSettings::new(sample_rate_hz as i32);
        if let Ok(mut synth) = Synthesizer::new(sf2, &settings) {
            synth.set_master_volume(HEADROOM_BOOST);
            synth.process_midi_message(ch as i32, 0xB0, 7, 127);
            synth.process_midi_message(ch as i32, 0xB0, 11, 127);

            let (bank, p) = if let Some((lb, lp)) = locked_arr[ch] {
                (lb, lp)
            } else {
                (resolve_midi_bank(ch, b_msb[ch], b_lsb[ch]), prog[ch])
            };

            let msb = if bank == 128 { 128 } else { (bank & 0x7F) as i32 };
            let lsb = 0;
            synth.process_midi_message(ch as i32, 0xB0, 0, msb);
            synth.process_midi_message(ch as i32, 0xB0, 32, lsb);
            synth.process_midi_message(ch as i32, 0xC0, p as i32, 0);

            let name = lookup_preset_name(sf2, bank, p, ch);
            if let Ok(mut names) = shared_audio.preset_names.lock() {
                names[ch] = name;
            }
            if let Ok(mut bp) = shared_audio.channel_bank_patch.lock() {
                bp[ch] = (bank, p);
            }
            synths_arr[ch] = Some(synth);
        }
    } else {
        synths_arr[ch] = None;
        if let Ok(mut names) = shared_audio.preset_names.lock() {
            names[ch] = if ch == 9 {
                "STANDARD".to_string()
            } else {
                "Piano 1".to_string()
            };
        }
    }
}

// ============================================================================
// WINDOWS MIDI OUTPUT (WINMM) ENUMERATION & WORKER
// ============================================================================
#[repr(C)]
struct MidiOutCapsW {
    w_mid: u16,
    w_pid: u16,
    v_driver_version: u32,
    sz_pname: [u16; 32],
    w_technology: u16,
    w_voices: u16,
    w_notes: u16,
    w_channel_mask: u16,
    dw_support: u32,
}

pub(crate) fn enumerate_midi_output_devices() -> Vec<String> {
    #[link(name = "winmm")]
    extern "system" {
        fn midiOutGetNumDevs() -> u32;
        fn midiOutGetDevCapsW(uDeviceID: usize, pwoc: *mut MidiOutCapsW, cbwoc: u32) -> u32;
    }

    let mut names = Vec::new();
    let count = unsafe { midiOutGetNumDevs() };
    let cb = std::mem::size_of::<MidiOutCapsW>() as u32;
    for idx in 0..count {
        let mut caps: MidiOutCapsW = unsafe { std::mem::zeroed() };
        let res = unsafe { midiOutGetDevCapsW(idx as usize, &mut caps, cb) };
        if res == 0 {
            let end = caps
                .sz_pname
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(caps.sz_pname.len());
            let name = String::from_utf16_lossy(&caps.sz_pname[..end])
                .trim()
                .to_string();
            if !name.is_empty() {
                names.push(name);
            }
        }
    }
    names
}

pub(crate) enum MidiOutCmd {
    SetDevice(Option<String>),
    Open,
    Short(u8, u8, u8),
    Reset,
    Close,
}

pub(crate) struct WinMidiOut {
    pub(crate) handle: *mut std::ffi::c_void,
}

unsafe impl Send for WinMidiOut {}

impl WinMidiOut {
    pub(crate) fn open_device(preferred_name: Option<&str>) -> Result<Self, String> {
        #[link(name = "winmm")]
        extern "system" {
            fn midiOutGetNumDevs() -> u32;
            fn midiOutGetDevCapsW(uDeviceID: usize, pwoc: *mut MidiOutCapsW, cbwoc: u32) -> u32;
            fn midiOutOpen(
                lphmo: *mut *mut std::ffi::c_void,
                uDeviceID: u32,
                dwCallback: usize,
                dwInstance: usize,
                fdwOpen: u32,
            ) -> u32;
        }

        let mut handle: *mut std::ffi::c_void = std::ptr::null_mut();

        if let Some(target_name) = preferred_name.filter(|s| !s.trim().is_empty()) {
            let count = unsafe { midiOutGetNumDevs() };
            let cb = std::mem::size_of::<MidiOutCapsW>() as u32;
            let mut matched_idx: Option<u32> = None;
            for idx in 0..count {
                let mut caps: MidiOutCapsW = unsafe { std::mem::zeroed() };
                if unsafe { midiOutGetDevCapsW(idx as usize, &mut caps, cb) } == 0 {
                    let end = caps
                        .sz_pname
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(caps.sz_pname.len());
                    let name = String::from_utf16_lossy(&caps.sz_pname[..end])
                        .trim()
                        .to_string();
                    if name == target_name {
                        matched_idx = Some(idx);
                        break;
                    }
                }
            }
            let Some(dev_idx) = matched_idx else {
                return Err(format!("MIDI output device '{}' not found.", target_name));
            };
            let res = unsafe { midiOutOpen(&mut handle, dev_idx, 0, 0, 0) };
            if res == 0 && !handle.is_null() {
                return Ok(Self { handle });
            }
            return Err(format!(
                "Failed to open MIDI output device '{}' (err {})",
                target_name, res
            ));
        }

        let midi_mapper: u32 = u32::MAX;
        let res = unsafe { midiOutOpen(&mut handle, midi_mapper, 0, 0, 0) };
        if res == 0 && !handle.is_null() {
            return Ok(Self { handle });
        }
        let res_fallback = unsafe { midiOutOpen(&mut handle, 0, 0, 0, 0) };
        if res_fallback == 0 && !handle.is_null() {
            return Ok(Self { handle });
        }
        Err(format!(
            "Failed to open Windows default MIDI output device (err {} / {})",
            res, res_fallback
        ))
    }

    pub(crate) fn send_short(&self, status: u8, data1: u8, data2: u8) {
        #[link(name = "winmm")]
        extern "system" {
            fn midiOutShortMsg(hmo: *mut std::ffi::c_void, dwMsg: u32) -> u32;
        }
        let msg = (status as u32) | ((data1 as u32) << 8) | ((data2 as u32) << 16);
        unsafe {
            let _ = midiOutShortMsg(self.handle, msg);
        }
    }

    pub(crate) fn reset(&self) {
        #[link(name = "winmm")]
        extern "system" {
            fn midiOutReset(hmo: *mut std::ffi::c_void) -> u32;
        }
        unsafe {
            let _ = midiOutReset(self.handle);
        }
    }
}

impl Drop for WinMidiOut {
    fn drop(&mut self) {
        #[link(name = "winmm")]
        extern "system" {
            fn midiOutReset(hmo: *mut std::ffi::c_void) -> u32;
            fn midiOutClose(hmo: *mut std::ffi::c_void) -> u32;
        }
        unsafe {
            let _ = midiOutReset(self.handle);
            let _ = midiOutClose(self.handle);
        }
    }
}

pub(crate) fn spawn_midi_out_worker(shared: Arc<SharedMixerState>) -> Sender<MidiOutCmd> {
    let (tx, rx) = unbounded::<MidiOutCmd>();
    std::thread::spawn(move || {
        let mut dev: Option<WinMidiOut> = None;
        let mut selected_device: Option<String> = None;
        while let Ok(cmd) = rx.recv() {
            match cmd {
                MidiOutCmd::SetDevice(next_dev) => {
                    if selected_device != next_dev {
                        selected_device = next_dev;
                        if dev.is_some() || shared.midi_out_enabled.load(Ordering::Relaxed) {
                            dev = None;
                            match WinMidiOut::open_device(selected_device.as_deref()) {
                                Ok(opened) => {
                                    dev = Some(opened);
                                    if let Ok(mut err) = shared.midi_out_error.lock() {
                                        *err = None;
                                    }
                                }
                                Err(msg) => {
                                    if let Ok(mut err) = shared.midi_out_error.lock() {
                                        *err = Some(msg);
                                    }
                                }
                            }
                        } else if let Ok(mut err) = shared.midi_out_error.lock() {
                            *err = None;
                        }
                    }
                }
                MidiOutCmd::Open => {
                    if dev.is_none() {
                        match WinMidiOut::open_device(selected_device.as_deref()) {
                            Ok(opened) => {
                                dev = Some(opened);
                                if let Ok(mut err) = shared.midi_out_error.lock() {
                                    *err = None;
                                }
                            }
                            Err(msg) => {
                                if let Ok(mut err) = shared.midi_out_error.lock() {
                                    *err = Some(msg);
                                }
                            }
                        }
                    }
                }
                MidiOutCmd::Short(status, d1, d2) => {
                    if dev.is_none() {
                        match WinMidiOut::open_device(selected_device.as_deref()) {
                            Ok(opened) => {
                                dev = Some(opened);
                                if let Ok(mut err) = shared.midi_out_error.lock() {
                                    *err = None;
                                }
                            }
                            Err(msg) => {
                                if let Ok(mut err) = shared.midi_out_error.lock() {
                                    *err = Some(msg);
                                }
                            }
                        }
                    }
                    if let Some(d) = dev.as_ref() {
                        d.send_short(status, d1, d2);
                    }
                }
                MidiOutCmd::Reset => {
                    if let Some(d) = dev.as_ref() {
                        d.reset();
                    }
                }
                MidiOutCmd::Close => {
                    dev = None;
                    if let Ok(mut err) = shared.midi_out_error.lock() {
                        *err = None;
                    }
                }
            }
        }
    });
    tx
}

// ============================================================================
// REAL-TIME AUDIO THREAD DSP & SEQUENCER ENGINE
// ============================================================================
#[derive(Clone)]
pub(crate) struct SavedMidiChannelState {
    pub(crate) bank_msb: [u8; NUM_CHANNELS],
    pub(crate) bank_lsb: [u8; NUM_CHANNELS],
    pub(crate) program: [u8; NUM_CHANNELS],
    pub(crate) cc7_val: [u8; NUM_CHANNELS],
    pub(crate) cc11_val: [u8; NUM_CHANNELS],
}

#[derive(Clone, Copy)]
pub(crate) struct RecordedMidiEvent {
    pub(crate) sample_offset: u64,
    pub(crate) status: u8,
    pub(crate) data1: u8,
    pub(crate) data2: u8,
}

fn push_smf_vlq(mut val: u32, out: &mut Vec<u8>) {
    let mut buf = [0u8; 4];
    let mut idx = 0usize;
    buf[0] = (val & 0x7F) as u8;
    val >>= 7;
    while val > 0 && idx < 3 {
        idx += 1;
        buf[idx] = ((val & 0x7F) as u8) | 0x80;
        val >>= 7;
    }
    for i in (0..=idx).rev() {
        out.push(buf[i]);
    }
}

fn build_recorded_midi_smf(sample_rate: f32, events: &[RecordedMidiEvent]) -> Vec<u8> {
    let ppq: u16 = 480;
    let ticks_per_sec = 960.0_f64; // 120 BPM (500,000 us/qn) * 480 PPQ = 960 ticks/sec
    let sr = (sample_rate as f64).max(8000.0);

    let mut track: Vec<u8> = Vec::with_capacity(events.len() * 5 + 32);
    // Meta SetTempo: 500,000 us/quarter (120 BPM)
    track.extend_from_slice(&[0x00, 0xFF, 0x51, 0x03, 0x07, 0xA1, 0x20]);

    let mut last_tick: u64 = 0;
    for ev in events {
        let hi = ev.status & 0xF0;
        if hi < 0x80 || hi >= 0xF0 {
            continue;
        }
        let abs_tick = ((ev.sample_offset as f64 / sr) * ticks_per_sec).round() as u64;
        let abs_tick = abs_tick.max(last_tick);
        let delta = (abs_tick - last_tick).min(0x0FFF_FFFF) as u32;
        last_tick = abs_tick;

        push_smf_vlq(delta, &mut track);
        track.push(ev.status);
        track.push(ev.data1 & 0x7F);
        if !matches!(hi, 0xC0 | 0xD0) {
            track.push(ev.data2 & 0x7F);
        }
    }

    // Meta EndOfTrack
    track.extend_from_slice(&[0x00, 0xFF, 0x2F, 0x00]);

    let mut smf = Vec::with_capacity(14 + 8 + track.len());
    smf.extend_from_slice(b"MThd");
    smf.extend_from_slice(&6u32.to_be_bytes());
    smf.extend_from_slice(&0u16.to_be_bytes()); // Format 0
    smf.extend_from_slice(&1u16.to_be_bytes()); // 1 track
    smf.extend_from_slice(&ppq.to_be_bytes());

    smf.extend_from_slice(b"MTrk");
    smf.extend_from_slice(&(track.len() as u32).to_be_bytes());
    smf.extend_from_slice(&track);
    smf
}

pub(crate) struct AudioThreadDsp {
    pub(crate) sample_rate: f32,
    pub(crate) audio_rx: crossbeam_channel::Receiver<AudioCmd>,
    pub(crate) midi_rx: crossbeam_channel::Receiver<IncomingMidiEvent>,
    pub(crate) midi_out_tx: Sender<MidiOutCmd>,
    pub(crate) midi_out_enabled: bool,

    pub(crate) global_sf2: Option<Arc<SoundFont>>,
    pub(crate) custom_sf2: [Option<Arc<SoundFont>>; NUM_CHANNELS],
    pub(crate) locked_preset: [Option<(u16, u8)>; NUM_CHANNELS],
    pub(crate) synths: [Option<Synthesizer>; NUM_CHANNELS],
    pub(crate) audition_sf2: Option<Arc<SoundFont>>,
    pub(crate) audition_bank: u16,
    pub(crate) audition_patch: u8,
    pub(crate) audition_vel_trim: f32,
    pub(crate) audition_synth: Option<Synthesizer>,
    pub(crate) bank_msb: [u8; NUM_CHANNELS],
    pub(crate) bank_lsb: [u8; NUM_CHANNELS],
    pub(crate) program: [u8; NUM_CHANNELS],
    pub(crate) cc7_val: [u8; NUM_CHANNELS],
    pub(crate) cc11_val: [u8; NUM_CHANNELS],
    pub(crate) cc7_gain_smooth: [f32; NUM_CHANNELS],
    pub(crate) cc11_gain_smooth: [f32; NUM_CHANNELS],
    pub(crate) vel_trim_gain: [f32; NUM_CHANNELS],
    pub(crate) active_notes: [[bool; 128]; NUM_CHANNELS],
    pub(crate) rabit_active_notes: [[bool; 128]; NUM_CHANNELS],
    pub(crate) audition_notes: [bool; 128],
    pub(crate) debug_watch_ch: Option<(usize, u8, u8, u32)>,
    pub(crate) reverbs: [StereoReverb; NUM_CHANNELS],
    pub(crate) eqs: [StereoGraphicEq12; NUM_CHANNELS],
    pub(crate) channel_vsts: [Vec<TrackVstSlot>; NUM_CHANNELS],
    pub(crate) master_vsts: Vec<TrackVstSlot>,
    pub(crate) wav_writer: Option<WavWriter<std::io::BufWriter<File>>>,
    pub(crate) active_rec_path: Option<PathBuf>,
    pub(crate) rec_saw_local_midi: bool,
    pub(crate) rec_sample_cursor: u64,
    pub(crate) rec_sample_rate: f32,
    pub(crate) rec_events: Vec<RecordedMidiEvent>,
    pub(crate) ch_l: Vec<f32>,
    pub(crate) ch_r: Vec<f32>,
    pub(crate) aud_l: Vec<f32>,
    pub(crate) aud_r: Vec<f32>,
    pub(crate) mix_l: Vec<f32>,
    pub(crate) mix_r: Vec<f32>,
    pub(crate) out_scratch: Vec<f32>,
    pub(crate) stream_fade_in_rem: u32,
    pub(crate) stream_fade_in_total: u32,
    pub(crate) live_channel_state_backup: Option<SavedMidiChannelState>,

    // MIDI File Sequencer State inside Audio Thread
    pub(crate) midi_song: Option<Arc<LoadedMidiSong>>,
    pub(crate) midi_event_cursor: usize,
    pub(crate) midi_playhead_sec: f64,
    pub(crate) midi_playing: bool,
    pub(crate) midi_paused: bool,
    pub(crate) midi_active_us_per_qn: u32,
}

impl AudioThreadDsp {
    pub(crate) fn trigger_output_fade_in(&mut self, duration_ms: f32) {
        let total = ((self.sample_rate * (duration_ms.max(1.0) / 1000.0)).round() as u32).max(1);
        self.stream_fade_in_total = total;
        self.stream_fade_in_rem = total;
    }

    pub(crate) fn rebuild_audition_synth(&mut self) {
        self.audition_notes.fill(false);
        if let Some(sf2) = self.audition_sf2.as_ref() {
            let settings = SynthesizerSettings::new(self.sample_rate as i32);
            if let Ok(mut synth) = Synthesizer::new(sf2, &settings) {
                synth.set_master_volume(HEADROOM_BOOST);
                synth.process_midi_message(0, 0xB0, 7, 127);
                synth.process_midi_message(0, 0xB0, 11, 127);
                let msb = if self.audition_bank == 128 {
                    128
                } else {
                    (self.audition_bank & 0x7F) as i32
                };
                synth.process_midi_message(0, 0xB0, 0, msb);
                synth.process_midi_message(0, 0xB0, 32, 0);
                synth.process_midi_message(0, 0xC0, self.audition_patch as i32, 0);
                self.audition_synth = Some(synth);
            }
        } else {
            self.audition_synth = None;
        }
    }

    pub(crate) fn rebuild_all_channel_synths_quiet(&mut self, shared_audio: &SharedMixerState) {
        for ch in 0..NUM_CHANNELS {
            self.active_notes[ch].fill(false);
            rebuild_channel_synth(
                ch,
                &mut self.synths,
                &self.global_sf2,
                &self.custom_sf2,
                &self.locked_preset,
                &self.bank_msb,
                &self.bank_lsb,
                &self.program,
                shared_audio,
                self.sample_rate,
            );
        }
    }

    pub(crate) fn capture_live_channel_state_if_needed(&mut self) {
        if self.live_channel_state_backup.is_none() {
            self.live_channel_state_backup = Some(SavedMidiChannelState {
                bank_msb: self.bank_msb,
                bank_lsb: self.bank_lsb,
                program: self.program,
                cc7_val: self.cc7_val,
                cc11_val: self.cc11_val,
            });
        }
    }

    pub(crate) fn restore_live_channel_state(&mut self, shared_audio: &SharedMixerState) {
        let Some(saved) = self.live_channel_state_backup.take() else {
            return;
        };
        for ch in 0..NUM_CHANNELS {
            self.bank_msb[ch] = saved.bank_msb[ch];
            self.bank_lsb[ch] = saved.bank_lsb[ch];
            self.program[ch] = saved.program[ch];
            self.cc7_val[ch] = saved.cc7_val[ch];
            self.cc11_val[ch] = saved.cc11_val[ch];

            let target_cc7 = (self.cc7_val[ch] as f32 / 127.0).powi(2);
            let target_cc11 = (self.cc11_val[ch] as f32 / 127.0).powi(2);
            // Never snap gain upward onto lingering voices/tails
            self.cc7_gain_smooth[ch] = self.cc7_gain_smooth[ch].min(target_cc7);
            self.cc11_gain_smooth[ch] = self.cc11_gain_smooth[ch].min(target_cc11);

            if self.locked_preset[ch].is_none() {
                let bank = resolve_midi_bank(ch, self.bank_msb[ch], self.bank_lsb[ch]);
                if let Some(synth) = self.synths[ch].as_mut() {
                    let msb = if bank == 128 { 128 } else { (bank & 0x7F) as i32 };
                    synth.process_midi_message(ch as i32, 0xB0, 0, msb);
                    synth.process_midi_message(ch as i32, 0xB0, 32, 0);
                    synth.process_midi_message(ch as i32, 0xC0, self.program[ch] as i32, 0);
                }
                if let Some(sf2) = self.custom_sf2[ch].as_ref().or(self.global_sf2.as_ref()) {
                    let name = lookup_preset_name(sf2, bank, self.program[ch], ch);
                    if let Ok(mut names) = shared_audio.preset_names.try_lock() {
                        names[ch] = name;
                    }
                    if let Ok(mut bp) = shared_audio.channel_bank_patch.try_lock() {
                        bp[ch] = (bank, self.program[ch]);
                    }
                }
            }
        }
    }

    pub(crate) fn prepare_for_audio_stream_switch(&mut self, shared_audio: &SharedMixerState) {
        // Discard any external MIDI events that piled up while a previous stream was stalled
        while self.midi_rx.try_recv().is_ok() {}
        // Apply non-note configuration commands while discarding queued piano audition triggers
        let sr_hz = self.sample_rate;
        while let Ok(cmd) = self.audio_rx.try_recv() {
            self.apply_audio_cmd(shared_audio, cmd, sr_hz, true);
        }
        self.silence_all_synths_and_leds(shared_audio);
        self.rebuild_all_channel_synths_quiet(shared_audio);
        self.rebuild_audition_synth();
        self.reverbs = std::array::from_fn(|_| StereoReverb::new(sr_hz));
        self.ch_l.fill(0.0);
        self.ch_r.fill(0.0);
        self.aud_l.fill(0.0);
        self.aud_r.fill(0.0);
        self.mix_l.fill(0.0);
        self.mix_r.fill(0.0);
        self.out_scratch.fill(0.0);
        self.trigger_output_fade_in(45.0);
    }

    pub(crate) fn dispatch_midi_message(
        &mut self,
        shared_audio: &SharedMixerState,
        status: u8,
        data1: u8,
        data2: u8,
        from_file_sequencer: bool,
        midi_source: Option<MidiSource>,
    ) {
        let status_hi = status & 0xF0;
        let ch = (status & 0x0F) as usize;
        if ch >= NUM_CHANNELS {
            return;
        }

        let route_external_midi_out = from_file_sequencer && self.midi_out_enabled;

        let now_ms = shared_audio.elapsed_ms();
        if !from_file_sequencer {
            shared_audio
                .global_midi_activity_ms
                .store(now_ms, Ordering::Relaxed);
        }
        shared_audio.channels[ch]
            .midi_activity_ms
            .store(now_ms, Ordering::Relaxed);

        if status_hi == 0xB0 {
            let src_cc = (data1 & 0x7F) as usize;
            let bypass_remap = from_file_sequencer
                && shared_audio
                    .bypass_cc_remap_local_midi
                    .load(Ordering::Relaxed);
            let mapped_cc = if bypass_remap {
                src_cc as u8
            } else {
                (shared_audio.cc_map[src_cc].load(Ordering::Relaxed) & 0x7F) as u8
            };
            let val = data2 & 0x7F;

            if route_external_midi_out {
                let _ = self.midi_out_tx.send(MidiOutCmd::Short(
                    0xB0 | (ch as u8),
                    mapped_cc,
                    val,
                ));
            }

            if mapped_cc == 7 {
                self.cc7_val[ch] = val;
                if shared_audio.debug.is_enabled() {
                    shared_audio.debug.log(&format!(
                        "[MIDI CC] Ch{:02} srcCC={} -> CC7 val={}",
                        ch + 1,
                        src_cc,
                        val
                    ));
                }
                return;
            } else if mapped_cc == 11 {
                self.cc11_val[ch] = val;
                if shared_audio.debug.is_enabled() {
                    shared_audio.debug.log(&format!(
                        "[MIDI CC] Ch{:02} srcCC={} -> CC11 val={}",
                        ch + 1,
                        src_cc,
                        val
                    ));
                }
                return;
            } else if mapped_cc == 0 {
                self.bank_msb[ch] = val;
                if self.locked_preset[ch].is_some() {
                    return;
                }
                let bank = resolve_midi_bank(ch, self.bank_msb[ch], self.bank_lsb[ch]);
                if let Some(sf2) = self.custom_sf2[ch].as_ref().or(self.global_sf2.as_ref()) {
                    let name = lookup_preset_name(sf2, bank, self.program[ch], ch);
                    if let Ok(mut names) = shared_audio.preset_names.try_lock() {
                        names[ch] = name;
                    }
                    if let Ok(mut bp) = shared_audio.channel_bank_patch.try_lock() {
                        bp[ch] = (bank, self.program[ch]);
                    }
                }
            } else if mapped_cc == 32 {
                self.bank_lsb[ch] = val;
                if self.locked_preset[ch].is_some() {
                    return;
                }
                let bank = resolve_midi_bank(ch, self.bank_msb[ch], self.bank_lsb[ch]);
                if let Some(sf2) = self.custom_sf2[ch].as_ref().or(self.global_sf2.as_ref()) {
                    let name = lookup_preset_name(sf2, bank, self.program[ch], ch);
                    if let Ok(mut names) = shared_audio.preset_names.try_lock() {
                        names[ch] = name;
                    }
                    if let Ok(mut bp) = shared_audio.channel_bank_patch.try_lock() {
                        bp[ch] = (bank, self.program[ch]);
                    }
                }
            } else if mapped_cc == 120 || mapped_cc == 123 {
                self.active_notes[ch].fill(false);
                self.rabit_active_notes[ch].fill(false);
                shared_audio.channels[ch].clear_note_hits();
            }

            if let Some(synth) = self.synths[ch].as_mut() {
                synth.process_midi_message(ch as i32, 0xB0, mapped_cc as i32, val as i32);
            }
        } else if status_hi == 0xC0 {
            let prog = data1 & 0x7F;
            self.program[ch] = prog;
            if route_external_midi_out {
                let _ = self
                    .midi_out_tx
                    .send(MidiOutCmd::Short(0xC0 | (ch as u8), prog, 0));
            }
            if self.locked_preset[ch].is_some() {
                return;
            }
            if let Some(synth) = self.synths[ch].as_mut() {
                synth.process_midi_message(ch as i32, 0xC0, prog as i32, 0);
            }
            let bank = resolve_midi_bank(ch, self.bank_msb[ch], self.bank_lsb[ch]);
            if let Some(sf2) = self.custom_sf2[ch].as_ref().or(self.global_sf2.as_ref()) {
                let name = lookup_preset_name(sf2, bank, prog, ch);
                if let Ok(mut names) = shared_audio.preset_names.try_lock() {
                    names[ch] = name;
                }
                if let Ok(mut bp) = shared_audio.channel_bank_patch.try_lock() {
                    bp[ch] = (bank, prog);
                }
            }
        } else {
            let raw_key = (data1 & 0x7F) as i32;
            let d2 = data2 & 0x7F;
            let key_shift = if ch == 9 {
                0
            } else {
                shared_audio.midi_key_shift.load(Ordering::Relaxed)
            };
            let shifted_key = (raw_key + key_shift).clamp(0, 127) as usize;
            let mut synth_d2 = d2;

            if status_hi == 0x90 {
                self.active_notes[ch][shifted_key] = d2 > 0;
                if midi_source == Some(MidiSource::Rabit) {
                    self.rabit_active_notes[ch][shifted_key] = d2 > 0;
                }
                if d2 > 0 {
                    shared_audio.channels[ch].note_on_ms[shifted_key]
                        .store(now_ms, Ordering::Release);
                    shared_audio.channels[ch].note_off_ms[shifted_key]
                        .store(0, Ordering::Release);
                    shared_audio.channels[ch].note_is_on[shifted_key]
                        .store(true, Ordering::Release);

                    if !route_external_midi_out {
                        let (bank, patch) = if let Some((lb, lp)) = self.locked_preset[ch] {
                            (lb, lp)
                        } else {
                            (
                                resolve_midi_bank(ch, self.bank_msb[ch], self.bank_lsb[ch]),
                                self.program[ch],
                            )
                        };
                        if let Some(sf2) =
                            self.custom_sf2[ch].as_ref().or(self.global_sf2.as_ref())
                        {
                            let (safe_v, trim_g) = compute_zone_safe_velocity(
                                sf2,
                                bank,
                                patch,
                                shifted_key as u8,
                                d2,
                            );
                            synth_d2 = safe_v;
                            self.vel_trim_gain[ch] = trim_g;

                            if shared_audio.debug.is_enabled() && !from_file_sequencer {
                                let zone_info = inspect_sf2_note_zones(
                                    sf2,
                                    bank,
                                    patch,
                                    shifted_key as u8,
                                    d2,
                                );
                                shared_audio.debug.log(&format!(
                                    "[NOTE ON] Ch{:02} key={} rawVel={} -> synthVel={} trim={:.4} cc7={} cc11={} | {}",
                                    ch + 1,
                                    shifted_key,
                                    d2,
                                    synth_d2,
                                    trim_g,
                                    self.cc7_val[ch],
                                    self.cc11_val[ch],
                                    zone_info
                                ));
                                self.debug_watch_ch = Some((ch, shifted_key as u8, d2, 8));
                            }
                        }
                    }
                } else {
                    // NOTE ON with velocity 0 acts as NOTE OFF: begin fade-out now
                    if shared_audio.channels[ch].note_is_on[shifted_key].load(Ordering::Relaxed) {
                        shared_audio.channels[ch].note_off_ms[shifted_key]
                            .store(now_ms, Ordering::Release);
                        shared_audio.channels[ch].note_is_on[shifted_key]
                            .store(false, Ordering::Release);
                    }
                }
            } else if status_hi == 0x80 {
                self.active_notes[ch][shifted_key] = false;
                if midi_source == Some(MidiSource::Rabit) {
                    self.rabit_active_notes[ch][shifted_key] = false;
                }
                if shared_audio.channels[ch].note_is_on[shifted_key].load(Ordering::Relaxed) {
                    shared_audio.channels[ch].note_off_ms[shifted_key]
                        .store(now_ms, Ordering::Release);
                    shared_audio.channels[ch].note_is_on[shifted_key]
                        .store(false, Ordering::Release);
                }
            }

            let out_d1 = if status_hi == 0x90 || status_hi == 0x80 || status_hi == 0xA0 {
                shifted_key as u8
            } else {
                raw_key as u8
            };

            if route_external_midi_out {
                let any_solo = shared_audio
                    .channels
                    .iter()
                    .any(|c| c.solo.load(Ordering::Relaxed));
                let ch_muted = shared_audio.channels[ch].mute.load(Ordering::Relaxed)
                    || (any_solo && !shared_audio.channels[ch].solo.load(Ordering::Relaxed));
                if !(status_hi == 0x90 && d2 > 0 && ch_muted) {
                    let out_d2 = if status_hi == 0xD0 { 0 } else { d2 };
                    let _ = self.midi_out_tx.send(MidiOutCmd::Short(
                        status_hi | (ch as u8),
                        out_d1,
                        out_d2,
                    ));
                }
            } else if let Some(synth) = self.synths[ch].as_mut() {
                synth.process_midi_message(
                    ch as i32,
                    status_hi as i32,
                    out_d1 as i32,
                    synth_d2 as i32,
                );
            }
        }
    }

    pub(crate) fn silence_all_synths(&mut self) {
        for ch in 0..NUM_CHANNELS {
            self.active_notes[ch].fill(false);
            self.rabit_active_notes[ch].fill(false);
            if let Some(synth) = self.synths[ch].as_mut() {
                synth.note_off_all(true);
            }
        }
        self.audition_notes.fill(false);
        if let Some(synth) = self.audition_synth.as_mut() {
            synth.note_off_all(true);
        }
    }

    pub(crate) fn silence_all_synths_and_leds(&mut self, shared_audio: &SharedMixerState) {
        self.silence_all_synths();
        shared_audio.clear_all_note_hits();
        if self.midi_out_enabled {
            let _ = self.midi_out_tx.send(MidiOutCmd::Reset);
        }
    }

    pub(crate) fn seek_midi_song(&mut self, shared_audio: &SharedMixerState, target_sec: f64) {
        self.capture_live_channel_state_if_needed();
        self.silence_all_synths_and_leds(shared_audio);
        self.rebuild_all_channel_synths_quiet(shared_audio);

        let bypass_remap = shared_audio
            .bypass_cc_remap_local_midi
            .load(Ordering::Relaxed);
        if bypass_remap {
            for ch in 0..NUM_CHANNELS {
                self.cc7_val[ch] = 127;
                self.cc11_val[ch] = 127;
            }
        }

        let Some(song) = self.midi_song.clone() else {
            self.midi_playhead_sec = 0.0;
            self.midi_event_cursor = 0;
            shared_audio
                .midi_pos_sec_bits
                .store(f64_to_bits(0.0), Ordering::Relaxed);
            return;
        };

        let clamped = target_sec.clamp(0.0, song.duration_sec);
        self.midi_playhead_sec = clamped;
        self.midi_active_us_per_qn =
            (60_000_000.0 / song.initial_bpm.max(20.0)).round() as u32;
        let mut cursor = 0usize;
        while cursor < song.events.len() && song.events[cursor].time_sec < clamped {
            match song.events[cursor].payload {
                ParsedMidiPayload::Tempo { us_per_quarter } => {
                    self.midi_active_us_per_qn = us_per_quarter;
                }
                ParsedMidiPayload::Midi {
                    status,
                    data1,
                    data2,
                } => {
                    let hi = status & 0xF0;
                    if hi != 0x90 && hi != 0x80 && hi != 0xA0 {
                        self.dispatch_midi_message(shared_audio, status, data1, data2, true, None);
                    }
                }
            }
            cursor += 1;
        }

        // Pre-seed initial CC7 / CC11 at or right after start/seek so first notes never blast at 1.0
        let mut seen_cc7 = [false; NUM_CHANNELS];
        let mut seen_cc11 = [false; NUM_CHANNELS];
        let mut peek = cursor;
        while peek < song.events.len() && song.events[peek].time_sec <= clamped + 0.005 {
            if let ParsedMidiPayload::Midi {
                status,
                data1,
                data2,
            } = song.events[peek].payload
            {
                if (status & 0xF0) == 0xB0 {
                    let ch = (status & 0x0F) as usize;
                    if ch < NUM_CHANNELS {
                        let src_cc = (data1 & 0x7F) as usize;
                        let mapped_cc = if bypass_remap {
                            src_cc as u8
                        } else {
                            (shared_audio.cc_map[src_cc].load(Ordering::Relaxed) & 0x7F) as u8
                        };
                        let val = data2 & 0x7F;
                        if mapped_cc == 7 && !seen_cc7[ch] {
                            self.cc7_val[ch] = val;
                            seen_cc7[ch] = true;
                        } else if mapped_cc == 11 && !seen_cc11[ch] {
                            self.cc11_val[ch] = val;
                            seen_cc11[ch] = true;
                        }
                    }
                }
            }
            peek += 1;
        }

        for ch in 0..NUM_CHANNELS {
            self.cc7_gain_smooth[ch] = (self.cc7_val[ch] as f32 / 127.0).powi(2);
            self.cc11_gain_smooth[ch] = (self.cc11_val[ch] as f32 / 127.0).powi(2);
        }

        self.midi_event_cursor = cursor;
        shared_audio
            .midi_pos_sec_bits
            .store(f64_to_bits(self.midi_playhead_sec), Ordering::Relaxed);
        self.trigger_output_fade_in(12.0);
    }

    pub(crate) fn update_sample_rate(&mut self, shared_audio: &SharedMixerState, new_sr: f32) {
        if (self.sample_rate - new_sr).abs() <= 0.5 {
            return;
        }
        self.sample_rate = new_sr;
        self.reverbs = std::array::from_fn(|_| StereoReverb::new(new_sr));
        for eq in &mut self.eqs {
            eq.sample_rate = new_sr;
            eq.last_gains_db = [f32::NAN; 12];
        }
        self.rebuild_all_channel_synths_quiet(shared_audio);
        for ch in 0..NUM_CHANNELS {
            for slot in &mut self.channel_vsts[ch] {
                slot.set_sample_rate(new_sr);
            }
        }
        for slot in &mut self.master_vsts {
            slot.set_sample_rate(new_sr);
        }
        self.rebuild_audition_synth();
    }

    fn apply_audio_cmd(
        &mut self,
        shared_audio: &SharedMixerState,
        cmd: AudioCmd,
        sr_hz: f32,
        skip_audition_notes: bool,
    ) {
        match cmd {
            AudioCmd::LoadGlobalSf2 { sf2 } => {
                self.global_sf2 = Some(Arc::clone(&sf2));
                for ch in 0..NUM_CHANNELS {
                    if self.custom_sf2[ch].is_none() {
                        self.active_notes[ch].fill(false);
                        rebuild_channel_synth(
                            ch,
                            &mut self.synths,
                            &self.global_sf2,
                            &self.custom_sf2,
                            &self.locked_preset,
                            &self.bank_msb,
                            &self.bank_lsb,
                            &self.program,
                            shared_audio,
                            sr_hz,
                        );
                    }
                }
            }
            AudioCmd::LoadChannelSf2 { ch, sf2 } => {
                if ch < NUM_CHANNELS {
                    self.custom_sf2[ch] = sf2;
                    self.active_notes[ch].fill(false);
                    rebuild_channel_synth(
                        ch,
                        &mut self.synths,
                        &self.global_sf2,
                        &self.custom_sf2,
                        &self.locked_preset,
                        &self.bank_msb,
                        &self.bank_lsb,
                        &self.program,
                        shared_audio,
                        sr_hz,
                    );
                }
            }
            AudioCmd::SetChannelLock { ch, lock } => {
                if ch < NUM_CHANNELS {
                    self.locked_preset[ch] = lock;
                    self.active_notes[ch].fill(false);
                    rebuild_channel_synth(
                        ch,
                        &mut self.synths,
                        &self.global_sf2,
                        &self.custom_sf2,
                        &self.locked_preset,
                        &self.bank_msb,
                        &self.bank_lsb,
                        &self.program,
                        shared_audio,
                        sr_hz,
                    );
                }
            }
            AudioCmd::SetAuditionSf2 { sf2, bank, patch } => {
                self.audition_sf2 = Some(Arc::clone(&sf2));
                self.audition_bank = bank;
                self.audition_patch = patch;
                self.rebuild_audition_synth();
            }
            AudioCmd::AuditionNoteOn { key, vel } => {
                if skip_audition_notes {
                    return;
                }
                if let Some(synth) = self.audition_synth.as_mut() {
                    let raw_v = vel.clamp(0, 127) as u8;
                    let (safe_v, trim) = if let Some(sf2) = &self.audition_sf2 {
                        compute_zone_safe_velocity(
                            sf2,
                            self.audition_bank,
                            self.audition_patch,
                            key.clamp(0, 127) as u8,
                            raw_v,
                        )
                    } else {
                        (raw_v, 1.0)
                    };
                    self.audition_vel_trim = trim;
                    synth.note_on(0, key, safe_v as i32);
                    if (0..128).contains(&key) {
                        self.audition_notes[key as usize] = raw_v > 0;
                    }
                }
            }
            AudioCmd::AuditionNoteOff { key } => {
                if skip_audition_notes {
                    return;
                }
                if let Some(synth) = self.audition_synth.as_mut() {
                    synth.note_off(0, key);
                    if (0..128).contains(&key) {
                        self.audition_notes[key as usize] = false;
                    }
                }
            }
            AudioCmd::AddChannelVst { ch, slot } => {
                if ch < NUM_CHANNELS {
                    self.channel_vsts[ch].push(slot);
                }
            }
            AudioCmd::DetachChannelVst { ch, slot_id, reply } => {
                let detached = if ch < NUM_CHANNELS {
                    self.channel_vsts[ch]
                        .iter()
                        .position(|s| s.id == slot_id)
                        .map(|pos| self.channel_vsts[ch].remove(pos))
                } else {
                    None
                };
                let _ = reply.send(detached);
            }
            AudioCmd::MoveChannelVst { ch, index, delta } => {
                if ch < NUM_CHANNELS && index < self.channel_vsts[ch].len() {
                    let new_idx = index as isize + delta;
                    if new_idx >= 0 && (new_idx as usize) < self.channel_vsts[ch].len() {
                        self.channel_vsts[ch].swap(index, new_idx as usize);
                    }
                }
            }
            AudioCmd::DetachAllChannelVsts { ch, reply } => {
                let drained = if ch < NUM_CHANNELS {
                    std::mem::take(&mut self.channel_vsts[ch])
                } else {
                    Vec::new()
                };
                let _ = reply.send(drained);
            }
            AudioCmd::CaptureChannelVstState { ch, slot_id, reply } => {
                let res = if ch < NUM_CHANNELS {
                    self.channel_vsts[ch]
                        .iter_mut()
                        .find(|s| s.id == slot_id)
                        .map(|s| s.capture_state())
                } else {
                    None
                };
                let _ = reply.send(res);
            }
            AudioCmd::ApplyChannelVstState { ch, slot_id, state } => {
                if ch < NUM_CHANNELS {
                    if let Some(slot) =
                        self.channel_vsts[ch].iter_mut().find(|s| s.id == slot_id)
                    {
                        slot.apply_state(&state);
                    }
                }
            }
            AudioCmd::AddMasterVst { slot } => {
                self.master_vsts.push(slot);
            }
            AudioCmd::DetachMasterVst { slot_id, reply } => {
                let detached = self
                    .master_vsts
                    .iter()
                    .position(|s| s.id == slot_id)
                    .map(|pos| self.master_vsts.remove(pos));
                let _ = reply.send(detached);
            }
            AudioCmd::MoveMasterVst { index, delta } => {
                if index < self.master_vsts.len() {
                    let new_idx = index as isize + delta;
                    if new_idx >= 0 && (new_idx as usize) < self.master_vsts.len() {
                        self.master_vsts.swap(index, new_idx as usize);
                    }
                }
            }
            AudioCmd::DetachAllMasterVsts { reply } => {
                let drained = std::mem::take(&mut self.master_vsts);
                let _ = reply.send(drained);
            }
            AudioCmd::CaptureMasterVstState { slot_id, reply } => {
                let res = self
                    .master_vsts
                    .iter_mut()
                    .find(|s| s.id == slot_id)
                    .map(|s| s.capture_state());
                let _ = reply.send(res);
            }
            AudioCmd::ApplyMasterVstState { slot_id, state } => {
                if let Some(slot) = self.master_vsts.iter_mut().find(|s| s.id == slot_id) {
                    slot.apply_state(&state);
                }
            }
            AudioCmd::CaptureAllVstStates { reply } => {
                let ch_states: Vec<Vec<(u64, VstCapturedState)>> = (0..NUM_CHANNELS)
                    .map(|c| {
                        self.channel_vsts[c]
                            .iter_mut()
                            .map(|s| (s.id, s.capture_state()))
                            .collect()
                    })
                    .collect();
                let m_states: Vec<(u64, VstCapturedState)> = self
                    .master_vsts
                    .iter_mut()
                    .map(|s| (s.id, s.capture_state()))
                    .collect();
                let _ = reply.send((ch_states, m_states));
            }
            AudioCmd::StartRecording { path } => {
                let spec = WavSpec {
                    channels: 2,
                    sample_rate: sr_hz as u32,
                    bits_per_sample: 24,
                    sample_format: SampleFormat::Int,
                };
                if let Ok(writer) = WavWriter::create(&path, spec) {
                    self.wav_writer = Some(writer);
                    self.active_rec_path = Some(path);
                    self.rec_saw_local_midi = self.midi_playing || self.midi_paused;
                    self.rec_sample_cursor = 0;
                    self.rec_sample_rate = sr_hz;
                    self.rec_events.clear();
                    shared_audio.is_recording.store(true, Ordering::Relaxed);
                }
            }
            AudioCmd::StopRecording { save_to } => {
                if let Some(writer) = self.wav_writer.take() {
                    let _ = writer.finalize();
                }
                if let Some(src_path) = self.active_rec_path.take() {
                    if let Some(dst_path) = save_to {
                        if fs::rename(&src_path, &dst_path).is_err() {
                            let _ = fs::copy(&src_path, &dst_path);
                            let _ = fs::remove_file(&src_path);
                        }
                        if shared_audio
                            .save_midi_input_while_recording
                            .load(Ordering::Relaxed)
                            && !self.rec_saw_local_midi
                            && !self.rec_events.is_empty()
                        {
                            let midi_path = dst_path.with_extension("mid");
                            let captured = std::mem::replace(
                                &mut self.rec_events,
                                Vec::with_capacity(131_072),
                            );
                            let rec_sr = self.rec_sample_rate;
                            std::thread::spawn(move || {
                                let smf_bytes = build_recorded_midi_smf(rec_sr, &captured);
                                let _ = fs::write(&midi_path, smf_bytes);
                            });
                        }
                    } else {
                        let _ = fs::remove_file(&src_path);
                    }
                }
                self.rec_saw_local_midi = false;
                self.rec_sample_cursor = 0;
                self.rec_events.clear();
                shared_audio.is_recording.store(false, Ordering::Relaxed);
            }
            AudioCmd::AllNotesOff => {
                self.silence_all_synths_and_leds(shared_audio);
            }
            AudioCmd::ResetMidiEngineState => {
                self.silence_all_synths_and_leds(shared_audio);
                self.vel_trim_gain = [1.0; NUM_CHANNELS];
                for ch in 0..NUM_CHANNELS {
                    self.cc7_val[ch] = 100;
                    self.cc11_val[ch] = 127;
                    self.cc7_gain_smooth[ch] = (100.0_f32 / 127.0).powi(2);
                    self.cc11_gain_smooth[ch] = 1.0;
                }
                if let Some(backup) = self.live_channel_state_backup.as_mut() {
                    backup.cc7_val = [100; NUM_CHANNELS];
                    backup.cc11_val = [127; NUM_CHANNELS];
                }
                self.rebuild_all_channel_synths_quiet(shared_audio);
                if self.midi_out_enabled {
                    for ch in 0..NUM_CHANNELS {
                        let c = ch as u8;
                        let _ = self.midi_out_tx.send(MidiOutCmd::Short(0xB0 | c, 121, 0));
                        let _ = self.midi_out_tx.send(MidiOutCmd::Short(0xB0 | c, 7, 100));
                        let _ = self.midi_out_tx.send(MidiOutCmd::Short(0xB0 | c, 11, 127));
                        let _ = self.midi_out_tx.send(MidiOutCmd::Short(0xB0 | c, 10, 64));
                        let _ = self.midi_out_tx.send(MidiOutCmd::Short(0xB0 | c, 1, 0));
                        let _ = self.midi_out_tx.send(MidiOutCmd::Short(0xB0 | c, 91, 40));
                        let _ = self.midi_out_tx.send(MidiOutCmd::Short(0xB0 | c, 93, 0));
                        let _ = self.midi_out_tx.send(MidiOutCmd::Short(0xB0 | c, 64, 0));
                        let _ = self.midi_out_tx.send(MidiOutCmd::Short(0xE0 | c, 0, 64));
                    }
                }
            }
            AudioCmd::RabitDisconnectedPanic => {
                let mut any_stuck = false;
                let now_ms = shared_audio.elapsed_ms();
                for ch in 0..NUM_CHANNELS {
                    let mut ch_had_stuck = false;
                    for key in 0..128 {
                        if self.rabit_active_notes[ch][key] {
                            self.rabit_active_notes[ch][key] = false;
                            self.active_notes[ch][key] = false;
                            ch_had_stuck = true;
                            any_stuck = true;
                            if let Some(synth) = self.synths[ch].as_mut() {
                                synth.process_midi_message(ch as i32, 0x80, key as i32, 0);
                            }
                            if shared_audio.channels[ch].note_is_on[key].load(Ordering::Relaxed) {
                                shared_audio.channels[ch].note_off_ms[key]
                                    .store(now_ms, Ordering::Release);
                                shared_audio.channels[ch].note_is_on[key]
                                    .store(false, Ordering::Release);
                            }
                        }
                    }
                    if ch_had_stuck {
                        if let Some(synth) = self.synths[ch].as_mut() {
                            synth.process_midi_message(ch as i32, 0xB0, 64, 0);
                        }
                    }
                }
                if any_stuck && shared_audio.debug.is_enabled() {
                    shared_audio.debug.log(
                        "[RABIT PIPE] Disconnected with notes still ON; silenced Rabit notes.",
                    );
                }
            }
            AudioCmd::LoadMidiSong { song, auto_play } => {
                shared_audio
                    .midi_dur_sec_bits
                    .store(f64_to_bits(song.duration_sec), Ordering::Relaxed);
                shared_audio
                    .midi_current_bpm_bits
                    .store(f32_to_bits(song.initial_bpm), Ordering::Relaxed);
                self.midi_song = Some(song);
                if auto_play {
                    if self.wav_writer.is_some() {
                        self.rec_saw_local_midi = true;
                        self.rec_events.clear();
                    }
                    self.seek_midi_song(shared_audio, 0.0);
                    self.midi_playing = true;
                    self.midi_paused = false;
                } else {
                    self.silence_all_synths_and_leds(shared_audio);
                    self.restore_live_channel_state(shared_audio);
                    self.midi_playhead_sec = 0.0;
                    self.midi_event_cursor = 0;
                    self.midi_active_us_per_qn =
                        (60_000_000.0 / self.midi_song.as_ref().map(|s| s.initial_bpm).unwrap_or(120.0).max(20.0)).round() as u32;
                    self.midi_playing = false;
                    self.midi_paused = false;
                    shared_audio
                        .midi_pos_sec_bits
                        .store(f64_to_bits(0.0), Ordering::Relaxed);
                }
                shared_audio
                    .midi_playing
                    .store(self.midi_playing, Ordering::Relaxed);
                shared_audio
                    .midi_paused
                    .store(self.midi_paused, Ordering::Relaxed);
            }
            AudioCmd::ClearMidiSong => {
                self.silence_all_synths_and_leds(shared_audio);
                self.rebuild_all_channel_synths_quiet(shared_audio);
                self.restore_live_channel_state(shared_audio);
                self.midi_song = None;
                self.midi_playing = false;
                self.midi_paused = false;
                self.midi_playhead_sec = 0.0;
                self.midi_event_cursor = 0;
                shared_audio.midi_playing.store(false, Ordering::Relaxed);
                shared_audio.midi_paused.store(false, Ordering::Relaxed);
                shared_audio
                    .midi_pos_sec_bits
                    .store(f64_to_bits(0.0), Ordering::Relaxed);
                shared_audio
                    .midi_dur_sec_bits
                    .store(f64_to_bits(0.0), Ordering::Relaxed);
            }
            AudioCmd::MidiPlay => {
                if let Some(song) = self.midi_song.clone() {
                    if self.wav_writer.is_some() {
                        self.rec_saw_local_midi = true;
                        self.rec_events.clear();
                    }
                    if self.midi_playhead_sec >= song.duration_sec {
                        self.seek_midi_song(shared_audio, 0.0);
                    } else if !self.midi_paused {
                        let target = self.midi_playhead_sec;
                        self.seek_midi_song(shared_audio, target);
                    } else {
                        self.trigger_output_fade_in(10.0);
                    }
                    self.midi_playing = true;
                    self.midi_paused = false;
                    shared_audio.midi_playing.store(true, Ordering::Relaxed);
                    shared_audio.midi_paused.store(false, Ordering::Relaxed);
                }
            }
            AudioCmd::MidiPause => {
                if self.midi_playing {
                    self.midi_playing = false;
                    self.midi_paused = true;
                    self.silence_all_synths_and_leds(shared_audio);
                    shared_audio.midi_playing.store(false, Ordering::Relaxed);
                    shared_audio.midi_paused.store(true, Ordering::Relaxed);
                }
            }
            AudioCmd::MidiStop => {
                self.midi_playing = false;
                self.midi_paused = false;
                self.silence_all_synths_and_leds(shared_audio);
                self.rebuild_all_channel_synths_quiet(shared_audio);
                self.restore_live_channel_state(shared_audio);
                self.midi_playhead_sec = 0.0;
                self.midi_event_cursor = 0;
                if let Some(song) = &self.midi_song {
                    self.midi_active_us_per_qn =
                        (60_000_000.0 / song.initial_bpm.max(20.0)).round() as u32;
                    shared_audio
                        .midi_current_bpm_bits
                        .store(f32_to_bits(song.initial_bpm), Ordering::Relaxed);
                }
                shared_audio
                    .midi_pos_sec_bits
                    .store(f64_to_bits(0.0), Ordering::Relaxed);
                shared_audio.midi_playing.store(false, Ordering::Relaxed);
                shared_audio.midi_paused.store(false, Ordering::Relaxed);
            }
            AudioCmd::MidiSeek { target_sec } => {
                self.seek_midi_song(shared_audio, target_sec);
            }
            AudioCmd::SetMidiOutEnabled(enabled) => {
                self.midi_out_enabled = enabled;
                shared_audio
                    .midi_out_enabled
                    .store(enabled, Ordering::Relaxed);
                if enabled {
                    self.silence_all_synths();
                    let _ = self.midi_out_tx.send(MidiOutCmd::Open);
                    if self.midi_song.is_some() {
                        for ch in 0..NUM_CHANNELS {
                            let _ = self.midi_out_tx.send(MidiOutCmd::Short(
                                0xB0 | (ch as u8),
                                0,
                                self.bank_msb[ch] & 0x7F,
                            ));
                            let _ = self.midi_out_tx.send(MidiOutCmd::Short(
                                0xB0 | (ch as u8),
                                32,
                                self.bank_lsb[ch] & 0x7F,
                            ));
                            let _ = self.midi_out_tx.send(MidiOutCmd::Short(
                                0xC0 | (ch as u8),
                                self.program[ch] & 0x7F,
                                0,
                            ));
                            let _ = self.midi_out_tx.send(MidiOutCmd::Short(
                                0xB0 | (ch as u8),
                                7,
                                self.cc7_val[ch] & 0x7F,
                            ));
                            let _ = self.midi_out_tx.send(MidiOutCmd::Short(
                                0xB0 | (ch as u8),
                                11,
                                self.cc11_val[ch] & 0x7F,
                            ));
                        }
                    }
                } else {
                    let _ = self.midi_out_tx.send(MidiOutCmd::Reset);
                    let _ = self.midi_out_tx.send(MidiOutCmd::Close);
                }
            }
        }
    }

    pub(crate) fn process_audio_block(
        &mut self,
        shared_audio: &SharedMixerState,
        data: &mut [f32],
        channels_out: usize,
    ) {
        let frames = data.len() / channels_out.max(1);
        if frames == 0 {
            return;
        }
        if frames > self.mix_l.len() {
            self.ch_l.resize(frames, 0.0);
            self.ch_r.resize(frames, 0.0);
            self.aud_l.resize(frames, 0.0);
            self.aud_r.resize(frames, 0.0);
            self.mix_l.resize(frames, 0.0);
            self.mix_r.resize(frames, 0.0);
        }

        let sr_hz = self.sample_rate;

        while let Ok(cmd) = self.audio_rx.try_recv() {
            self.apply_audio_cmd(shared_audio, cmd, sr_hz, false);
        }

        // Advance Standard MIDI File (.mid) Sequencer if playing
        if self.midi_playing {
            if self.wav_writer.is_some() && !self.rec_saw_local_midi {
                self.rec_saw_local_midi = true;
                self.rec_events.clear();
            }
            if let Some(song) = self.midi_song.clone() {
                let tempo_pct = bits_to_f32(
                    shared_audio.midi_tempo_pct_bits.load(Ordering::Relaxed),
                )
                .clamp(25.0, 250.0);
                let tempo_scale = (tempo_pct as f64) / 100.0;
                let dt_sec = (frames as f64 / sr_hz as f64) * tempo_scale;
                self.midi_playhead_sec += dt_sec;

                while self.midi_event_cursor < song.events.len()
                    && song.events[self.midi_event_cursor].time_sec <= self.midi_playhead_sec
                {
                    match song.events[self.midi_event_cursor].payload {
                        ParsedMidiPayload::Tempo { us_per_quarter } => {
                            self.midi_active_us_per_qn = us_per_quarter;
                        }
                        ParsedMidiPayload::Midi {
                            status,
                            data1,
                            data2,
                        } => {
                            self.dispatch_midi_message(shared_audio, status, data1, data2, true, None);
                        }
                    }
                    self.midi_event_cursor += 1;
                }

                let base_bpm = 60_000_000.0 / (self.midi_active_us_per_qn.max(1) as f32);
                let effective_bpm = base_bpm * (tempo_pct / 100.0);
                shared_audio
                    .midi_current_bpm_bits
                    .store(f32_to_bits(effective_bpm), Ordering::Relaxed);
                shared_audio
                    .midi_pos_sec_bits
                    .store(f64_to_bits(self.midi_playhead_sec), Ordering::Relaxed);

                if self.midi_playhead_sec >= song.duration_sec
                    && self.midi_event_cursor >= song.events.len()
                {
                    self.midi_playing = false;
                    self.midi_paused = false;
                    self.silence_all_synths_and_leds(shared_audio);
                    self.rebuild_all_channel_synths_quiet(shared_audio);
                    self.restore_live_channel_state(shared_audio);
                    shared_audio.midi_playing.store(false, Ordering::Relaxed);
                    shared_audio.midi_paused.store(false, Ordering::Relaxed);
                    shared_audio
                        .midi_song_finished_count
                        .fetch_add(1, Ordering::Relaxed);
                }
            }
        }

        // Process Live External MIDI Port & Pipe Events (disabled while local MIDI file playback is active)
        let local_file_active = self.midi_playing || self.midi_paused;
        let rabit_exclusive = shared_audio.rabit_connected.load(Ordering::Relaxed)
            && shared_audio.rabit_ignore_other_midi.load(Ordering::Relaxed);
        let record_ext_midi = self.wav_writer.is_some()
            && !self.rec_saw_local_midi
            && shared_audio
                .save_midi_input_while_recording
                .load(Ordering::Relaxed);
        while let Ok(ev) = self.midi_rx.try_recv() {
            if !local_file_active {
                if ev.source == MidiSource::Hardware && rabit_exclusive {
                    continue;
                }
                if record_ext_midi && self.rec_events.len() < self.rec_events.capacity() {
                    self.rec_events.push(RecordedMidiEvent {
                        sample_offset: self.rec_sample_cursor,
                        status: ev.status,
                        data1: ev.data1,
                        data2: ev.data2,
                    });
                }
                self.dispatch_midi_message(
                    shared_audio,
                    ev.status,
                    ev.data1,
                    ev.data2,
                    false,
                    Some(ev.source),
                );
            }
        }

        self.mix_l[..frames].fill(0.0);
        self.mix_r[..frames].fill(0.0);

        let any_solo = shared_audio
            .channels
            .iter()
            .any(|c| c.solo.load(Ordering::Relaxed));
        let any_emphasis = shared_audio
            .channels
            .iter()
            .any(|c| c.emphasis.load(Ordering::Relaxed));
        let soft_lim = shared_audio.soft_limiter_mode.load(Ordering::Relaxed);
        let mut total_voices: u32 = 0;

        for ch in 0..NUM_CHANNELS {
            let c_atom = &shared_audio.channels[ch];
            let is_muted = c_atom.mute.load(Ordering::Relaxed)
                || (any_solo && !c_atom.solo.load(Ordering::Relaxed));
            let emphasis_scale = if any_emphasis && !c_atom.emphasis.load(Ordering::Relaxed) {
                0.25 // 75% quieter when other track(s) have Emphasis (E) active
            } else {
                1.0
            };

            self.ch_l[..frames].fill(0.0);
            self.ch_r[..frames].fill(0.0);

            if let Some(synth) = self.synths[ch].as_mut() {
                synth.render(&mut self.ch_l[..frames], &mut self.ch_r[..frames]);
                let ch_notes = self.active_notes[ch].iter().filter(|&&on| on).count() as u32;
                total_voices = total_voices.saturating_add(ch_notes);
            }

            if let Some((w_ch, w_key, w_vel, rem_blocks)) = self.debug_watch_ch {
                if w_ch == ch && rem_blocks > 0 {
                    let mut raw_pk = 0.0_f32;
                    for i in 0..frames {
                        raw_pk = raw_pk.max(self.ch_l[i].abs()).max(self.ch_r[i].abs());
                    }
                    if raw_pk > 0.0 || rem_blocks == 1 {
                        shared_audio.debug.log(&format!(
                            "  -> [RENDER] Ch{:02} key={} vel={} block={} rawSynthPeak={:.6e} postTrimPeak={:.6e}",
                            ch + 1,
                            w_key,
                            w_vel,
                            9 - rem_blocks,
                            raw_pk,
                            (raw_pk / HEADROOM_BOOST) * self.vel_trim_gain[ch]
                        ));
                        self.debug_watch_ch = None;
                    } else {
                        self.debug_watch_ch = Some((w_ch, w_key, w_vel, rem_blocks - 1));
                    }
                }
            }

            let target_cc7 = (self.cc7_val[ch] as f32 / 127.0).powi(2);
            let target_cc11 = (self.cc11_val[ch] as f32 / 127.0).powi(2);
            let inv_boost = (1.0 / HEADROOM_BOOST) * self.vel_trim_gain[ch];
            let mut inst_peak_l = 0.0_f32;
            let mut inst_peak_r = 0.0_f32;

            for i in 0..frames {
                self.cc7_gain_smooth[ch] += (target_cc7 - self.cc7_gain_smooth[ch]) * 0.008;
                self.cc11_gain_smooth[ch] += (target_cc11 - self.cc11_gain_smooth[ch]) * 0.008;
                let g = inv_boost * self.cc7_gain_smooth[ch] * self.cc11_gain_smooth[ch];
                self.ch_l[i] *= g;
                self.ch_r[i] *= g;
                inst_peak_l = inst_peak_l.max(self.ch_l[i].abs());
                inst_peak_r = inst_peak_r.max(self.ch_r[i].abs());
            }

            if c_atom.fx_enabled.load(Ordering::Relaxed) {
                for slot in &mut self.channel_vsts[ch] {
                    slot.process(&mut self.ch_l[..frames], &mut self.ch_r[..frames]);
                }
                if c_atom.eq_enabled.load(Ordering::Relaxed) {
                    let preamp_db = bits_to_f32(c_atom.eq_preamp_db.load(Ordering::Relaxed));
                    let mut band_gains = [0.0_f32; 12];
                    for b in 0..12 {
                        band_gains[b] = bits_to_f32(c_atom.eq_bands_db[b].load(Ordering::Relaxed));
                    }
                    self.eqs[ch].process_block(
                        &mut self.ch_l[..frames],
                        &mut self.ch_r[..frames],
                        preamp_db,
                        &band_gains,
                    );
                }
                if c_atom.reverb_enabled.load(Ordering::Relaxed) {
                    let algo = ReverbAlgorithm::from_u32(c_atom.reverb_algo.load(Ordering::Relaxed));
                    let wet_db = bits_to_f32(c_atom.reverb_mix.load(Ordering::Relaxed));
                    let dry_db = bits_to_f32(c_atom.reverb_dry_db.load(Ordering::Relaxed));
                    let size = bits_to_f32(c_atom.reverb_size.load(Ordering::Relaxed));
                    let width = bits_to_f32(c_atom.reverb_width.load(Ordering::Relaxed));
                    let damp = bits_to_f32(c_atom.reverb_damp.load(Ordering::Relaxed));
                    let feedback = bits_to_f32(c_atom.reverb_feedback.load(Ordering::Relaxed));
                    self.reverbs[ch].process_block(
                        algo,
                        &mut self.ch_l[..frames],
                        &mut self.ch_r[..frames],
                        wet_db,
                        dry_db,
                        size,
                        width,
                        damp,
                        feedback,
                    );
                }
            }

            let gain_l = db_to_gain(bits_to_f32(c_atom.fader_l_db.load(Ordering::Relaxed)));
            let gain_r = db_to_gain(bits_to_f32(c_atom.fader_r_db.load(Ordering::Relaxed)));
            let pan = bits_to_f32(c_atom.pan.load(Ordering::Relaxed)).clamp(-1.0, 1.0);
            let angle = (pan + 1.0) * std::f32::consts::FRAC_PI_4;
            let pan_l = angle.cos() * std::f32::consts::SQRT_2;
            let pan_r = angle.sin() * std::f32::consts::SQRT_2;
            let ch_lim = c_atom.limiter.load(Ordering::Relaxed);

            let mut out_peak_l = 0.0_f32;
            let mut out_peak_r = 0.0_f32;

            for i in 0..frames {
                let mut sl = self.ch_l[i] * gain_l * pan_l * emphasis_scale;
                let mut sr = self.ch_r[i] * gain_r * pan_r * emphasis_scale;
                if ch_lim {
                    if soft_lim {
                        sl = sl.tanh();
                        sr = sr.tanh();
                    } else {
                        sl = sl.clamp(-0.99, 0.99);
                        sr = sr.clamp(-0.99, 0.99);
                    }
                }
                out_peak_l = out_peak_l.max(sl.abs());
                out_peak_r = out_peak_r.max(sr.abs());
                if !is_muted {
                    self.mix_l[i] += sl;
                    self.mix_r[i] += sr;
                }
            }

            c_atom.update_peaks(inst_peak_l, inst_peak_r, out_peak_l, out_peak_r);
        }

        if let Some(synth) = self.audition_synth.as_mut() {
            self.aud_l[..frames].fill(0.0);
            self.aud_r[..frames].fill(0.0);
            synth.render(&mut self.aud_l[..frames], &mut self.aud_r[..frames]);
            let aud_notes = self.audition_notes.iter().filter(|&&on| on).count() as u32;
            total_voices = total_voices.saturating_add(aud_notes);
            let inv_boost = (1.0 / HEADROOM_BOOST) * self.audition_vel_trim;
            for i in 0..frames {
                self.mix_l[i] += self.aud_l[i] * inv_boost;
                self.mix_r[i] += self.aud_r[i] * inv_boost;
            }
        }

        shared_audio
            .active_polyphony
            .store(total_voices, Ordering::Relaxed);

        let mut m_inst_l = 0.0_f32;
        let mut m_inst_r = 0.0_f32;
        for i in 0..frames {
            m_inst_l = m_inst_l.max(self.mix_l[i].abs());
            m_inst_r = m_inst_r.max(self.mix_r[i].abs());
        }

        for slot in &mut self.master_vsts {
            slot.process(&mut self.mix_l[..frames], &mut self.mix_r[..frames]);
        }

        let m_atom = &shared_audio.master;
        let m_muted = m_atom.mute.load(Ordering::Relaxed);
        let m_gain_l = db_to_gain(bits_to_f32(m_atom.fader_l_db.load(Ordering::Relaxed)));
        let m_gain_r = db_to_gain(bits_to_f32(m_atom.fader_r_db.load(Ordering::Relaxed)));
        let m_pan = bits_to_f32(m_atom.pan.load(Ordering::Relaxed)).clamp(-1.0, 1.0);
        let m_angle = (m_pan + 1.0) * std::f32::consts::FRAC_PI_4;
        let m_pan_l = m_angle.cos() * std::f32::consts::SQRT_2;
        let m_pan_r = m_angle.sin() * std::f32::consts::SQRT_2;
        let m_lim = m_atom.limiter.load(Ordering::Relaxed);

        let mut m_out_l = 0.0_f32;
        let mut m_out_r = 0.0_f32;

        for i in 0..frames {
            let fade_gain = if self.stream_fade_in_rem > 0 && self.stream_fade_in_total > 0 {
                let done = self.stream_fade_in_total - self.stream_fade_in_rem;
                self.stream_fade_in_rem -= 1;
                (done as f32 / self.stream_fade_in_total as f32).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let mut sl = self.mix_l[i] * m_gain_l * m_pan_l * fade_gain;
            let mut sr = self.mix_r[i] * m_gain_r * m_pan_r * fade_gain;
            if m_lim {
                if soft_lim {
                    sl = sl.tanh();
                    sr = sr.tanh();
                } else {
                    sl = sl.clamp(-0.99, 0.99);
                    sr = sr.clamp(-0.99, 0.99);
                }
            }
            if m_muted {
                sl = 0.0;
                sr = 0.0;
            }
            m_out_l = m_out_l.max(sl.abs());
            m_out_r = m_out_r.max(sr.abs());

            if let Some(writer) = self.wav_writer.as_mut() {
                let il = (sl.clamp(-1.0, 1.0) * 8_388_607.0) as i32;
                let ir = (sr.clamp(-1.0, 1.0) * 8_388_607.0) as i32;
                let _ = writer.write_sample(il);
                let _ = writer.write_sample(ir);
            }

            let base = i * channels_out;
            if channels_out == 1 {
                data[base] = (sl + sr) * 0.5;
            } else if channels_out >= 2 {
                data[base] = sl;
                data[base + 1] = sr;
                for c in 2..channels_out {
                    data[base + c] = 0.0;
                }
            }
        }

        if self.wav_writer.is_some() {
            self.rec_sample_cursor = self.rec_sample_cursor.saturating_add(frames as u64);
        }

        m_atom.update_peaks(m_inst_l, m_inst_r, m_out_l, m_out_r);
    }

    pub(crate) fn process_audio_block_converted<T: cpal::SizedSample + cpal::FromSample<f32>>(
        &mut self,
        shared_audio: &SharedMixerState,
        data: &mut [T],
        channels_out: usize,
    ) {
        let len = data.len();
        let mut scratch = std::mem::take(&mut self.out_scratch);
        if scratch.len() < len {
            scratch.resize(len, 0.0);
        }
        self.process_audio_block(shared_audio, &mut scratch[..len], channels_out);
        for (dst, &src) in data.iter_mut().zip(scratch[..len].iter()) {
            *dst = T::from_sample(src.clamp(-1.0, 1.0));
        }
        self.out_scratch = scratch;
    }
}
