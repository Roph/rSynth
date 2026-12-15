# Migrating from rustysynth

rSynth's synthesis engine moved from `rustysynth 1.3` to the pure-Rust
`fluidsynth-rs` fork (MIT), per `src/synth/GOALS.md`. This document records
the API mapping, the measured gain calibration, and every deliberate
behavioral difference, so a future reader can tell an intentional change
from a regression.

## Dependency

```toml
# Cargo.toml
fluidsynth-rs = { git = "https://github.com/sheacode/fluidsynth-rs.git", branch = "rsynth-integration" }
```

The branch carries the rSynth adapter API (Arc-shared fonts, planar render,
`process_midi_message`, SF2 introspection). Once the fork's PR into
`Roph/fluidsynth-rs` merges, retarget the dependency to
`Roph/fluidsynth-rs` `main` and drop the branch pin. The crate is pure Rust
(`lewton` is the only dependency, `#![forbid(unsafe_code)]`), so the
zero-external-DLL goal holds: no `libfluidsynth*.dll`, no GLib, no vcpkg.

## API mapping

| rustysynth 1.3 | fluidsynth-rs (fork) | Notes |
|---|---|---|
| `SoundFont::new(&mut reader)` | `parse_soundfont(&bytes)` | parses from a byte slice; embedded fonts go through `parse_soundfont(EMBEDDED_GENERALUSER_SF2)` with no cursor and no temp files |
| `Synthesizer::new(&sf2, &SynthesizerSettings::new(sr))` | `Synth::new(Settings { sample_rate: sr, ..Settings::default() })` | infallible; no per-synth font copy |
| (font ownership) | `synth.attach_soundfont(Arc<SoundFont>) -> u32` | one decoded font shared across all 17 synths; each synth keeps its own voice/effect state |
| `synth.process_midi_message(ch: i32, status: i32, d1: i32, d2: i32)` | `synth.process_midi_message(channel: u8, status: u8, d1: u8, d2: u8) -> Result<(), Error>` | explicit channel; `Result` swallowed with `let _ =` as before |
| `synth.note_on(ch, key, vel: i32)` | `synth.note_on(channel: u8, key: u8, vel: u8) -> Result<usize, Error>` | |
| `synth.note_off(ch, key)` | `synth.note_off(channel: u8, key: u8) -> Result<(), Error>` | |
| `synth.note_off_all(immediate)` | unchanged | |
| `synth.set_master_volume(v)` | unchanged (alias of `set_gain`) | |
| `synth.render(&mut left, &mut right)` | `synth.render_planar(&mut left, &mut right)` | same planar overwrite semantics |
| `sf2.get_presets()` / `get_instruments()` | `sf2.presets()`, `preset_key_zones`, `find_matching_zones`, `preset_name`, `preset_name_with_fallback` | introspection layer rebuilt on these (see below) |

## Gain calibration (GOALS §4.2)

Measured with the fork's `gain_calibration_vs_rustysynth` test
(GeneralUser-GS.sf2, key 60, velocity 100, 1 s @ 44.1 kHz, RMS of the left
channel):

| Engine | Setting | RMS |
|---|---|---|
| rustysynth | gain 1.0, `set_master_volume(16.0)` (old HEADROOM_BOOST) | 0.848306 |
| fluidsynth-rs | gain 0.2 (crate default) | 0.002363 |
| fluidsynth-rs | gain 1.0 | 0.011816 |
| fluidsynth-rs | gain 3.2 | 0.037812 |

The engine scales perfectly linearly with gain (ratio/gain is constant at
0.011815-0.011816 across all three measurements). Two facts drive the port:

1. **rSynth's render loop divides the engine output by the engine gain**
   (`inv_boost = 1.0 / ENGINE_GAIN`), so the engine gain cancels out of the
   final level. Matching the rustysynth-era loudness therefore cannot be
   done by picking `ENGINE_GAIN`; it needs an explicit trim factor.
2. **rustysynth's gain-1.0 output was 4.49x hotter** than the engine's
   (0.053019 vs 0.011816 RMS after undoing the old 16.0 boost).

`src/config.rs` now carries:

