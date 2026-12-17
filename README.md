<p align="center">
  <img src="https://raw.githubusercontent.com/Roph/rSynth/refs/heads/main/assets/logo.png" alt="rSynth Logo" />
</p>
<h1 align="center">rSynth</h1>

<p align="center">
  <strong>A standalone, low-latency 16-bus Windows SoundFont (<code>.sf2</code>) workstation, native MIDI &amp; TabIt (<code>.tbt</code>) player, SoundFont explorer, and hardware-style mixing console.</strong>
</p>

<p align="center">
  Made in homage to <strong>VSampler</strong> and <strong>Vanbasco</strong>. <em>rip...</em>
</p>

---

## Overview

**rSynth** runs **16 discrete rust SoundFont synth engines in parallel**, plus a dedicated audition engine for browsing SoundFonts. Incoming MIDI flows through independent per-channel DSP chains and VST2 plugin racks.

---

## Key Features


<p align="center">
 <img width="974" height="687" alt="image" src="https://github.com/user-attachments/assets/3cdebc9f-fe18-4623-9a8a-391a2e9de35a" />
</p>

- **16-Channel Mixer**
  - Independent stereo buses plus a Master bus with logarithmic faders, linkable L/R trim, equal-power panning, Mute / Solo / Limiter switches, and soft-knee or hard peak limiting.
  - Pre-fader (*Instrument*) and post-fader (*Output*) LED meters (`-60 dBFS` to `+6 dBFS`), clip indicators, per-channel MIDI activity LEDs, live CPU/RAM/polyphony monitoring.
  - Click-free smoothed `CC7` (Volume) / `CC11` (Expression) stage and zone-aware low-velocity protection to preserve delicate pianissimo notes. Kinda fighting RustySynth attenuation here. rSynth will read velocity layers from active patches and dynamically boost the quietest notes (1-10 velocity, <20 track volume) as high as possible while staying in the same velocity sample group before passing them to be synthesized, then filter the returning audio volume back down to where it should be before handing off for mixing.

 
<p align="center">
<img width="974" height="687" alt="image" src="https://github.com/user-attachments/assets/7619a4b7-4596-4cdc-a00a-9faf4b15b116" />
</p>
  
- **Multi-SoundFont Routing & SF2 Explorer**
  - Load a Global `.sf2` or assign per-channel custom `.sf2` overrides, track `CC0`/`CC32` Bank Select and Program Change messages in real time, or lock (`LCK`) channels to specific presets.
  - Browse any SoundFont in the **SF2 Explorer** Patch × Bank grid, view active key zones, audition on a velocity-sensitive virtual keyboard, and assign selected instruments directly to channels – playing instruments from multiple SF2s is supported.
- **Per-Track DSP & 64-Bit VST2 Effect Hosting**
  - **4-Algorithm Stereo Reverb, 12-Band Stereo Graphic EQ & Sequential 64-Bit VST2 Racks**. All effects can be saved as presets or copied in their current state to other/all channels. For VSTs, this automatically spawns a cloned VST on the destination channel(s).

 
<p align="center">
<img width="974" height="687" alt="image" src="https://github.com/user-attachments/assets/27e21d7d-b3f5-4a18-a57f-163a66335ff5" />
</p>

- **Built-In MIDI & Native TabIt Player**
  - Play `.mid`, `.midi`, and `.tbt` files directly with a built-in playlist.
  - Live **16-track note LED piano visualizer**, made in homage to Vanbasco’s Karaoke Player’s MIDI display.
  - Tabit to MIDI file conversion is supported; right-click any `.tbt` in the playlist.
  - Synth bypass: use rSynth entirely as just a standalone MIDI/TabIt player and route the output to your own MIDI software/device.
- **Audio I/O, Recording & Workflow**
  - Native midi-over-pipe input, negating the need for a driver-based virtual MIDI cable. Aimed at my [Rabit](https://github.com/Roph/Rabit) notation app, though will play from any source. 
  - **WASAPI** and **ASIO** audio output. Built-in ear-bleeding protection when switching devices; queued SMF events are flushed rather than all played at once. *(ask me how I know...)*
  - **24-bit stereo WAV recording** with optional simultaneous capture of live external MIDI input to a matching `.mid` file.
  - **Custom CC Remapping Matrix** (e.g., `CC91 reverb → CC7 volume`) with optional bypass during local file playback. Mainly inspired by TabIt, which never supported sending true CC7 track volume, but if we repurpose reverb as volume and remap it in rSynth, this lets us gradually fade in/out ringing notes.
  - **Drag-and-Drop** support for `.sf2`, `.mid`/`.midi`/`.tbt`, sessions/presets (`.json`), and `.dll` plugins, plus you may send rSynth `.sf2` or `.mid`/`.midi`/`.tbt` files via the Windows “Open With...” dialog.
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
