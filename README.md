<p align="center">
  <img src="https://raw.githubusercontent.com/Roph/rSynth/refs/heads/main/assets/logo.png" alt="rSynth Logo" />
</p>
<h1 align="center">rSynth 2.9.1</h1>

<p align="center">
  <strong>A fast, retro standalone low-latency 16-bus Synthesizer, MIDI player, SoundFont explorer, and hardware-style mixer.</strong>
</p>

<p align="center">
  Made in homage to <strong>VSampler</strong> and <strong>Vanbasco</strong>. <em>rip...</em>
</p>

---

## Overview

**rSynth** runs **16 discrete, bespoke SoundFont synth engines in parallel**, plus a dedicated audition engine for browsing SoundFont v2/v3 files. Incoming MIDI flows through per-channel DSP chains with 9 native effects, along with per-channel and global VST2 effect plugin racks. For instruments, rSynth supports SF2, SF3 and VST2is.

---

## Key Features


<p align="center">
 <img width="972" height="696" alt="image" src="https://github.com/user-attachments/assets/293ed68e-b49f-4418-bf27-d94c60c0ef4d" />
</p>

- **16-Channel Mixer**
  - Independent stereo buses plus a Master bus with logarithmic faders, linkable L/R trim, equal-power panning, Mute / Solo / Limiter switches, and soft-knee or hard peak limiting.
  - Pre-fader (*Instrument*) and post-fader (*Output*) LED meters (`-60 dBFS` to `+6 dBFS`), clip indicators, per-channel MIDI activity LEDs, live CPU/RAM/polyphony monitoring.
  - rSynth runs its own lean "rSynth-SF" synthesis engine, an optimized fork from fluidsynth-rs. This lets it support the full SF2.01 spec including vorbis-compressed SF3s, with a shared deduplicated sample RAM pool.

 
<p align="center">
<img width="972" height="696" alt="image" src="https://github.com/user-attachments/assets/cd2e20a2-44f1-4cf0-abb3-ebc4b550ff7a" />
</p>
  
- **Multi-SoundFont Routing & SF2/SF3 Explorer**
  - Load a Global `.sf2/.sf3` or assign per-channel custom SFs or VSTi overrides, track `CC0`/`CC32` Bank Select and Program Change messages in real time, or lock (`LCK`) channels to specific presets.
  - rSynth comes with the impressive [GeneralUser GS](https://www.schristiancollins.com/generaluser) Soundfont embedded, along with a demo session.
  - Browse any SoundFont in the **SF Explorer** Patch × Bank grid, view active key zones, audition on a velocity-sensitive virtual keyboard, and assign selected instruments directly to channels – playing instruments from multiple SFs simultaneously is possible.
- **Per-Track DSP & 64-Bit VST2 Effect Hosting**
  - **4-Algorithm Reverb, 12-Band Graphic EQ, Sequential 64-Bit VST2 Racks**. Also included are a native Simple/4 Tap delay, Compressor, Chorus, Flanger, Phaser and Distorter. All effects can be saved as presets or copied in their current state to other/all channels. For VSTs, this automatically spawns a cloned VST on the destination. channel(s).

 
<p align="center">
<img width="972" height="696" alt="image" src="https://github.com/user-attachments/assets/3a067a1b-721e-4f5f-804e-9b2c823620ca" />
</p>

- **Built-In MIDI & TabIt Player**
  - Play `.mid`, `.midi`, and `.tbt` files directly with a built-in playlist. Some MIDIs are bundled to get you listening immediately.
  - Live **16-track note LED piano visualizer**, made in homage to Vanbasco Karaoke Player’s MIDI display.
  - Tabit to MIDI file conversion is supported; right-click any `.tbt` in the playlist.
  - Synth bypass: use rSynth entirely as just a standalone MIDI/TabIt player and route the output to your own MIDI software/device.
- **Audio I/O, Recording & Workflow**
  - Native midi-over-pipe input, negating the need for a driver-based virtual MIDI cable. Aimed at my [Rabit](https://github.com/Roph/Rabit) notation app, though will play from any source.
  - **WASAPI** and **ASIO** audio output on Windows. Built-in ear-bleeding protection when switching devices; queued SMF events are flushed rather than all played at once. *(ask me how I know...)*
  - **24-bit stereo WAV recording** with optional simultaneous capture of live external MIDI input to a matching `.mid` file.
  - **Custom CC Remapping Matrix** (e.g., `CC91 reverb → CC7 volume`) with optional bypass during local file playback.
  - **Drag-and-Drop** support for `.sf2`, `.sf3`, `.mid`/`.midi`/`.tbt`, sessions/presets (`.json`), and `.dll` plugins, plus you may send rSynth `.sf2` or `.mid`/`.midi`/`.tbt` files via the “Open With...” dialog.
  - Auto-save crash recovery. Sessions, presets, and recordings by default use `%APPDATA%\rSynth`, but are configurable.

---

## Building from Source (Windows)

### Prerequisites

- [Rust & Cargo](https://rustup.rs/) (2021 edition, MSVC toolchain on Windows)
- Steinberg ASIO SDK / LLVM & Clang (if building with the default `cpal` `asio` feature enabled in `Cargo.toml`)

### Build & Run
The compiled binary will be generated at target\release\rSynth.exe.

```powershell
cargo build --release
```