```rust
pub(crate) const ENGINE_GAIN: f32 = 1.0;       // set_master_volume value
pub(crate) const ENGINE_LEVEL_TRIM: f32 = 4.487; // 0.053019 / 0.011816
```

and the three normalization sites use `ENGINE_LEVEL_TRIM / ENGINE_GAIN`
where they used `1.0 / HEADROOM_BOOST`. `ENGINE_GAIN = 1.0` keeps the engine
deep in its linear region (calibration-note peaks far below any limiter
threshold), so the trim normalizes exactly.

**These values are provisional** until the Windows calibration run confirms
them on the target machine; update both the constant and this table if the
Windows numbers differ.

### Engine limiter: off

`Settings { limiter: false, .. }` in both synth constructors. rustysynth had
no engine limiter — rSynth's per-track limiter (and master chain) owned peak
control, and the render-loop trim assumed a linear engine. An active engine
limiter would insert a second nonlinear stage ahead of the trim, changing
the compression character and breaking the linear normalization. The
engine limiter stays available as a future safety net if desired.

### Reverb / chorus

Both engines ship internal reverb+chorus enabled by default (rustysynth:
`DEFAULT_ENABLE_REVERB_AND_CHORUS = true`, CC91/CC93 drive the sends;
fluidsynth-rs: `Settings { reverb: true, chorus: true }` defaults). rSynth's
message flow is unchanged, so sends behave the same way; the algorithms
differ, which is part of the new engine's character. rSynth's own per-track
StereoReverb is untouched and stacks on top, as before.

## Behavioral differences

1. **Preset catalog zones are merged.** `Sf2Catalog::from_soundfont` now uses
   `preset_key_zones`, which intersects preset/instrument zones and merges
   overlapping or adjacent ranges into one. The old code kept raw sorted
   ranges. Display-only effect (the explorer's key-range strips); playback
   never consults the catalog.
2. **Broken fonts fall back differently.** If a preset zone's linked
   instrument is missing/invalid, the old catalog used the preset's own key
   range; the engine skips such zones, and a preset with no playable zones
   at all falls back to the full 0-127 range (same fallback as before, just
   reached via a different condition).
3. **Debug-log zone inspector lost instrument names.** The engine does not
   parse instrument names yet, so `inspect_sf2_note_zones` reports
   `Inst#<index> sample#<id>` instead of `Inst='<name>'`, and the combined
   preset+instrument attenuation as `totalAtt` instead of separate
   `presetAtt`/`instAtt`. Match/no-match behavior and zone counts are
   unchanged. Parsing `inst` records is a planned engine follow-up.
4. **CC0/CC32 accept 0..=255.** Required for the rSynth/rustysynth
   convention of sending CC0 = 128 to select bank 128 (GS drum bank). Every
   other controller clamps to the MIDI-spec 0..=127.
5. **Out-of-range note keys are rejected.** `note_on`/`note_off` with
   key > 127 return `Err`, swallowed by the existing `let _ =` patterns.
   The audition path clamps keys before calling anyway.
6. **Channel 9 is pinned to the GM drum bank inside the engine**, regardless
   of CC0/CC32. rSynth's ch9 handling (resolve_midi_bank → 128, CC0 = 128
   sends) is kept unchanged; the engine simply ignores bank selects on ch9.
7. **Pitch bend semantics match.** The engine implements the same
   `(data2 << 7) | data1` 14-bit bend with configurable range; the contract
   suite verifies CC6-scaled bends exactly (CC6 = 2/4/6/12/24 produce +2/4/6/
   12/24 semitones at full-up bend).
8. **Global preset zones are applied (SF2 §7.3).** Some SoundFonts — every
   one of GeneralUser-GS's 287 presets, in fact — carry a first preset zone
   with no instrument link whose generators shape the whole preset:
   attenuation, envelopes, filter cutoff, LFOs, reverb send. rustysynth
   silently ignored such zones; the fork applies their generators additively,
   per SF2 §7.3 and the §8.1.2 offset semantics, in both the render path and
   introspection. FluidSynth's loader keeps the first global zone and
   discards later instrumentless ones (`fluid_sffile.c` `load_pgen`, citing
   spec §7.3); where its voice path consumes the kept zone's generators was
   not identified during this migration — flagged as a follow-up for the
   fork's author. For rSynth this means GeneralUser's 64 presets with
   non-zero global attenuation (Grand Piano among them) play with the font
   author's intended shaping — audibly different from the rustysynth era and
   closer to the spec.
