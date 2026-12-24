//! SoundFont 2 (`sfbk`) reader and a tiny in-memory writer used by tests.
//!
//! The reader understands the 16-bit `smpl` chunk, the optional 24-bit `sm24`
//! companion, SF3 Vorbis payloads in `smpl`, and the hydra (preset, instrument,
//! and sample headers).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::error::Error;
use crate::gen::{self, INSTRUMENT, KEY_RANGE, SAMPLE_ID, VEL_RANGE};
use crate::modulator::Modulator;

/// One preset-zone/instrument-zone pair matching a `(bank, program, key,
/// velocity)` query from [`SoundFont::find_matching_zones`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ZoneMatch {
    /// Key range where the preset zone and the instrument zone overlap.
    pub key_range: (u8, u8),
    /// Velocity range where both zones overlap.
    pub velocity_range: (u8, u8),
    /// Index of the linked instrument inside the SoundFont.
    pub instrument: u16,
    /// SoundFont sample this zone triggers.
    pub sample_id: u16,
    /// Combined raw initial attenuation (generator 48) of the preset zone
    /// (the global preset-zone value acting only as a default for zones
    /// that do not set it, matching rustysynth) and the instrument zone,
    /// in decibels (`raw / 10`). Positive values attenuate.
    ///
    /// Note: like FluidSynth and `rustysynth`, the render path applies the
    /// standard `0.4×` EMU/SoundFont attenuation scaling to this nominal value
    /// while leaving velocity/CC modulators at `1.0×`.
    pub initial_attenuation_db: f32,
    /// Preset-zone contribution to `initial_attenuation_db` (raw dB, `raw / 10`).
    pub preset_attenuation_db: f32,
    /// Instrument-zone contribution to `initial_attenuation_db` (raw dB, `raw / 10`).
    pub instrument_attenuation_db: f32,
}

fn in_key_vel_range(lo: u8, hi: u8, value: u8) -> bool {
    value >= lo && value <= hi
}

fn generator_value(gens: &[(u8, f32)], op: usize) -> f32 {
    gens.iter()
        .find(|&&(candidate, _)| candidate as usize == op)
        .map(|&(_, value)| value)
        .unwrap_or(0.0)
}

/// One preset a caller can display or select.
#[derive(Clone, Copy, Debug)]
pub struct PresetRef<'a> {
    pub name: &'a str,
    pub bank: u16,
    pub program: u16,
}

#[derive(Clone, Debug)]
pub(crate) struct SampleHeader {
    pub start: u32,
    pub end: u32,
    pub loop_start: u32,
    pub loop_end: u32,
    pub sample_rate: u32,
    pub original_pitch: u8,
    pub pitch_correction: i8,
    /// Index of the other half of a stereo pair. Zero when this sample is mono.
    pub sample_link: u16,
    pub sample_type: u16,
}

#[derive(Clone, Debug)]
pub(crate) struct InstZone {
    pub key_lo: u8,
    pub key_hi: u8,
    pub vel_lo: u8,
    pub vel_hi: u8,
    pub sample_id: u16,
    pub gens: Vec<(u8, f32)>,
    pub mods: Vec<Modulator>,
}

#[derive(Clone, Debug)]
pub(crate) struct Instrument {
    pub name: String,
    pub zones: Vec<InstZone>,
}

#[derive(Clone, Debug)]
pub(crate) struct PresetZone {
    pub key_lo: u8,
    pub key_hi: u8,
    pub vel_lo: u8,
    pub vel_hi: u8,
    pub instrument: u16,
    pub gens: Vec<(u8, f32)>,
    pub mods: Vec<Modulator>,
}

#[derive(Clone, Debug)]
pub(crate) struct Preset {
    pub name: String,
    pub bank: u16,
    pub program: u16,
    pub zones: Vec<PresetZone>,
}

/// Sample-type flag marking an Ogg Vorbis-compressed SF3 sample.
const SAMPLE_TYPE_OGG: u16 = 0x0010;

/// Number of trailing zero padding samples appended after each decoded SF3
/// sample to match SoundFont 2.01 §6.1.
const SF3_SAMPLE_PADDING: usize = 46;

/// A SoundFont kept in memory.
///
/// PCM is 16-bit (for SF2, decoded SF3, and DLS), optionally extended by the
/// 8-bit `sm24` least-significant-byte companion for 24-bit SF2 banks.
#[derive(Clone, Debug)]
pub struct SoundFont {
    name: String,
    samples: Vec<i16>,
    sm24: Option<Vec<u8>>,
    headers: Vec<SampleHeader>,
    presets: Vec<Preset>,
    instruments: Vec<Instrument>,
}

impl SoundFont {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn preset_count(&self) -> usize {
        self.presets.len()
    }

