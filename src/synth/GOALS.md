# `fluidsynth-rs` Fork — Engineering Goals & Specification for **rSynth**

This document defines the exact requirements, architecture, build constraints, and Rust API goals for creating a custom fork of `fluidsynth-rs` (including its underlying `-sys` bindings and native FluidSynth C build) suitable as the main synthesis engine for **rSynth**.

---

## 1. Context: How rSynth Works Today

**rSynth** is a standalone 64-bit Windows (`x86_64-pc-windows-msvc`, Rust `edition = "2021"`) SoundFont workstation, native MIDI / TabIt (`.mid`, `.midi`, `.tbt`) player, SF2 Explorer, and 16-bus hardware-style mixing console.

Currently, rSynth uses `rustysynth 1.3` with the following architecture (which the `fluidsynth-rs` fork must support cleanly):

- **Single standalone executable (`rSynth.exe`)** compiled with `#![windows_subsystem = "windows"]` — no installer, no external DLLs, no console window.
- **17 isolated synthesizer instances running concurrently:**
  - **16 channel buses (`ch = 0..16`)**: each MIDI channel owns its own independent `Synthesizer` instance so rSynth can extract isolated per-channel stereo `f32` audio, apply smoothed CC7/CC11 volume/expression, run per-track 64-bit VST2 effect chains, 12-band EQ, 4-algorithm stereo reverb, faders (+24 dB), pan, and limiters before summing to the master bus.
  - **1 SF2 Explorer audition synth**: lets users click/drag an 88/128-key virtual piano to audition any bank/patch from any inspected SoundFont independently of the mixer.
- **Shared SoundFonts across instances:**
  - One **Global SoundFont** (`Arc<SoundFont>`) can be shared across all 16 channel synths plus the audition synth.
  - Any channel can optionally load a **Custom Channel SoundFont** (`Option<Arc<SoundFont>>`).
  - A **built-in `GeneralUser-GS.sf2`** (~30 MB) is embedded directly in the binary via `include_bytes!()` and must load purely from memory (`&'static [u8]`) with **zero temp files written to disk**.
- **CPAL real-time audio callback (WASAPI & ASIO):**
  - Supports sample rates `44100`–`192000+` Hz and ASIO buffers as small as **`64` samples**.
  - Renders non-interleaved planar `(&mut [f32], &mut [f32])` audio per bus.

### Why We Want a Custom `fluidsynth-rs` Fork
1. **SF3 (`.sf3` Ogg Vorbis-compressed SoundFonts)** support alongside full **`.sf2`** support (and **`.dls`** as a bonus if cleanly achievable without heavy dependencies).
2. **FluidSynth's SoundFont 2.04 spec fidelity**: full modulator support, resonant low-pass filters, LFOs, envelopes, chorus/reverb options, and cleaner handling of complex SoundFonts.
3. **Zero Windows distribution pain**: upstream `fluidsynth-rs` / `fluidsynth-sys` crates typically require external `.dll`s, `vcpkg`, `pkg-config`, GLib, or libsndfile, and expose unsafe/un-shareable wrappers designed around a single global FluidSynth audio driver rather than 17 lock-free planar-render buses.

---

## 2. Hard Constraints (P0 — Must Have)