9. **rustysynth's 40% attenuation rule is gone.** rustysynth applied only
   40% of initial attenuation (and 50% of initial filter Q) at voice start,
   following Polyphone's convention (`voice.rs:137-143`); the fork applies
   100% per FluidSynth's `fluid_cb2amp`. The gain calibration above measured
   the net effect.

## Unchanged by design

- 17-synth architecture (16 channel buses + audition), `Arc<SoundFont>`
  sharing, embedded GeneralUser-GS.sf2 via `include_bytes!` (now parsed
  straight from the static slice — no cursor, no temp files).
- CPAL planar output path, per-track chain (VST/EQ/reverb/fader/limiter),
  velocity-trim and CC7/CC11 smoothing, seek/panic reset flows.
- `note_off_all(true)` on silence paths; synth rebuild on sample-rate
  change and font swap.
- The engine additionally offers `reset_controllers`, `all_sounds_off`,
  `all_notes_off` and scheduled `load_midi`/`handle_midi` for future
  simplification of the seek path; not adopted in this migration.

## Fork fixes found during parity verification

The dual-compile parity harness (old rustysynth-based introspection vs the
ported engine-based introspection, compared on GeneralUser-GS.sf2) caught a
real engine bug: `find_matching_zones` divided generator 48 by 100, but the
SF2 spec's "centibels" for generator 48 are 1/10 dB (SF2.01 §8.1.3 #48;
FluidSynth's `fluid_cb2amp`: "an attenuation in 'centibels' (1/10 dB)"), so
reported attenuation was 10x too small — inconsistent with the render path's
`cb_to_amp` (10^(-cb/200)) and with rustysynth's own getter (`0.1 * raw`).
Fixed in the fork (`rsynth-integration` @ `6d92441`): `/10.0`, corrected
`ZoneMatch` docs, and a new contract test `attenuation_reports_deci_bel_units`
pinning raw/10 against binary-decoded GeneralUser values (160 raw = 16.0 dB
at vel 1, 240 raw = 24.0 dB at vel 127).

## Verification status

- Fork-side contract suite: 32/32 on Linux (including against the real
  GeneralUser-GS.sf2/SF3 and the new attenuation-unit test), `cargo test
  --lib` 35/38 and `features` 29/30 — the failures are pre-existing
  missing-asset environment gaps.
- Parity harness (dual-compile, GeneralUser-GS.sf2): preset catalog (19
  banks / 287 presets, names, merged key zones) 0 diffs; `lookup_preset_name`
  582 checks 0 diffs; `inspect_sf2_note_zones` 738 checks 0 count diffs;
  `compute_zone_safe_velocity` 257,278 checks, 13,108 diffs — every diff
  traced to a preset with a global preset zone (62 direct, plus B9:P0 and
  B77:P0 which fall back to B0:P0): the intentional §7.3 behavior of
  difference item 8, not a regression.
- Wiring type-check: the `wiring_check` bin compiles every ported call
  pattern against the fork API and smoke-renders a note through the ported
  sequence (RMS 0.011816 at ENGINE_GAIN 1.0 — exactly the gain-calibration
  value).
- A full Linux `cargo check` of rSynth is not possible on the build host
  (no ALSA/JACK/X11 dev libraries for cpal/midir); the Windows target build
  and `windows/RUN_ON_WINDOWS.md` suite (PE import scan, Unicode paths,
  192 kHz RTF, gain re-measurement) are the authoritative target checks.

## License

fluidsynth-rs is MIT ("Copyright (c) 2026 fluidsynth-rs contributors"); the
dependency reproduces the notice via the crate metadata. The LGPL checkout
under the fork's `vendor/fluidsynth` is reference-only and not linked; the
engine is an independent pure-Rust implementation, so no copyleft attaches
to rSynth. The embedded GeneralUser-GS.sf2 licensing is unchanged by this
migration.