    pub fn presets(&self) -> impl Iterator<Item = PresetRef<'_>> {
        self.presets.iter().map(|preset| PresetRef {
            name: &preset.name,
            bank: preset.bank,
            program: preset.program,
        })
    }

    /// Number of instruments in the bank (for explorer pagination).
    pub fn instrument_count(&self) -> usize {
        self.instruments.len()
    }

    /// Trimmed name of the instrument at `index`, if present.
    pub fn instrument_name(&self, index: u16) -> Option<&str> {
        self.instruments
            .get(usize::from(index))
            .map(|inst| inst.name.trim())
    }

    /// Name of the `(bank, program)` preset, trimmed as parsed.
    pub fn preset_name(&self, bank: u16, program: u16) -> Option<&str> {
        self.find_preset(bank, program)
            .map(|index| self.presets[index].name.trim())
    }

    /// Preset name with a bank-0 fallback: when `(bank, program)` is not in
    /// the bank, `(0, program)` is tried before giving up. This mirrors the
    /// lookup rSynth's `lookup_preset_name` performs for channels whose
    /// bank select did not resolve.
    pub fn preset_name_with_fallback(&self, bank: u16, program: u16) -> Option<&str> {
        self.preset_name(bank, program).or_else(|| {
            if bank != 0 {
                self.preset_name(0, program)
            } else {
                None
            }
        })
    }

    /// Active MIDI key ranges of a preset, for drawing the sample-range strip
    /// above a virtual keyboard.
    ///
    /// Each preset zone contributes its key range intersected with the key
    /// ranges of its linked instrument's zones; the result is sorted and
    /// overlapping or adjacent ranges are merged. Returns `None` when the
    /// preset is not loaded, and an empty list when it has no playable zones.
    pub fn preset_key_zones(&self, bank: u16, program: u16) -> Option<Vec<(u8, u8)>> {
        let index = self.find_preset(bank, program)?;
        let preset = &self.presets[index];
        let mut ranges: Vec<(u8, u8)> = Vec::new();
        for zone in &preset.zones {
            let Some(instrument) = self.instruments.get(usize::from(zone.instrument)) else {
                continue;
            };
            for inst_zone in &instrument.zones {
                let lo = zone.key_lo.max(inst_zone.key_lo);
                let hi = zone.key_hi.min(inst_zone.key_hi);
                if lo <= hi {
                    ranges.push((lo, hi));
                }
            }
        }
        if ranges.is_empty() {
            return Some(Vec::new());
        }
        ranges.sort_unstable();
        let mut merged: Vec<(u8, u8)> = Vec::with_capacity(ranges.len());
        for (lo, hi) in ranges {
            match merged.last_mut() {
                Some(last) if lo <= last.1.saturating_add(1) => last.1 = last.1.max(hi),
                _ => merged.push((lo, hi)),
            }
        }
        Some(merged)
    }

    /// Every preset-zone/instrument-zone pair that would sound for
    /// `(bank, program, key, velocity)`, with the merged key and velocity
    /// ranges and the combined initial attenuation (generator 48) of both
    /// zone levels in raw SF2 dB (`raw / 10`).
    pub fn find_matching_zones(
        &self,
        bank: u16,
        program: u16,
        key: u8,
        velocity: u8,
    ) -> Vec<ZoneMatch> {
        let mut out = Vec::new();
        let Some(index) = self.find_preset(bank, program) else {
            return out;
        };
        let preset = &self.presets[index];
        for preset_zone in &preset.zones {
            if !in_key_vel_range(preset_zone.key_lo, preset_zone.key_hi, key)
                || !in_key_vel_range(preset_zone.vel_lo, preset_zone.vel_hi, velocity)
            {
                continue;
            }
            let Some(instrument) = self.instruments.get(usize::from(preset_zone.instrument))
            else {
                continue;
            };
            let preset_attenuation = generator_value(&preset_zone.gens, gen::ATTENUATION);
            for inst_zone in &instrument.zones {
                if !in_key_vel_range(inst_zone.key_lo, inst_zone.key_hi, key)
                    || !in_key_vel_range(inst_zone.vel_lo, inst_zone.vel_hi, velocity)
                {
                    continue;
                }
                let inst_attenuation = generator_value(&inst_zone.gens, gen::ATTENUATION);
                out.push(ZoneMatch {
                    key_range: (
                        preset_zone.key_lo.max(inst_zone.key_lo),
                        preset_zone.key_hi.min(inst_zone.key_hi),
                    ),
                    velocity_range: (
                        preset_zone.vel_lo.max(inst_zone.vel_lo),
                        preset_zone.vel_hi.min(inst_zone.vel_hi),
                    ),
                    instrument: preset_zone.instrument,
                    sample_id: inst_zone.sample_id,
                    initial_attenuation_db: (preset_attenuation + inst_attenuation) / 10.0,
                    preset_attenuation_db: preset_attenuation / 10.0,
                    instrument_attenuation_db: inst_attenuation / 10.0,
                });
            }
        }
        out
    }

    /// Diagnostic dump of stereo sample links, mismatched headers, and zones
    /// matching `focus_key` (for rSynth's `debug: true` log output).
    pub fn stereo_diagnostics(&self, focus_key: u8) -> Vec<String> {
        let mut lines = Vec::new();
        let mut n_mono = 0usize;
        let mut n_right = 0usize;
        let mut n_left = 0usize;
        let mut n_rom = 0usize;
        for h in &self.headers {
            if h.sample_type & 0x8000 != 0 {
                n_rom += 1;
            } else if h.sample_type & 4 != 0 {
                n_left += 1;
            } else if h.sample_type & 2 != 0 {
                n_right += 1;
            } else if h.sample_type & 1 != 0 {
                n_mono += 1;
            }
        }
        lines.push(format!(
            "[SF2 DEBUG] \"{}\": presets={}, instruments={}, headers={} (mono={}, left={}, right={}, rom={}), pcm_samples={}, sm24={}",
            self.name,
            self.presets.len(),
            self.instruments.len(),
            self.headers.len(),
            n_mono,
            n_left,
            n_right,
            n_rom,
            self.samples.len(),
            self.sm24.is_some()
        ));

        let mut anomalies = 0usize;
        for (li, lh) in self.headers.iter().enumerate() {
            if lh.sample_type & 4 == 0 || lh.sample_type & 0x8000 != 0 {
                continue;
            }
            let ri = usize::from(lh.sample_link);
            let Some(rh) = self.headers.get(ri) else {
                if anomalies < 40 {
                    lines.push(format!(
                        "[SF2 DEBUG] ANOMALY L#{li}: link #{ri} out of range (sr={}, root={}, corr={:+})",
                        lh.sample_rate, lh.original_pitch, lh.pitch_correction
                    ));
                }
                anomalies += 1;
                continue;
            };
            let bad_type = rh.sample_type & 2 == 0 || rh.sample_type & 0x8000 != 0;
            let diff_sr = lh.sample_rate != rh.sample_rate;
            let diff_root = lh.original_pitch != rh.original_pitch;
            let diff_corr = lh.pitch_correction != rh.pitch_correction;
            let diff_backlink = usize::from(rh.sample_link) != li;
            if bad_type || diff_sr || diff_root || diff_corr || diff_backlink {
                if anomalies < 40 {
                    lines.push(format!(
                        "[SF2 DEBUG] ANOMALY L#{li}(sr={},root={},corr={:+},len={},type={},link={}) <-> R#{ri}(sr={},root={},corr={:+},len={},type={},link={})",
                        lh.sample_rate,
                        lh.original_pitch,
                        lh.pitch_correction,
                        lh.end.saturating_sub(lh.start),
                        lh.sample_type,
                        lh.sample_link,
                        rh.sample_rate,
                        rh.original_pitch,
                        rh.pitch_correction,
                        rh.end.saturating_sub(rh.start),
                        rh.sample_type,
                        rh.sample_link,
                    ));
                }
                anomalies += 1;
            }
        }
        if anomalies > 40 {
            lines.push(format!(
                "[SF2 DEBUG] ... and {} more stereo header anomalies",
                anomalies - 40
            ));
        } else if anomalies == 0 {
            lines.push("[SF2 DEBUG] Stereo header links: 0 anomalies across all headers".to_string());
        }

        let mut zone_lines = 0usize;
        for preset in &self.presets {
            let is_focus_preset = (preset.bank == 0 && preset.program == 0)
                || preset.name.to_ascii_lowercase().contains("piano")
                || preset.name.to_ascii_lowercase().contains("grand");
            if !is_focus_preset {
                continue;
            }
            for pz in &preset.zones {
                if !in_key_vel_range(pz.key_lo, pz.key_hi, focus_key) {
                    continue;
                }
                let Some(inst) = self.instruments.get(usize::from(pz.instrument)) else {
                    continue;
                };
                for iz in &inst.zones {
                    if !in_key_vel_range(iz.key_lo, iz.key_hi, focus_key) {
                        continue;
                    }
                    if zone_lines >= 60 {
                        break;
                    }
                    let Some(h) = self.headers.get(usize::from(iz.sample_id)) else {
                        continue;
                    };
                    let mut v = gen::defaults();
                    for &(op, amount) in &iz.gens {
                        gen::apply_absolute(&mut v, op, amount);
                    }
                    let k_lo = pz.key_lo.max(iz.key_lo);
                    let k_hi = pz.key_hi.min(iz.key_hi);
                    let v_lo = pz.vel_lo.max(iz.vel_lo);
                    let v_hi = pz.vel_hi.min(iz.vel_hi);
                    lines.push(format!(
                        "[SF2 DEBUG] KEY{focus_key} {}:{} \"{}\" / \"{}\" k={}..{} v={}..{} sid={} type={} link={} sr={} root={} corr={:+} len={} loop={}..{} pan={} coarse={} fine={} rootOvr={} atten={} mode={} sOff={} sCrs={} eOff={} eCrs={}",
                        preset.bank,
                        preset.program,
                        preset.name,
                        inst.name,
                        k_lo,
                        k_hi,
                        v_lo,
                        v_hi,
                        iz.sample_id,
                        h.sample_type,
                        h.sample_link,
                        h.sample_rate,
                        h.original_pitch,
                        h.pitch_correction,
                        h.end.saturating_sub(h.start),
                        h.loop_start.saturating_sub(h.start),
                        h.loop_end.saturating_sub(h.start),
                        v[gen::PAN] as i32,
                        v[gen::COARSE_TUNE] as i32,
                        v[gen::FINE_TUNE] as i32,
                        v[gen::OVERRIDE_ROOT_KEY] as i32,
                        v[gen::ATTENUATION] as i32,
                        v[gen::SAMPLE_MODES] as i32,
                        v[gen::START_ADDR_OFFSET] as i32,
                        v[gen::START_ADDR_COARSE] as i32,
                        v[gen::END_ADDR_OFFSET] as i32,
                        v[gen::END_ADDR_COARSE] as i32,
                    ));
                    zone_lines += 1;
                }
            }
        }
        if zone_lines >= 60 {
            lines.push("[SF2 DEBUG] (zone list truncated at 60 lines)".to_string());
        }
        lines
    }

    pub(crate) fn sample_at(&self, index: isize) -> f32 {
        if index < 0 {
            return 0.0;
        }
        let index = index as usize;
        let Some(low) = self.samples.get(index).copied() else {
            return 0.0;
        };
        if let Some(lsb) = self.sm24.as_ref().and_then(|bytes| bytes.get(index)) {
            // SF2.04 §6.2: `sm24` stores the least significant 8 bits of each
            // 24-bit two's-complement sample; `smpl` holds the upper 16 bits.
            let signed = (i32::from(low) << 8) | i32::from(*lsb);
            signed as f32 / 8_388_608.0
        } else {
            low as f32 / 32_768.0
        }
    }

    pub(crate) fn sample_len(&self) -> usize {
        self.samples.len()
    }

    pub(crate) fn from_parts(
        name: String,
        samples: Vec<i16>,
        sm24: Option<Vec<u8>>,
        headers: Vec<SampleHeader>,
        presets: Vec<Preset>,
        instruments: Vec<Instrument>,
    ) -> Self {
        Self {
            name,
            samples,
            sm24,
            headers,
            presets,
            instruments,
        }
    }

    pub(crate) fn sample_header(&self, index: usize) -> Option<&SampleHeader> {
        self.headers.get(index)
    }

    pub(crate) fn preset(&self, index: usize) -> Option<&Preset> {
        self.presets.get(index)
    }

    pub(crate) fn instrument(&self, index: usize) -> Option<&Instrument> {
        self.instruments.get(index)
    }

    pub(crate) fn find_preset(&self, bank: u16, program: u16) -> Option<usize> {
        self.presets
            .iter()
            .position(|preset| preset.bank == bank && preset.program == program)
    }
}