### 2.1 Standalone Static Windows Build (`x86_64-pc-windows-msvc`)
- **Zero external runtime DLLs**: `cargo build --release` on Windows MSVC must produce a binary with **no runtime dependencies** on `libfluidsynth*.dll`, `glib*.dll`, `libsndfile*.dll`, `libvorbis*.dll`, `libogg*.dll`, or `libwinpthread*.dll`. Everything C/C++ must be statically compiled and linked via `cc` / `cmake` in `build.rs`.
- **Zero external build prerequisites beyond standard MSVC + CMake (or pure `cc`):** Do not require the user or CI to manually install `vcpkg`, `MSYS2`, `pkg-config`, or GTK/GLib SDKs. Vendor the minimal FluidSynth + Ogg/Vorbis C sources directly inside the `-sys` crate (or fetch pinned/vendored submodules cleanly).
- **Minimal / Audio-Render-Only FluidSynth Configuration:**
  - **Disable** all FluidSynth audio drivers (WASAPI, DirectSound, WaveOut, ASIO, ALSA, PulseAudio, JACK, CoreAudio, PortAudio, SDL2, etc.).
  - **Disable** all FluidSynth MIDI drivers, CLI shell, TCP server, LADPSA, D-Bus, and audio-file renderer (`libsndfile`).
  - **Disable GLib dependency** (use FluidSynth's GLib-free / minimal OSAL / built-in lightweight threading & mutex stubs, or FluidSynth's built-in `enable-glib=OFF` / CMake standalone config) so GLib never needs to be built or linked.
  - **Enable SF3 (Vorbis) decoding statically** by vendoring minimal `libogg` + `libvorbis` (or wiring `stb_vorbis` / Rust `lewton` into FluidSynth's SF3 sample decoder hook).
- **No stdout/stderr console spam:** Install a silent / custom Rust-routed FluidSynth log handler (`fluid_set_log_function`) by default so warnings never print to stdout/stderr or disrupt Windows GUI subsystem apps. Optionally allow callers to attach a log callback for rSynth's `DebugLogger`.

### 2.2 Thread Safety & Shared In-Memory `SoundFont` (`Arc<SoundFont>`)
This is the most critical architectural gap in standard `fluidsynth-rs` wrappers:
- **In-memory loading (`from_bytes` / `Read + Seek`):**
  - Must load `.sf2` and `.sf3` directly from `&[u8]` / `impl Read + Seek` (e.g., `std::io::Cursor::new(EMBEDDED_GENERALUSER_SF2)`), without creating temporary files on disk.
  - Must also support `from_file(&Path)` cleanly with full UTF-8 / Windows Unicode path support.
- **Zero-duplication sharing across 17 `Synthesizer` instances:**
  - `SoundFont` MUST be `Send + Sync` and wrapped in `Arc<SoundFont>`.
  - Attaching the same `Arc<SoundFont>` to 17 separate `Synthesizer` instances MUST **share the decoded PCM waveform buffer (`sampledata`) in memory** rather than copying 30–500 MB of sample RAM 17 times!
  - Implementation guidance: Either implement a custom `fluid_sfloader_t` backed by the Rust `Arc<ParsedSoundFont>` (where FluidSynth synthesizers read directly from shared immutable sample slices and preset structs), or share the underlying `fluid_sfont_t` sample buffer via reference-counted shared pointers safely with no cross-thread mutation of sample data.
  - Ensure `Synthesizer` is `Send` (each `fluid_synth_t` instance has strictly independent mutable voice/channel state and no shared unsynchronized C globals).

### 2.3 Real-Time Audio Callback Safety (64-Sample ASIO Ready)
- `Synthesizer::render(&mut self, left: &mut [f32], right: &mut [f32])` MUST:
  - Write planar non-interleaved stereo `f32` audio (matching `left.len() == right.len()`).
  - Perform **zero heap allocations**, **zero disk I/O**, and **zero contending locks** inside the render call.
  - Handle arbitrary frame counts (including non-multiple-of-64 sizes like `64`, `100`, `128`, `256`, `480`, `512`, `1024`, `4096`) smoothly without ring-buffer glitches or leftover-frame latency bugs.
  - **Reset output buffers or document overwrite semantics clearly:** prefer `render` overwriting/filling `left` and `right` cleanly (note: `rustysynth` overwrites `left`/`right`, and rSynth zeroes `ch_l`/`ch_r` beforehand).
- MIDI dispatch methods called from the audio thread (`process_midi_message`, `note_on`, `note_off`, `note_off_all`, `reset_controllers`) must also be allocation-free and real-time safe.

---

## 3. SoundFont Introspection & Explorer Requirements

rSynth's **SF2 Explorer** tab and **zone-aware velocity protection** inspect SoundFont metadata without playing audio. The forked `SoundFont` type MUST expose clean, safe Rust introspection APIs:

1. **Preset Catalog (`presets`):**
   - Enumerate every preset in the loaded `.sf2`/`.sf3` with:
     - `bank: u16` (supporting `0..=16383`, specifically Bank `128` for GM percussion)
     - `patch: u8` (`0..=127`)
     - `name: &str` (trimmed cleanly)
2. **Per-Preset Active Key Zones (`key_zones`):**
   - For any preset `(bank, patch)`, expose the active MIDI key ranges `Vec<(u8, u8)>` (intersecting preset zones and linked instrument zones, sorted and deduplicated; defaulting to `[(0, 127)]` if global/unrestricted).
   - Used by rSynth to draw the blue active sample-range strip above the virtual piano keyboard.
3. **Zone-Level Region & Attenuation Inspection:**
   - Expose preset regions and instrument regions (`key_range_start`, `key_range_end`, `velocity_range_start`, `velocity_range_end`, `initial_attenuation_db`, `instrument_name`, `instrument_id`), OR a built-in helper query returning matched zones for `(bank, patch, key, velocity)`.
   - Needed by rSynth's `compute_zone_safe_velocity` and `inspect_sf2_note_zones` debug logging.
4. **Preset Name Lookup with Bank-0 Fallback:**
   - Fast lookup by `(bank, patch)` with clean fallback to `(0, patch)` when an alternate bank isn't defined in the SoundFont.

---

## 4. Synthesis, MIDI Protocol & Gain Calibration Requirements

### 4.1 MIDI Message Coverage
Expose `process_midi_message(&mut self, channel: i32, status_or_cmd: i32, data1: i32, data2: i32)` (supporting `0x80`–`0xE0` with status bytes that may include channel nibble `0x90 | ch` or masked command `0x90`), plus typed helpers:
- `note_on(channel: i32, key: i32, velocity: i32)` (`vel == 0` treated as Note Off)
- `note_off(channel: i32, key: i32)`
- **Targeted single-note release:** `process_midi_message(ch, 0x80, key, 0)` must cleanly release only that pitch on that channel (used when Rabit Direct Link disconnects with held notes).
- `note_off_all(&mut self, immediate: bool)`:
  - `immediate == true`: instant silence (`all_sounds_off` across all 16 channels) for MIDI Panic / Seek / Stream Switch.
  - `immediate == false`: release all held notes naturally (`all_notes_off` across all 16 channels).
- **Bank Select (`CC 0` MSB / `CC 32` LSB) & GM Percussion (`Bank 128`):**
  - Default MIDI bank-select mode must cleanly support rSynth's convention (`ch == 9` -> Bank `128`, `CC0` / `CC32` bank switching for `0..=127`). Verify `CC0 = 128` works out of the box (note: FluidSynth's `synth.midi-bank-select` `"gs"` vs `"mma"` vs `"gm"` treats `CC0 = 128` differently — **test and configure default `midi-bank-select` so `CC0 = 128` on channel 9 (10) reliably selects percussion Bank 128 without silently failing!** Expose `BankSelectMode` in settings too).