/// Parse a SoundFont 2 or SoundFont 3 bank from memory.
pub fn parse_soundfont(data: &[u8]) -> Result<SoundFont, Error> {
    parse_soundfont_with_progress(data, |_, _| {})
}

/// Parse a SoundFont 2 or SoundFont 3 bank from memory, invoking `on_progress(done, total)`
/// as SF3 samples finish decoding across worker threads.
pub fn parse_soundfont_with_progress<F>(data: &[u8], on_progress: F) -> Result<SoundFont, Error>
where
    F: Fn(usize, usize) + Sync,
{
    if data.len() < 12 || &data[0..4] != b"RIFF" || &data[8..12] != b"sfbk" {
        return Err(Error::SoundFont("not a SoundFont 2 RIFF bank".into()));
    }
    let mut info_name = None;
    let mut ifil_major = 2u16;
    let mut smpl_raw: Option<&[u8]> = None;
    let mut sm24_raw: Option<&[u8]> = None;
    let mut pdta_raw: Option<&[u8]> = None;
    for (id, body) in read_chunks(&data[12..])? {
        if id != b"LIST" {
            continue;
        }
        let Some((kind, inner)) = list_parts(body) else {
            continue;
        };
        match kind {
            b"INFO" => {
                info_name = info_name.or_else(|| read_inam(inner));
                if let Some((major, _minor)) = read_ifil(inner) {
                    ifil_major = major;
                }
            }
            b"sdta" => {
                if let Some(pcm) = find_chunk(inner, b"smpl")? {
                    smpl_raw = Some(pcm);
                }
                if let Some(extra) = find_chunk(inner, b"sm24")? {
                    sm24_raw = Some(extra);
                }
            }
            b"pdta" => pdta_raw = Some(inner),
            _ => {}
        }
    }
    let smpl = smpl_raw.ok_or_else(|| Error::SoundFont("missing sample data".into()))?;
    if smpl.is_empty() {
        return Err(Error::SoundFont("missing sample data".into()));
    }
    let pdta = pdta_raw.ok_or_else(|| Error::SoundFont("missing preset data".into()))?;
    let mut hydra = parse_hydra(pdta)?;
    let has_ogg_samples = hydra
        .headers
        .iter()
        .any(|h| h.sample_type & 0x8000 == 0 && h.sample_type & SAMPLE_TYPE_OGG != 0);
    let is_sf3 = ifil_major == 3 || has_ogg_samples;
    let (samples, sm24) = if is_sf3 {
        (
            decode_sf3_samples(smpl, &mut hydra.headers, &on_progress)?,
            None,
        )
    } else {
        on_progress(0, 1);
        let samples = read_pcm(smpl)?;
        // SF2.04 §6.2: ignore `sm24` when its size does not match `smpl`'s
        // sample count (allowing the mandatory RIFF even-length pad byte when
        // the sample count is odd) instead of rejecting the whole bank.
        let sm24 = sm24_raw.and_then(|extra| {
            let expected = samples.len();
            if extra.len() == expected || (expected % 2 == 1 && extra.len() == expected + 1) {
                Some(extra[..expected].to_vec())
            } else {
                None
            }
        });
        on_progress(1, 1);
        (samples, sm24)
    };
    Ok(SoundFont {
        name: info_name.unwrap_or_else(|| "untitled".to_string()),
        samples,
        sm24,
        headers: hydra.headers,
        presets: hydra.presets,
        instruments: hydra.instruments,
    })
}

struct Hydra {
    presets: Vec<Preset>,
    instruments: Vec<Instrument>,
    headers: Vec<SampleHeader>,
}

fn parse_hydra(pdta: &[u8]) -> Result<Hydra, Error> {
    let chunks = read_chunks(pdta)?;
    let phdr = require(&chunks, b"phdr")?;
    let pbag = require(&chunks, b"pbag")?;
    let pmod = require(&chunks, b"pmod")?;
    let pgen = require(&chunks, b"pgen")?;
    let inst = require(&chunks, b"inst")?;
    let ibag = require(&chunks, b"ibag")?;
    let imod = require(&chunks, b"imod")?;
    let igen = require(&chunks, b"igen")?;
    let shdr = require(&chunks, b"shdr")?;

    let headers = parse_headers(shdr)?;
    let instruments = parse_instruments(inst, ibag, igen, imod)?;
    let presets = parse_presets(phdr, pbag, pgen, pmod, instruments.len())?;
    Ok(Hydra {
        presets,
        instruments,
        headers,
    })
}

fn parse_headers(data: &[u8]) -> Result<Vec<SampleHeader>, Error> {
    let records = split_records(data, 46, "sample header")?;
    if records.len() < 2 {
        return Err(Error::SoundFont("sample header chunk is empty".into()));
    }
    Ok(records[..records.len() - 1]
        .iter()
        .map(|rec| SampleHeader {
            start: u32_at(rec, 20),
            end: u32_at(rec, 24),
            loop_start: u32_at(rec, 28),
            loop_end: u32_at(rec, 32),
            sample_rate: u32_at(rec, 36),
            original_pitch: rec[40],
            pitch_correction: rec[41] as i8,
            sample_link: u16_at(rec, 42),
            sample_type: u16_at(rec, 44),
        })
        .collect())
}

fn parse_instruments(
    inst: &[u8],
    ibag: &[u8],
    igen: &[u8],
    imod: &[u8],
) -> Result<Vec<Instrument>, Error> {
    let records = split_records(inst, 22, "instrument")?;
    let bags = parse_bags(ibag)?;
    let gens = parse_gens(igen)?;
    let mods = parse_mods(imod)?;
    if records.len() < 2 {
        return Err(Error::SoundFont("no instruments".into()));
    }
    let mut instruments = Vec::with_capacity(records.len() - 1);
    for index in 0..records.len() - 1 {
        let bag_start = u16_at(records[index], 20) as usize;
        let bag_end = u16_at(records[index + 1], 20) as usize;
        let zones = collect_zones(&bags, &gens, &mods, bag_start, bag_end)?;
        instruments.push(Instrument {
            name: cstr(&records[index][..20]),
            zones: compile_instrument_zones(zones),
        });
    }
    Ok(instruments)
}

fn parse_presets(
    phdr: &[u8],
    pbag: &[u8],
    pgen: &[u8],
    pmod: &[u8],
    instrument_count: usize,
) -> Result<Vec<Preset>, Error> {
    let records = split_records(phdr, 38, "preset")?;
    let bags = parse_bags(pbag)?;
    let gens = parse_gens(pgen)?;
    let mods = parse_mods(pmod)?;
    if records.len() < 2 {
        return Err(Error::SoundFont("no presets".into()));
    }
    let mut presets = Vec::with_capacity(records.len() - 1);
    for index in 0..records.len() - 1 {
        let bag_start = u16_at(records[index], 24) as usize;
        let bag_end = u16_at(records[index + 1], 24) as usize;
        let zones = collect_zones(&bags, &gens, &mods, bag_start, bag_end)?;
        presets.push(Preset {
            name: cstr(&records[index][..20]),
            program: u16_at(records[index], 20),
            bank: u16_at(records[index], 22),
            zones: compile_preset_zones(zones, instrument_count),
        });
    }
    Ok(presets)
}

struct Bag {
    gen: u16,
    modulator: u16,
}

struct GenRec {
    op: u16,
    raw: u16,
}

fn parse_bags(data: &[u8]) -> Result<Vec<Bag>, Error> {
    Ok(split_records(data, 4, "bag")?
        .into_iter()
        .map(|rec| Bag {
            gen: u16_at(rec, 0),
            modulator: u16_at(rec, 2),
        })
        .collect())
}

fn parse_gens(data: &[u8]) -> Result<Vec<GenRec>, Error> {
    Ok(split_records(data, 4, "generator")?
        .into_iter()
        .map(|rec| GenRec {
            op: u16_at(rec, 0),
            raw: u16_at(rec, 2),
        })
        .collect())
}

fn parse_mods(data: &[u8]) -> Result<Vec<Option<Modulator>>, Error> {
    let records = split_records(data, 10, "modulator")?;
    let mut mods = Vec::with_capacity(records.len());
    for rec in records {
        let dest = u16_at(rec, 2);
        // Preserve record indices with `None` for unsupported SF2.04 linked
        // modulators (`dest` bit 15 set) so later bag slices never shift.
        if dest > 255 {
            mods.push(None);
            continue;
        }
        mods.push(Some(Modulator {
            src1: u16_at(rec, 0),
            dest: dest as u8,
            amount: u16_at(rec, 4) as i16 as f32,
            src2: u16_at(rec, 6),
        }));
    }
    Ok(mods)
}

struct RawZone {
    key_lo: u8,
    key_hi: u8,
    vel_lo: u8,
    vel_hi: u8,
    gens: Vec<(u8, f32)>,
    mods: Vec<Modulator>,
    instrument: Option<u16>,
    sample_id: Option<u16>,
}

fn collect_zones(
    bags: &[Bag],
    gens: &[GenRec],
    mods: &[Option<Modulator>],
    bag_start: usize,
    bag_end: usize,
) -> Result<Vec<RawZone>, Error> {
    if bag_end < bag_start || bag_end >= bags.len() {
        return Err(Error::SoundFont("bag index is out of range".into()));
    }
    let mut zones = Vec::new();
    for bag_index in bag_start..bag_end {
        let gen_lo = bags[bag_index].gen as usize;
        let gen_hi = bags[bag_index + 1].gen as usize;
        let mod_lo = bags[bag_index].modulator as usize;
        let mod_hi = bags[bag_index + 1].modulator as usize;
        if gen_lo > gen_hi || gen_hi > gens.len() || mod_lo > mod_hi || mod_hi > mods.len() {
            return Err(Error::SoundFont(
                "generator or modulator index is out of range".into(),
            ));
        }
        let mut zone = RawZone {
            key_lo: 0,
            key_hi: 127,
            vel_lo: 0,
            vel_hi: 127,
            gens: Vec::new(),
            mods: mods[mod_lo..mod_hi]
                .iter()
                .flatten()
                .copied()
                .filter(|m| m.src1 != 0)
                .collect(),
            instrument: None,
            sample_id: None,
        };
        for gen in &gens[gen_lo..gen_hi] {
            if gen.op > 255 {
                continue;
            }
            let op = gen.op as u8;
            match op as usize {
                KEY_RANGE => {
                    zone.key_lo = gen.raw as u8;
                    zone.key_hi = (gen.raw >> 8) as u8;
                }
                VEL_RANGE => {
                    zone.vel_lo = gen.raw as u8;
                    zone.vel_hi = (gen.raw >> 8) as u8;
                }
                INSTRUMENT => zone.instrument = Some(gen.raw),
                SAMPLE_ID => zone.sample_id = Some(gen.raw),
                _ if (op as usize) < gen::GEN_COUNT => {
                    let amount = gen.raw as i16 as f32;
                    if let Some(slot) = zone.gens.iter_mut().find(|(id, _)| *id == op) {
                        slot.1 = amount;
                    } else {
                        zone.gens.push((op, amount));
                    }
                }
                _ => {}
            }
        }
        zones.push(zone);
    }
    Ok(zones)
}