- **RPN 0 (Pitch Bend Sensitivity) & NRPN:**
  - Verify `CC 101=0, CC 100=0, CC 6=24, CC 38=0` sets ±24 semitones pitch bend range (required for Rabit Direct Link compatibility).
- **Controller State Reset (`reset_controllers`):**
  - Provide a dedicated method (corresponding to MIDI `CC 121` / controller reset across channels, or resetting Volume `CC7=100`, Expression `CC11=127`, Pan `CC10=64`, Modulation `CC1=0`, Reverb `CC91=40`, Chorus `CC93=0`, Sustain `CC64=0`, Pitch Bend `8192`) **without wiping active Bank Select / Program Change selections or resetting SoundFonts**.

### 4.2 Gain Calibration, CC7/CC11 & Internal Effects
- **Output Headroom & Gain Calibration:**
  - Document the exact linear gain scaling relative to `rustysynth` (where `rustysynth` at `gain = 1.0` outputs soft levels boosted by `16.0` in rSynth).
  - Expose `set_gain(gain: f32)` (and `set_master_volume` alias if helpful) with clear, clip-free default calibration documented for rSynth.
- **Internal Reverb & Chorus Control:**
  - rSynth has its own per-track 4-algorithm stereo reverb, 12-band EQ, and VST2 racks, **but** MIDI files also emit `CC 91` (Reverb Send) and `CC 93` (Chorus Send).
  - Expose clean toggles & configuration on `SynthesizerSettings` and `Synthesizer`:
    - `enable_reverb: bool`, `enable_chorus: bool` (and runtime `set_reverb_enabled(bool)` / `set_chorus_enabled(bool)`).
    - Expose FluidSynth reverb/chorus parameters if callers choose to enable internal synth FX.