fn compile_instrument_zones(mut zones: Vec<RawZone>) -> Vec<InstZone> {
    let global = take_global(&mut zones, false);
    zones
        .into_iter()
        .filter_map(|zone| {
            let sample_id = zone.sample_id?;
            Some(InstZone {
                key_lo: zone.key_lo,
                key_hi: zone.key_hi,
                vel_lo: zone.vel_lo,
                vel_hi: zone.vel_hi,
                sample_id,
                gens: merge_absolute(global.as_ref().map(|g| g.gens.as_slice()), &zone.gens),
                mods: merge_mods(global.as_ref().map(|g| g.mods.as_slice()), &zone.mods),
            })
        })
        .collect()
}

fn compile_preset_zones(mut zones: Vec<RawZone>, instrument_count: usize) -> Vec<PresetZone> {
    let global = take_global(&mut zones, true);
    zones
        .into_iter()
        .filter_map(|zone| {
            let instrument = zone.instrument?;
            if instrument as usize >= instrument_count {
                return None;
            }
            // The global preset zone's generators act as defaults that a
            // zone's own generators replace — never sum with (SF2.01 §9.4 /
            // rustysynth's PresetRegion fold). Drop instrument-only ops.
            let mut gens = merge_absolute(global.as_ref().map(|g| g.gens.as_slice()), &zone.gens);
            gens.retain(|(op, _)| gen::preset_adds(*op));
            Some(PresetZone {
                key_lo: zone.key_lo,
                key_hi: zone.key_hi,
                vel_lo: zone.vel_lo,
                vel_hi: zone.vel_hi,
                instrument,
                gens,
                mods: merge_mods(global.as_ref().map(|g| g.mods.as_slice()), &zone.mods),
            })
        })
        .collect()
}

fn take_global(zones: &mut Vec<RawZone>, preset: bool) -> Option<RawZone> {
    let is_global = zones.first().is_some_and(|zone| {
        if preset {
            zone.instrument.is_none()
        } else {
            zone.sample_id.is_none()
        }
    });
    if is_global {
        Some(zones.remove(0))
    } else {
        None
    }
}

/// Fold a global zone's generators in as defaults: `local` replaces them
/// generator-by-generator (rustysynth's `set_parameter` semantics). Used for
/// both instrument and preset global zones.
fn merge_absolute(global: Option<&[(u8, f32)]>, local: &[(u8, f32)]) -> Vec<(u8, f32)> {
    let mut gens = global.unwrap_or(&[]).to_vec();
    for (op, amount) in local {
        if let Some(slot) = gens.iter_mut().find(|(id, _)| id == op) {
            slot.1 = *amount;
        } else {
            gens.push((*op, *amount));
        }
    }
    gens
}

fn merge_mods(global: Option<&[Modulator]>, local: &[Modulator]) -> Vec<Modulator> {
    let mut mods: Vec<Modulator> = Vec::new();
    for modulator in global.unwrap_or(&[]).iter().chain(local) {
        if let Some(existing) = mods.iter_mut().find(|item| {
            item.src1 == modulator.src1
                && item.src2 == modulator.src2
                && item.dest == modulator.dest
        }) {
            *existing = *modulator;
        } else {
            mods.push(*modulator);
        }
    }
    mods
}

type Chunk<'a> = (&'a [u8], &'a [u8]);

fn read_chunks(data: &[u8]) -> Result<Vec<Chunk<'_>>, Error> {
    let mut out = Vec::new();
    let mut offset = 0;
    while offset + 8 <= data.len() {
        let id = &data[offset..offset + 4];
        let size = u32_at(data, offset + 4) as usize;
        let start = offset + 8;
        let end = start
            .checked_add(size)
            .ok_or_else(|| Error::SoundFont("chunk size overflow".into()))?;
        if end > data.len() {
            return Err(Error::SoundFont("truncated chunk".into()));
        }
        out.push((id, &data[start..end]));
        offset = start + size + (size & 1);
    }
    Ok(out)
}

fn list_parts(body: &[u8]) -> Option<(&[u8], &[u8])> {
    if body.len() < 4 {
        None
    } else {
        Some((&body[..4], &body[4..]))
    }
}

fn find_chunk<'a>(data: &'a [u8], id: &[u8; 4]) -> Result<Option<&'a [u8]>, Error> {
    for (chunk_id, body) in read_chunks(data)? {
        if chunk_id == id {
            return Ok(Some(body));
        }
    }
    Ok(None)
}

fn require<'a>(chunks: &[Chunk<'a>], id: &[u8; 4]) -> Result<&'a [u8], Error> {
    chunks
        .iter()
        .find(|(chunk_id, _)| *chunk_id == id)
        .map(|(_, body)| *body)
        .ok_or_else(|| Error::SoundFont(format!("missing {} chunk", cstr(id))))
}

fn read_inam(info: &[u8]) -> Option<String> {
    find_chunk(info, b"INAM").ok().flatten().map(cstr)
}

fn read_ifil(info: &[u8]) -> Option<(u16, u16)> {
    let body = find_chunk(info, b"ifil").ok().flatten()?;
    if body.len() >= 4 {
        Some((u16_at(body, 0), u16_at(body, 2)))
    } else {
        None
    }
}

/// Return the byte offset right after the Ogg page carrying the EOS flag, or
/// `None` if no complete EOS page is found (so truncated streams are rejected
/// instead of silently decoded in part).
fn ogg_eos_end(data: &[u8]) -> Option<usize> {
    let mut pos = 0usize;
    while pos + 27 <= data.len() {
        if &data[pos..pos + 4] != b"OggS" {
            return None;
        }
        let segcount = usize::from(data[pos + 26]);
        if pos + 27 + segcount > data.len() {
            return None;
        }
        let body: usize = data[pos + 27..pos + 27 + segcount]
            .iter()
            .map(|&b| usize::from(b))
            .sum();
        let page_end = pos + 27 + segcount + body;
        if page_end > data.len() {
            return None;
        }
        let eos = data[pos + 5] & 0x04 != 0;
        pos = page_end;
        if eos {
            return Some(page_end);
        }
    }
    None
}

#[derive(Clone, Copy)]
struct Sf3SampleJob {
    index: usize,
    start: usize,
    end: usize,
    is_ogg: bool,
}