- **Interpolation Quality & Polyphony:**
  - Expose interpolation method (`None`, `Linear`, `FourthOrder`, `SeventhOrder`) on `Synthesizer` / `SynthesizerSettings` (defaulting to `FourthOrder`).
  - Support at least `256` simultaneous voices per synth instance (configurable in `SynthesizerSettings`), with graceful voice stealing.
  - Expose **`active_voice_count(&self) -> usize`** (wrapping `fluid_synth_get_active_voice_count`) so rSynth's bottom status bar can display true SoundFont voice polyphony!
- **Low-Velocity Response (`vel = 1..20`):**
  - Test and document how FluidSynth scales attenuation (`96 dB` vs `144 dB` convex/concave dB velocity curve) on soft notes so rSynth knows whether its `compute_zone_safe_velocity` boost is still needed or should be bypassed/adjusted when using FluidSynth.

---

## 5. Target Rust API Sketch

Keeping method ergonomics close to `rustysynth` minimizes migration churn in `rSynth/src/midi_engine.rs` while adding FluidSynth's extra capabilities:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterpolationMethod {
    None,
    Linear,
    FourthOrder, // default
    SeventhOrder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BankSelectMode {
    Gm,
    Gs,
    Xg,
    Mma, // check & document which handles Bank 128 percussion + CC0/CC32 best
}

#[derive(Debug, Clone)]
pub struct SynthesizerSettings {
    pub sample_rate: i32,
    pub polyphony: usize,                 // default: 256
    pub enable_reverb: bool,              // default: true (or configurable)
    pub enable_chorus: bool,              // default: true (or configurable)
    pub interpolation: InterpolationMethod,
    pub bank_select_mode: BankSelectMode,
    pub gain: f32,                        // calibrated linear gain
}

impl SynthesizerSettings {
    pub fn new(sample_rate: i32) -> Self { /* ... */ }
}

pub struct SoundFont { /* Arc<SharedSoundFontData> — Send + Sync */ }

impl SoundFont {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, SynthError>;
    pub fn new<R: std::io::Read + std::io::Seek>(reader: &mut R) -> Result<Self, SynthError>;
    pub fn from_file(path: impl AsRef<std::path::Path>) -> Result<Self, SynthError>;

    pub fn format(&self) -> SoundFontFormat; // Sf2 | Sf3 (| Dls if supported)
    pub fn presets(&self) -> &[PresetMetadata];
    pub fn preset_key_zones(&self, bank: u16, patch: u8) -> Option<&[(u8, u8)]>;
    pub fn find_matching_zones(&self, bank: u16, patch: u8, key: u8, vel: u8) -> Vec<ZoneMatch>;
}

pub struct Synthesizer { /* Send, wraps fluid_synth_t + Arc<SharedSoundFontData> */ }

impl Synthesizer {
    pub fn new(soundfont: &Arc<SoundFont>, settings: &SynthesizerSettings) -> Result<Self, SynthError>;

    /// Swap the SoundFont on an existing synth without re-allocating audio engine settings if desired,
    /// or create a new Synthesizer cleanly.
    pub fn set_soundfont(&mut self, soundfont: &Arc<SoundFont>) -> Result<(), SynthError>;

    pub fn set_gain(&mut self, gain: f32);
    pub fn set_master_volume(&mut self, gain: f32); // convenience alias for set_gain
    pub fn set_reverb_enabled(&mut self, enabled: bool);
    pub fn set_chorus_enabled(&mut self, enabled: bool);
    pub fn set_interpolation(&mut self, method: InterpolationMethod);

    pub fn process_midi_message(&mut self, channel: i32, command: i32, data1: i32, data2: i32);
    pub fn note_on(&mut self, channel: i32, key: i32, velocity: i32);
    pub fn note_off(&mut self, channel: i32, key: i32);
    pub fn note_off_all(&mut self, immediate: bool);
    pub fn reset_controllers(&mut self);

    pub fn active_voice_count(&self) -> usize;
    pub fn render(&mut self, left: &mut [f32], right: &mut [f32]);
}
```

---

## 6. Deliverables & Verification Checklist

Before declaring the `fluidsynth-rs` fork ready for integration into rSynth, verify all of the following:

1. **Static Windows MSVC Build Check:**
   - `cargo build --release --target x86_64-pc-windows-msvc` succeeds cleanly out of the box with no external `vcpkg` or `pkg-config` steps.
   - `dumpbin /dependents` (or PE import inspection) on a test executable confirms **zero dependencies** on any FluidSynth, GLib, Ogg, Vorbis, or MinGW DLLs — only standard Windows system DLLs (`KERNEL32.dll`, etc.).
2. **In-Memory SF2 & SF3 Loading Tests (`cargo test`):**
   - Load `.sf2` and `.sf3` via `SoundFont::from_bytes` (`include_bytes!`-style static slice) and `SoundFont::from_file`.
   - Confirm `.sf3` Ogg Vorbis samples decode cleanly and render audible non-zero waveforms.
3. **17-Instance Shared Memory & Concurrency Test:**
   - Spawn 17 `Synthesizer` instances sharing one `Arc<SoundFont>`.
   - Assert memory delta per additional `Synthesizer` is tiny (voices/filters state only, **not** sample PCM copies).
   - Render 64-sample blocks concurrently across channels and confirm clean, click-free `f32` output.
4. **MIDI & SoundFont Spec Verification:**
   - Verify `Bank 128` percussion works via `CC0 = 128` + `Program Change` on Channel 10 (`ch = 9`).
   - Verify `RPN 0` pitch bend range (`CC 101=0, CC 100=0, CC 6=24, CC 38=0`) yields ±24 semitones bend.
   - Verify `note_off_all(true)` immediately zeroes active voices (`active_voice_count() == 0`) while `note_off_all(false)` lets release envelopes decay naturally.
   - Verify `reset_controllers()` resets modulation/sustain/pitch/pan/CC7/CC11/CC91/CC93 while keeping current Bank & Program intact.
5. **Zone & Preset Metadata Parity:**
   - Verify `presets()` and `preset_key_zones(bank, patch)` accurately return every bank/patch and key zone range (`0..=127`), plus attenuation metadata for `find_matching_zones`.
6. **Clean Teardown & Quiet Logging:**
   - Repeatedly create/drop `SoundFont` and `Synthesizer` instances in a loop with zero leaks and zero stdout/stderr output under default log settings.
7. **Migration Notes (`MIGRATING_FROM_RUSTYSYNTH.md` or README section):**
   - Document exact gain calibration multiplier compared to `rustysynth`, whether `compute_zone_safe_velocity` should be adjusted/disabled for FluidSynth's attenuation curve, and any `Cargo.toml` feature flags (`sf3`, `dls`, `static`).