fn decode_one_sf3_job(smpl: &[u8], job: Sf3SampleJob) -> Result<Vec<i16>, Error> {
    let raw = &smpl[job.start..job.end];
    if job.is_ogg {
        // Trim trailing zero padding strictly after a verified EOS page so
        // lewton does not reject padded slices, without hiding truncation.
        let slice = match ogg_eos_end(raw) {
            Some(eos_end) => &raw[..eos_end],
            None => raw,
        };
        let mut sample_pcm = Vec::new();
        decode_vorbis_slice(slice, &mut sample_pcm).map_err(|err| {
            Error::SoundFont(format!(
                "{err} (sample {}, bytes {}..{})",
                job.index, job.start, job.end
            ))
        })?;
        Ok(sample_pcm)
    } else {
        // Uncompressed 16-bit PCM sample inside a hybrid SF3 bank.
        read_pcm(raw).map_err(|err| {
            Error::SoundFont(format!(
                "{err} (sample {}, bytes {}..{})",
                job.index, job.start, job.end
            ))
        })
    }
}

fn decode_sf3_samples<F>(
    smpl: &[u8],
    headers: &mut [SampleHeader],
    on_progress: &F,
) -> Result<Vec<i16>, Error>
where
    F: Fn(usize, usize) + Sync,
{
    let mut jobs: Vec<Sf3SampleJob> = Vec::with_capacity(headers.len());
    for (index, header) in headers.iter().enumerate() {
        if header.sample_rate == 0 || header.sample_type & 0x8000 != 0 || header.end <= header.start
        {
            continue;
        }
        let start = header.start as usize;
        let end = header.end as usize;
        if end > smpl.len() {
            return Err(Error::SoundFont(
                "SF3 sample points outside the sample chunk".into(),
            ));
        }
        jobs.push(Sf3SampleJob {
            index,
            start,
            end,
            is_ogg: header.sample_type & SAMPLE_TYPE_OGG != 0,
        });
    }

    let total_jobs = jobs.len();
    if total_jobs == 0 {
        return Err(Error::SoundFont(
            "SF3 sample chunk did not contain playable audio".into(),
        ));
    }
    on_progress(0, total_jobs);

    let num_workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .clamp(1, 16)
        .min(total_jobs);

    let mut per_sample: Vec<Option<Vec<i16>>> = vec![None; headers.len()];
    let mut total_pcm_len: usize = 0;

    if num_workers <= 1 {
        for (done, &job) in jobs.iter().enumerate() {
            let sample_pcm = decode_one_sf3_job(smpl, job)?;
            total_pcm_len = total_pcm_len
                .saturating_add(sample_pcm.len())
                .saturating_add(SF3_SAMPLE_PADDING);
            per_sample[job.index] = Some(sample_pcm);
            on_progress(done + 1, total_jobs);
        }
    } else {
        let next_job = AtomicUsize::new(0);
        let done_count = AtomicUsize::new(0);
        let failed = AtomicBool::new(false);

        let worker_results: Vec<Result<Vec<(usize, Vec<i16>)>, Error>> =
            std::thread::scope(|scope| {
                let mut handles = Vec::with_capacity(num_workers);
                for _ in 0..num_workers {
                    handles.push(scope.spawn(|| {
                        let mut local = Vec::new();
                        loop {
                            if failed.load(Ordering::Relaxed) {
                                break;
                            }
                            let job_pos = next_job.fetch_add(1, Ordering::Relaxed);
                            if job_pos >= total_jobs {
                                break;
                            }
                            let job = jobs[job_pos];
                            match decode_one_sf3_job(smpl, job) {
                                Ok(sample_pcm) => {
                                    local.push((job.index, sample_pcm));
                                    let finished = done_count.fetch_add(1, Ordering::Relaxed) + 1;
                                    on_progress(finished, total_jobs);
                                }
                                Err(err) => {
                                    failed.store(true, Ordering::Relaxed);
                                    return Err(err);
                                }
                            }
                        }
                        Ok(local)
                    }));
                }

                handles
                    .into_iter()
                    .map(|h| match h.join() {
                        Ok(res) => res,
                        Err(_) => Err(Error::SoundFont(
                            "SF3 decoder worker thread panicked".into(),
                        )),
                    })
                    .collect()
            });

        for res in worker_results {
            for (index, sample_pcm) in res? {
                total_pcm_len = total_pcm_len
                    .saturating_add(sample_pcm.len())
                    .saturating_add(SF3_SAMPLE_PADDING);
                per_sample[index] = Some(sample_pcm);
            }
        }
    }

    let mut pcm: Vec<i16> = Vec::with_capacity(total_pcm_len);
    for (index, header) in headers.iter_mut().enumerate() {
        let Some(sample_pcm) = per_sample[index].take() else {
            let pos = pcm.len() as u32;
            header.start = pos;
            header.end = pos;
            header.loop_start = pos;
            header.loop_end = pos;
            continue;
        };
        let base = pcm.len() as u32;
        pcm.extend_from_slice(&sample_pcm);
        if header.sample_type & SAMPLE_TYPE_OGG != 0 {
            header.sample_type &= !SAMPLE_TYPE_OGG;
        }
        let sample_end = pcm.len() as u32;
        let loop_start = header.loop_start;
        let loop_end = header.loop_end;
        header.start = base;
        header.end = sample_end;
        header.loop_start = base.saturating_add(loop_start).min(sample_end);
        header.loop_end = base.saturating_add(loop_end).min(sample_end);
        // Append 46 zero samples (SF2.01 §6.1) so adjacent samples never touch.
        pcm.resize(pcm.len() + SF3_SAMPLE_PADDING, 0);
    }

    if pcm.is_empty() {
        return Err(Error::SoundFont(
            "SF3 sample chunk did not contain playable audio".into(),
        ));
    }
    on_progress(total_jobs, total_jobs);
    Ok(pcm)
}

fn decode_vorbis_slice(data: &[u8], out: &mut Vec<i16>) -> Result<(), Error> {
    if !data.starts_with(b"OggS") {
        return Err(Error::SoundFont(
            "SF3 Ogg sample does not start with OggS header".into(),
        ));
    }
    let mut reader = lewton::inside_ogg::OggStreamReader::new(std::io::Cursor::new(data))
        .map_err(|err| Error::SoundFont(format!("SF3 Vorbis stream could not be opened: {err}")))?;
    let channels = reader.ident_hdr.audio_channels.max(1) as usize;
    loop {
        match reader.read_dec_packet_itl() {
            Ok(Some(packet)) => {
                for frame in packet.chunks(channels) {
                    out.push(frame[0]);
                }
            }
            Ok(None) => break,
            Err(err) => {
                return Err(Error::SoundFont(format!(
                    "SF3 Vorbis stream could not be decoded: {err}"
                )));
            }
        }
    }
    Ok(())
}

fn read_pcm(data: &[u8]) -> Result<Vec<i16>, Error> {
    if !data.len().is_multiple_of(2) {
        return Err(Error::SoundFont("sample data has an odd size".into()));
    }
    Ok(data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| i16::from_le_bytes(*pair))
        .collect())
}

fn split_records<'a>(data: &'a [u8], size: usize, what: &str) -> Result<Vec<&'a [u8]>, Error> {
    if size == 0 || !data.len().is_multiple_of(size) {
        return Err(Error::SoundFont(format!(
            "{what} chunk length {} is not a multiple of {size}",
            data.len()
        )));
    }
    Ok(data.chunks(size).collect())
}

fn cstr(bytes: &[u8]) -> String {
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

fn u16_at(data: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([data[offset], data[offset + 1]])
}

fn u32_at(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

/// Parameters for [`encode_font`].
///
/// Public so hosts and tests can build small SoundFonts in memory (the
/// rSynth contract suite uses this to exercise bank select, percussion
/// banks, and key zones without shipping large fixture fonts).
#[derive(Clone, Debug)]
pub struct FontRecipe {
    pub name: &'static str,
    pub sample_rate: u32,
    pub root: u8,
    pub pitch_correction: i8,
    pub samples: Vec<i16>,
    pub bank: u16,
    pub program: u16,
    pub key_lo: u8,
    pub key_hi: u8,
    pub vel_lo: u8,
    pub vel_hi: u8,
    pub preset_key_lo: u8,
    pub preset_key_hi: u8,
    pub extra_gens: Vec<(u8, i16)>,
    pub attack_tc: i16,
    pub release_tc: i16,
    pub looped: bool,
    /// When set, every encoded sample gets this `sm24` least-significant byte.
    pub sm24_fill: Option<u8>,
    /// Right half of a stereo pair. The zone plays the left sample, which links here.
    pub right_samples: Option<Vec<i16>>,
}

impl FontRecipe {
    pub fn sine(seconds: f32, frequency: f32) -> Self {
        let sample_rate = 44100;
        let count = ((sample_rate as f32) * seconds).round().max(8.0) as usize;
        let samples = (0..count)
            .map(|index| {
                let t = index as f32 / sample_rate as f32;
                (t * frequency * std::f32::consts::TAU).sin() * 20_000.0
            })
            .map(|sample| sample as i16)
            .collect();
        Self {
            name: "sine",
            sample_rate,
            root: 69,
            pitch_correction: 0,
            samples,
            bank: 0,
            program: 0,
            key_lo: 0,
            key_hi: 127,
            vel_lo: 0,
            vel_hi: 127,
            preset_key_lo: 0,
            preset_key_hi: 127,
            extra_gens: Vec::new(),
            attack_tc: -12000,
            release_tc: -12000,
            looped: false,
            sm24_fill: None,
            right_samples: None,
        }
    }

    pub fn builtin_sine() -> Self {
        let mut recipe = Self::sine(4.0, 441.0);
        recipe.name = "builtin-sine";
        recipe.release_tc = 1200;
        recipe
    }
}

/// Encode a [`FontRecipe`] as SoundFont 2 bytes suitable for
/// [`Synth::load_soundfont`](crate::Synth::load_soundfont).
pub fn encode_font(recipe: &FontRecipe) -> Vec<u8> {
    let right = recipe.right_samples.clone().unwrap_or_default();
    let mut pcm = Vec::with_capacity((recipe.samples.len() + right.len() + 46) * 2);
    for sample in &recipe.samples {
        pcm.extend_from_slice(&sample.to_le_bytes());
    }
    for sample in &right {
        pcm.extend_from_slice(&sample.to_le_bytes());
    }
    for _ in 0..46 {
        pcm.extend_from_slice(&0i16.to_le_bytes());
    }

    let mut igen = Vec::new();
    push_gen(
        &mut igen,
        KEY_RANGE as u16,
        u16::from(recipe.key_lo) | (u16::from(recipe.key_hi) << 8),
    );
    push_gen(
        &mut igen,
        VEL_RANGE as u16,
        u16::from(recipe.vel_lo) | (u16::from(recipe.vel_hi) << 8),
    );
    push_gen(&mut igen, 54, if recipe.looped { 1 } else { 0 });
    push_gen(&mut igen, 34, recipe.attack_tc as u16);
    push_gen(&mut igen, 35, (-12000i16) as u16);
    push_gen(&mut igen, 36, (-12000i16) as u16);
    push_gen(&mut igen, 37, 0);
    push_gen(&mut igen, 38, recipe.release_tc as u16);
    for (op, amount) in &recipe.extra_gens {
        push_gen(&mut igen, u16::from(*op), *amount as u16);
    }
    push_gen(&mut igen, SAMPLE_ID as u16, 0);
    let igen_count = igen.len() / 4;
    push_gen(&mut igen, 0, 0);

    let mut pgen = Vec::new();
    push_gen(
        &mut pgen,
        KEY_RANGE as u16,
        u16::from(recipe.preset_key_lo) | (u16::from(recipe.preset_key_hi) << 8),
    );
    push_gen(&mut pgen, VEL_RANGE as u16, 127 << 8);
    push_gen(&mut pgen, INSTRUMENT as u16, 0);
    let pgen_count = pgen.len() / 4;
    push_gen(&mut pgen, 0, 0);

    let left_end = recipe.samples.len() as u32;
    let right_end = left_end + right.len() as u32;
    let stereo = !right.is_empty();
    let mut shdr = Vec::new();
    push_shdr(
        &mut shdr,
        Shdr {
            name: "sine",
            start: 0,
            end: left_end,
            loop_start: 0,
            loop_end: left_end,
            sample_rate: recipe.sample_rate,
            pitch: recipe.root,
            correction: recipe.pitch_correction,
            sample_link: if stereo { 1 } else { 0 },
            sample_type: if stereo { 4 } else { 1 },
        },
    );
    if stereo {
        push_shdr(
            &mut shdr,
            Shdr {
                name: "right",
                start: left_end,
                end: right_end,
                loop_start: left_end,
                loop_end: right_end,
                sample_rate: recipe.sample_rate,
                pitch: recipe.root,
                correction: recipe.pitch_correction,
                sample_link: 0,
                sample_type: 2,
            },
        );
    }
    push_shdr(
        &mut shdr,
        Shdr {
            name: "EOS",
            start: right_end + 46,
            end: right_end + 46,
            loop_start: 0,
            loop_end: 0,
            sample_rate: 0,
            pitch: 0,
            correction: 0,
            sample_link: 0,
            sample_type: 0,
        },
    );

    let mut phdr = Vec::new();
    push_phdr(&mut phdr, recipe.name, recipe.program, recipe.bank, 0);
    push_phdr(&mut phdr, "EOP", 0, 0, 1);
    let mut pbag = Vec::new();
    push_bag(&mut pbag, 0, 0);
    push_bag(&mut pbag, pgen_count as u16, 0);
    let mut inst = Vec::new();
    push_inst(&mut inst, "sine", 0);
    push_inst(&mut inst, "EOI", 1);
    let mut ibag = Vec::new();
    push_bag(&mut ibag, 0, 0);
    push_bag(&mut ibag, igen_count as u16, 0);
    let terminal_mod = vec![0u8; 10];

    let mut pdta = Vec::new();
    pdta.extend(chunk(b"phdr", &phdr));
    pdta.extend(chunk(b"pbag", &pbag));
    pdta.extend(chunk(b"pmod", &terminal_mod));
    pdta.extend(chunk(b"pgen", &pgen));
    pdta.extend(chunk(b"inst", &inst));
    pdta.extend(chunk(b"ibag", &ibag));
    pdta.extend(chunk(b"imod", &terminal_mod));
    pdta.extend(chunk(b"igen", &igen));
    pdta.extend(chunk(b"shdr", &shdr));

    let info = info_list(recipe.name);
    let mut sdta_body = chunk(b"smpl", &pcm);
    if let Some(fill) = recipe.sm24_fill {
        let count = recipe.samples.len() + right.len() + 46;
        sdta_body.extend(chunk(b"sm24", &vec![fill; count]));
    }
    let sdta = list(b"sdta", &sdta_body);
    let pdta = list(b"pdta", &pdta);

    let mut body = Vec::new();
    body.extend(info);
    body.extend(sdta);
    body.extend(pdta);
    let mut file = Vec::new();
    file.extend_from_slice(b"RIFF");
    file.extend_from_slice(&((4 + body.len()) as u32).to_le_bytes());
    file.extend_from_slice(b"sfbk");
    file.extend(body);
    file
}

fn even_cstring(text: &str) -> Vec<u8> {
    let mut bytes = text.as_bytes().to_vec();
    bytes.push(0);
    if bytes.len() % 2 == 1 {
        bytes.push(0);
    }
    bytes
}

fn info_list(name: &str) -> Vec<u8> {
    let mut ifil = Vec::new();
    ifil.extend_from_slice(&2u16.to_le_bytes());
    ifil.extend_from_slice(&1u16.to_le_bytes());
    let isng = even_cstring("EMU8000");
    let inam = even_cstring(name);
    let mut inner = Vec::new();
    inner.extend(chunk(b"ifil", &ifil));
    inner.extend(chunk(b"isng", &isng));
    inner.extend(chunk(b"INAM", &inam));
    list(b"INFO", &inner)
}

fn list(kind: &[u8; 4], inner: &[u8]) -> Vec<u8> {
    let mut payload = Vec::with_capacity(4 + inner.len());
    payload.extend_from_slice(kind);
    payload.extend_from_slice(inner);
    chunk(b"LIST", &payload)
}

fn chunk(id: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + payload.len() + 1);
    out.extend_from_slice(id);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    if !payload.len().is_multiple_of(2) {
        out.push(0);
    }
    out
}

fn push_gen(out: &mut Vec<u8>, op: u16, amount: u16) {
    out.extend_from_slice(&op.to_le_bytes());
    out.extend_from_slice(&amount.to_le_bytes());
}

fn push_bag(out: &mut Vec<u8>, gen: u16, modulator: u16) {
    out.extend_from_slice(&gen.to_le_bytes());
    out.extend_from_slice(&modulator.to_le_bytes());
}

fn push_name(out: &mut Vec<u8>, name: &str) {
    let mut bytes = [0u8; 20];
    let raw = name.as_bytes();
    let len = raw.len().min(20);
    bytes[..len].copy_from_slice(&raw[..len]);
    out.extend_from_slice(&bytes);
}

fn push_phdr(out: &mut Vec<u8>, name: &str, program: u16, bank: u16, bag: u16) {
    push_name(out, name);
    out.extend_from_slice(&program.to_le_bytes());
    out.extend_from_slice(&bank.to_le_bytes());
    out.extend_from_slice(&bag.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
}

fn push_inst(out: &mut Vec<u8>, name: &str, bag: u16) {
    push_name(out, name);
    out.extend_from_slice(&bag.to_le_bytes());
}

struct Shdr<'a> {
    name: &'a str,
    start: u32,
    end: u32,
    loop_start: u32,
    loop_end: u32,
    sample_rate: u32,
    pitch: u8,
    correction: i8,
    sample_link: u16,
    sample_type: u16,
}

fn push_shdr(out: &mut Vec<u8>, header: Shdr<'_>) {
    push_name(out, header.name);
    for value in [
        header.start,
        header.end,
        header.loop_start,
        header.loop_end,
        header.sample_rate,
    ] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out.push(header.pitch);
    out.push(header.correction as u8);
    out.extend_from_slice(&header.sample_link.to_le_bytes());
    out.extend_from_slice(&header.sample_type.to_le_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_font_roundtrips() {
        let font = parse_soundfont(&encode_font(&FontRecipe::builtin_sine())).unwrap();
        assert_eq!(font.name(), "builtin-sine");
        assert_eq!(font.preset_count(), 1);
        let preset = font.presets().next().unwrap();
        assert_eq!((preset.bank, preset.program), (0, 0));
        assert!(font.sample_len() > 44100);
    }

    #[test]
    fn garbage_is_rejected() {
        assert!(parse_soundfont(b"not a soundfont").is_err());
    }

    #[test]
    #[ignore = "requires upstream vendor/fluidsynth fixtures"]
    fn vintage_dreams_matches_the_fluidsynth_fixture() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/vendor/fluidsynth/sf2/VintageDreamsWaves-v2.sf2"
        );
        let font = parse_soundfont(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(font.preset_count(), 136);
        // FluidSynth reports 123 playable samples and skips one ROM sample.
        assert_eq!(font.headers.len(), 124);
        assert_eq!(
            font.headers
                .iter()
                .filter(|header| header.sample_type & 0x8000 == 0)
                .count(),
            123
        );
        assert_eq!(font.samples.len(), 252_534 / 2);
        let presets: Vec<_> = font.presets().collect();
        assert!(presets.iter().any(|preset| {
            preset.name == "FM Bells 1" && preset.bank == 0 && preset.program == 0
        }));
        assert!(presets.iter().any(|preset| {
            preset.name == "TR-101 Drumset" && preset.bank == 128 && preset.program == 0
        }));
        let mut pairs: Vec<_> = presets
            .iter()
            .map(|preset| (preset.bank, preset.program))
            .collect();
        pairs.sort_unstable();
        pairs.dedup();
        assert_eq!(pairs.len(), 136);
    }

    #[test]
    #[ignore = "requires upstream vendor/fluidsynth fixtures"]
    fn sf3_decodes_enough_audio_for_the_headers() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/vendor/fluidsynth/sf2/VintageDreamsWaves-v2.sf3"
        );
        let font = parse_soundfont(&std::fs::read(path).unwrap()).unwrap();
        let playable: Vec<_> = font
            .headers
            .iter()
            .filter(|header| header.sample_rate > 0 && header.sample_type & 0x8000 == 0)
            .collect();
        let last = playable.iter().map(|header| header.end).max().unwrap_or(0);
        assert!(font.sample_len() as u32 >= last);
        assert!(font.sample_len() > 100_000);
    }

    #[test]
    fn sm24_low_byte_adds_sub_16bit_precision() {
        let mut recipe = FontRecipe::sine(0.05, 441.0);
        recipe.sm24_fill = Some(0x80);
        let wide = parse_soundfont(&encode_font(&recipe)).unwrap();
        let plain = parse_soundfont(&encode_font(&FontRecipe::sine(0.05, 441.0))).unwrap();
        let expected_delta = 128.0 / 8_388_608.0; // +0.5 of a 16-bit LSB
        for index in 0..200 {
            let delta = wide.sample_at(index as isize) - plain.sample_at(index as isize);
            assert!(
                (delta - expected_delta).abs() < 1.0e-7,
                "sample {index}: expected delta {expected_delta}, got {delta}"
            );
        }
    }
}
