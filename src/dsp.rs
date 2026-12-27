use crate::config::*;

pub(crate) const EQ_BAND_FREQS: [f32; 12] = [
    31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 6000.0, 8000.0, 12000.0, 16000.0,
];
pub(crate) const EQ_BAND_LABELS: [&str; 12] = [
    "31", "62", "125", "250", "500", "1k", "2k", "4k", "6k", "8k", "12k", "16k",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReverbAlgorithm {
    FreeverbHall = 0,
    DattorroPlate = 1,
    ChamberRoom = 2,
    CathedralShimmer = 3,
}

impl ReverbAlgorithm {
    pub(crate) const ALL: [ReverbAlgorithm; 4] = [
        ReverbAlgorithm::FreeverbHall,
        ReverbAlgorithm::DattorroPlate,
        ReverbAlgorithm::ChamberRoom,
        ReverbAlgorithm::CathedralShimmer,
    ];

    pub(crate) fn from_u32(v: u32) -> Self {
        match v {
            1 => Self::DattorroPlate,
            2 => Self::ChamberRoom,
            3 => Self::CathedralShimmer,
            _ => Self::FreeverbHall,
        }
    }

    pub(crate) fn as_u32(self) -> u32 {
        self as u32
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::FreeverbHall => "1. Freeverb Studio Hall",
            Self::DattorroPlate => "2. Dattorro Dense Plate",
            Self::ChamberRoom => "3. Tight Wooden Chamber",
            Self::CathedralShimmer => "4. Lush Cathedral Tail",
        }
    }

    pub(crate) fn description(self) -> &'static str {
        match self {
            Self::FreeverbHall => "Balanced stereo comb/allpass tank with natural orchestral decay.",
            Self::DattorroPlate => "High-density diffused reflections ideal for vocals, pianos & snare.",
            Self::ChamberRoom => "Short, early-reflection-rich acoustic room with crisp focus.",
            Self::CathedralShimmer => "Long, wide modulated-feel tail for ambient pads & strings.",
        }
    }
}

// ============================================================================
// PURE-RUST MULTI-ALGORITHM STEREO REVERB ENGINE
// ============================================================================
pub(crate) struct CombFilter {
    pub(crate) buffer: Vec<f32>,
    pub(crate) idx: usize,
    pub(crate) filter_store: f32,
}

impl CombFilter {
    pub(crate) fn new(size: usize) -> Self {
        Self {
            buffer: vec![0.0; size.max(1)],
            idx: 0,
            filter_store: 0.0,
        }
    }

    #[inline]
    pub(crate) fn process(&mut self, input: f32, feedback: f32, damp1: f32, damp2: f32) -> f32 {
        let output = self.buffer[self.idx];
        let filtered = output * damp2 + self.filter_store * damp1;
        self.filter_store = if filtered.abs() < 1.0e-20 { 0.0 } else { filtered };
        let next = input + self.filter_store * feedback;
        self.buffer[self.idx] = if next.abs() < 1.0e-20 { 0.0 } else { next };
        self.idx += 1;
        if self.idx >= self.buffer.len() {
            self.idx = 0;
        }
        output
    }

    #[inline]
    pub(crate) fn process_damped_delay(&mut self, input: f32, damp1: f32, damp2: f32) -> f32 {
        let delayed = self.buffer[self.idx];
        let filtered = delayed * damp2 + self.filter_store * damp1;
        self.filter_store = if filtered.abs() < 1.0e-20 { 0.0 } else { filtered };
        self.buffer[self.idx] = if input.abs() < 1.0e-20 { 0.0 } else { input };
        self.idx += 1;
        if self.idx >= self.buffer.len() {
            self.idx = 0;
        }
        self.filter_store
    }
}

pub(crate) struct AllpassFilter {
    pub(crate) buffer: Vec<f32>,
    pub(crate) idx: usize,
}

impl AllpassFilter {
    pub(crate) fn new(size: usize) -> Self {
        Self {
            buffer: vec![0.0; size.max(1)],
            idx: 0,
        }
    }

    #[inline]
    pub(crate) fn process_with_gain(&mut self, input: f32, gain: f32) -> f32 {
        let buf_out = self.buffer[self.idx];
        let v = input + buf_out * gain;
        let output = buf_out - v * gain;
        self.buffer[self.idx] = if v.abs() < 1.0e-20 { 0.0 } else { v };
        self.idx += 1;
        if self.idx >= self.buffer.len() {
            self.idx = 0;
        }
        output
    }
}

pub(crate) struct StereoReverb {
    pub(crate) hall_combs_l: [CombFilter; 8],
    pub(crate) hall_combs_r: [CombFilter; 8],
    pub(crate) hall_ap_l: [AllpassFilter; 4],
    pub(crate) hall_ap_r: [AllpassFilter; 4],

    pub(crate) plate_in_ap: [AllpassFilter; 4],
    pub(crate) plate_tank_ap_l: [AllpassFilter; 2],
    pub(crate) plate_tank_ap_r: [AllpassFilter; 2],
    pub(crate) plate_delay_l: CombFilter,
    pub(crate) plate_delay_r: CombFilter,
    pub(crate) plate_state_l: f32,
    pub(crate) plate_state_r: f32,

    pub(crate) room_combs_l: [CombFilter; 4],
    pub(crate) room_combs_r: [CombFilter; 4],
    pub(crate) room_ap_l: [AllpassFilter; 2],
    pub(crate) room_ap_r: [AllpassFilter; 2],

    pub(crate) cath_combs_l: [CombFilter; 4],
    pub(crate) cath_combs_r: [CombFilter; 4],
    pub(crate) cath_ap_l: [AllpassFilter; 3],
    pub(crate) cath_ap_r: [AllpassFilter; 3],

    pub(crate) sample_rate: f32,
    pub(crate) is_silent: bool,
    pub(crate) silent_frames: u32,
}

impl StereoReverb {
    pub(crate) fn new(sample_rate: f32) -> Self {
        let scale = (sample_rate / 44100.0).max(0.5);
        let s = |n: usize| ((n as f32 * scale) as usize).max(16);
        Self {
            hall_combs_l: [
                CombFilter::new(s(1116)),
                CombFilter::new(s(1188)),
                CombFilter::new(s(1277)),
                CombFilter::new(s(1356)),
                CombFilter::new(s(1422)),
                CombFilter::new(s(1491)),
                CombFilter::new(s(1557)),
                CombFilter::new(s(1617)),
            ],
            hall_combs_r: [
                CombFilter::new(s(1139)),
                CombFilter::new(s(1211)),
                CombFilter::new(s(1300)),
                CombFilter::new(s(1379)),
                CombFilter::new(s(1445)),
                CombFilter::new(s(1514)),
                CombFilter::new(s(1580)),
                CombFilter::new(s(1640)),
            ],
            hall_ap_l: [
                AllpassFilter::new(s(556)),
                AllpassFilter::new(s(441)),
                AllpassFilter::new(s(341)),
                AllpassFilter::new(s(225)),
            ],
            hall_ap_r: [
                AllpassFilter::new(s(579)),
                AllpassFilter::new(s(464)),
                AllpassFilter::new(s(364)),
                AllpassFilter::new(s(248)),
            ],

            plate_in_ap: [
                AllpassFilter::new(s(142)),
                AllpassFilter::new(s(107)),
                AllpassFilter::new(s(379)),
                AllpassFilter::new(s(277)),
            ],
            plate_tank_ap_l: [AllpassFilter::new(s(672)), AllpassFilter::new(s(1800))],
            plate_tank_ap_r: [AllpassFilter::new(s(908)), AllpassFilter::new(s(2656))],
            plate_delay_l: CombFilter::new(s(4453)),
            plate_delay_r: CombFilter::new(s(4217)),
            plate_state_l: 0.0,
            plate_state_r: 0.0,

            room_combs_l: [
                CombFilter::new(s(487)),
                CombFilter::new(s(563)),
                CombFilter::new(s(641)),
                CombFilter::new(s(719)),
            ],
            room_combs_r: [
                CombFilter::new(s(503)),
                CombFilter::new(s(577)),
                CombFilter::new(s(653)),
                CombFilter::new(s(733)),
            ],
            room_ap_l: [AllpassFilter::new(s(211)), AllpassFilter::new(s(173))],
            room_ap_r: [AllpassFilter::new(s(223)), AllpassFilter::new(s(181))],

            cath_combs_l: [
                CombFilter::new(s(1657)),
                CombFilter::new(s(1811)),
                CombFilter::new(s(1973)),
                CombFilter::new(s(2137)),
            ],
            cath_combs_r: [
                CombFilter::new(s(1693)),
                CombFilter::new(s(1847)),
                CombFilter::new(s(2011)),
                CombFilter::new(s(2179)),
            ],
            cath_ap_l: [
                AllpassFilter::new(s(733)),
                AllpassFilter::new(s(587)),
                AllpassFilter::new(s(419)),
            ],
            cath_ap_r: [
                AllpassFilter::new(s(761)),
                AllpassFilter::new(s(613)),
                AllpassFilter::new(s(439)),
            ],
            sample_rate,
            is_silent: true,
            silent_frames: 0,
        }
    }

    pub(crate) fn process_block(
        &mut self,
        algo: ReverbAlgorithm,
        left: &mut [f32],
        right: &mut [f32],
        wet_db: f32,
        dry_db: f32,
        room_size: f32,
        width: f32,
        damp: f32,
        feedback_amt: f32,
    ) {
        let wet_gain = db_to_gain(wet_db);
        let dry_gain = db_to_gain(dry_db);

        if wet_gain <= 1e-5 {
            if (dry_gain - 1.0).abs() > 1e-4 {
                for i in 0..left.len() {
                    left[i] *= dry_gain;
                    right[i] *= dry_gain;
                }
            }
            return;
        }

        let mut in_peak = 0.0_f32;
        for i in 0..left.len() {
            in_peak = in_peak.max(left[i].abs()).max(right[i].abs());
        }
        if in_peak <= 1.0e-7 {
            if self.is_silent {
                return;
            }
        } else {
            self.is_silent = false;
            self.silent_frames = 0;
        }

        let size_norm = room_size.clamp(0.0, 1.0);
        let fb_norm = feedback_amt.clamp(0.0, 1.0);
        let combined_decay = (size_norm * 0.45 + fb_norm * 0.55).clamp(0.0, 1.0);
        let damp1 = damp.clamp(0.0, 0.95) * 0.48;
        let damp2 = 1.0 - damp1;
        let wet1 = wet_gain * (width * 0.5 + 0.5);
        let wet2 = wet_gain * ((1.0 - width) * 0.5);

        match algo {
            ReverbAlgorithm::FreeverbHall => {
                // Authentic Jezar Freeverb: 8 parallel combs + 4 series allpasses,
                // damping scaled by 0.40, and room feedback spanning 0.70..=0.98
                // (scaled down smoothly when the Feedback dial is below 100%).
                let fv_damp1 = damp.clamp(0.0, 1.0) * 0.40;
                let fv_damp2 = 1.0 - fv_damp1;
                let feedback = (0.70 + size_norm * 0.28 * (0.25 + 0.75 * fb_norm)).clamp(0.0, 0.98);
                for i in 0..left.len() {
                    let in_l = left[i];
                    let in_r = right[i];
                    let mono_in = (in_l + in_r) * 0.015;

                    let mut out_l = 0.0;
                    let mut out_r = 0.0;
                    for c in 0..8 {
                        out_l += self.hall_combs_l[c].process(mono_in, feedback, fv_damp1, fv_damp2);
                        out_r += self.hall_combs_r[c].process(mono_in, feedback, fv_damp1, fv_damp2);
                    }
                    for a in 0..4 {
                        out_l = self.hall_ap_l[a].process_with_gain(out_l, 0.5);
                        out_r = self.hall_ap_r[a].process_with_gain(out_r, 0.5);
                    }

                    left[i] = in_l * dry_gain + out_l * wet1 + out_r * wet2;
                    right[i] = in_r * dry_gain + out_r * wet1 + out_l * wet2;
                }
            }
            ReverbAlgorithm::DattorroPlate => {
                let decay = (0.45 + combined_decay * 0.48).min(0.935);
                for i in 0..left.len() {
                    let in_l = left[i];
                    let in_r = right[i];
                    let mut diff = (in_l + in_r) * 0.08;
                    diff = self.plate_in_ap[0].process_with_gain(diff, 0.75);
                    diff = self.plate_in_ap[1].process_with_gain(diff, 0.75);
                    diff = self.plate_in_ap[2].process_with_gain(diff, 0.625);
                    diff = self.plate_in_ap[3].process_with_gain(diff, 0.625);

                    let tank_in_l = diff + self.plate_state_r * decay;
                    let tank_in_r = diff + self.plate_state_l * decay;

                    let ap_l1 = self.plate_tank_ap_l[0].process_with_gain(tank_in_l, -0.70);
                    let dl_l = self.plate_delay_l.process_damped_delay(ap_l1, damp1, damp2);
                    let out_l = self.plate_tank_ap_l[1].process_with_gain(dl_l, 0.50);
                    self.plate_state_l = out_l;

                    let ap_r1 = self.plate_tank_ap_r[0].process_with_gain(tank_in_r, -0.70);
                    let dl_r = self.plate_delay_r.process_damped_delay(ap_r1, damp1, damp2);
                    let out_r = self.plate_tank_ap_r[1].process_with_gain(dl_r, 0.50);
                    self.plate_state_r = out_r;

                    left[i] = in_l * dry_gain + out_l * wet1 + out_r * wet2;
                    right[i] = in_r * dry_gain + out_r * wet1 + out_l * wet2;
                }
            }
            ReverbAlgorithm::ChamberRoom => {
                let feedback = (0.50 + combined_decay * 0.36).min(0.88);
                for i in 0..left.len() {
                    let in_l = left[i];
                    let in_r = right[i];
                    let mono_in = (in_l + in_r) * 0.018;

                    let mut out_l = 0.0;
                    let mut out_r = 0.0;
                    for c in 0..4 {
                        out_l += self.room_combs_l[c].process(mono_in, feedback, damp1, damp2);
                        out_r += self.room_combs_r[c].process(mono_in, feedback, damp1, damp2);
                    }
                    for a in 0..2 {
                        out_l = self.room_ap_l[a].process_with_gain(out_l, 0.55);
                        out_r = self.room_ap_r[a].process_with_gain(out_r, 0.55);
                    }

                    left[i] = in_l * dry_gain + out_l * wet1 + out_r * wet2;
                    right[i] = in_r * dry_gain + out_r * wet1 + out_l * wet2;
                }
            }
            ReverbAlgorithm::CathedralShimmer => {
                let feedback = (0.74 + combined_decay * 0.24).min(0.982);
                for i in 0..left.len() {
                    let in_l = left[i];
                    let in_r = right[i];
                    let mono_in = (in_l + in_r) * 0.013;

                    let mut out_l = 0.0;
                    let mut out_r = 0.0;
                    for c in 0..4 {
                        out_l += self.cath_combs_l[c].process(mono_in, feedback, damp1, damp2);
                        out_r += self.cath_combs_r[c].process(mono_in, feedback, damp1, damp2);
                    }
                    for a in 0..3 {
                        out_l = self.cath_ap_l[a].process_with_gain(out_l, 0.58);
                        out_r = self.cath_ap_r[a].process_with_gain(out_r, 0.58);
                    }

                    left[i] = in_l * dry_gain + out_l * wet1 + out_r * wet2;
                    right[i] = in_r * dry_gain + out_r * wet1 + out_l * wet2;
                }
            }
        }

        if in_peak <= 1.0e-7 {
            let mut out_peak = 0.0_f32;
            for i in 0..left.len() {
                out_peak = out_peak.max(left[i].abs()).max(right[i].abs());
            }
            if out_peak <= 1.0e-6 {
                self.silent_frames = self.silent_frames.saturating_add(left.len() as u32);
                if self.silent_frames >= (self.sample_rate * 0.25) as u32 {
                    self.is_silent = true;
                }
            } else {
                self.silent_frames = 0;
            }
        }
    }
}

// ============================================================================
// PURE-RUST 12-BAND STEREO GRAPHIC EQUALIZER (BIQUAD PEAKING FILTERS + PRE-AMP)
// ============================================================================
#[derive(Clone, Copy)]
pub(crate) struct BiquadState {
    pub(crate) b0: f32,
    pub(crate) b1: f32,
    pub(crate) b2: f32,
    pub(crate) a1: f32,
    pub(crate) a2: f32,
    pub(crate) z1_l: f32,
    pub(crate) z2_l: f32,
    pub(crate) z1_r: f32,
    pub(crate) z2_r: f32,
}

impl Default for BiquadState {
    fn default() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1_l: 0.0,
            z2_l: 0.0,
            z1_r: 0.0,
            z2_r: 0.0,
        }
    }
}

impl BiquadState {
    pub(crate) fn set_peaking(&mut self, sample_rate: f32, freq: f32, q: f32, gain_db: f32) {
        if gain_db.abs() < 0.05 {
            self.b0 = 1.0;
            self.b1 = 0.0;
            self.b2 = 0.0;
            self.a1 = 0.0;
            self.a2 = 0.0;
            return;
        }
        let nyquist = sample_rate * 0.48;
        let f0 = freq.clamp(20.0, nyquist);
        let a = 10.0_f32.powf(gain_db / 40.0);
        let w0 = 2.0 * std::f32::consts::PI * f0 / sample_rate;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / (2.0 * q);

        let b0 = 1.0 + alpha * a;
        let b1 = -2.0 * cos_w0;
        let b2 = 1.0 - alpha * a;
        let a0 = 1.0 + alpha / a;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha / a;

        let inv_a0 = 1.0 / a0;
        self.b0 = b0 * inv_a0;
        self.b1 = b1 * inv_a0;
        self.b2 = b2 * inv_a0;
        self.a1 = a1 * inv_a0;
        self.a2 = a2 * inv_a0;
    }

    #[inline]
    pub(crate) fn process_stereo(&mut self, l: f32, r: f32) -> (f32, f32) {
        let out_l = self.b0 * l + self.z1_l;
        self.z1_l = self.b1 * l - self.a1 * out_l + self.z2_l;
        self.z2_l = self.b2 * l - self.a2 * out_l;

        let out_r = self.b0 * r + self.z1_r;
        self.z1_r = self.b1 * r - self.a1 * out_r + self.z2_r;
        self.z2_r = self.b2 * r - self.a2 * out_r;

        (out_l, out_r)
    }
}

pub(crate) struct StereoGraphicEq12 {
    pub(crate) sample_rate: f32,
    pub(crate) bands: [BiquadState; 12],
    pub(crate) last_gains_db: [f32; 12],
}

impl StereoGraphicEq12 {
    pub(crate) fn new(sample_rate: f32) -> Self {
        Self {
            sample_rate,
            bands: [BiquadState::default(); 12],
            last_gains_db: [f32::NAN; 12],
        }
    }

    pub(crate) fn process_block(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        preamp_db: f32,
        gains_db: &[f32; 12],
    ) {
        let pre_gain = db_to_gain(preamp_db.clamp(-12.0, 12.0));
        let mut any_band_active = false;

        for b in 0..12 {
            let g = gains_db[b].clamp(-12.0, 12.0);
            if g.abs() >= 0.05 {
                any_band_active = true;
            }
            if (g - self.last_gains_db[b]).abs() > 0.001 || self.last_gains_db[b].is_nan() {
                self.bands[b].set_peaking(self.sample_rate, EQ_BAND_FREQS[b], 1.41, g);
                self.last_gains_db[b] = g;
            }
        }

        if !any_band_active && (pre_gain - 1.0).abs() < 1e-4 {
            return;
        }

        for i in 0..left.len() {
            let mut l = left[i] * pre_gain;
            let mut r = right[i] * pre_gain;
            if any_band_active {
                for b in 0..12 {
                    if self.last_gains_db[b].abs() >= 0.05 {
                        let (nl, nr) = self.bands[b].process_stereo(l, r);
                        l = nl;
                        r = nr;
                    }
                }
            }
            left[i] = l;
            right[i] = r;
        }
    }
}

// ============================================================================
// EXTRA BUILT-IN STEREO EFFECTS (DELAY, 4-TAP, COMP, FLANGER, CHORUS, PHASER, DIST)
// ============================================================================

#[inline]
fn lfo_sample(phase: f32, waveform: u32) -> f32 {
    // phase in [0.0, 1.0) -> returns [-1.0, 1.0]
    if waveform == 1 {
        (phase * std::f32::consts::TAU).sin()
    } else {
        // Triangle wave
        if phase < 0.25 {
            phase * 4.0
        } else if phase < 0.75 {
            2.0 - phase * 4.0
        } else {
            phase * 4.0 - 4.0
        }
    }
}

#[inline]
fn read_delay_linear(buf: &[f32], write_idx: usize, delay_samples: f32) -> f32 {
    let len = buf.len();
    if len == 0 {
        return 0.0;
    }
    let max_d = (len as f32 - 2.0).max(0.0);
    let d = delay_samples.clamp(0.0, max_d);
    let d_int = d.floor() as usize;
    let frac = d - d_int as f32;
    let idx0 = (write_idx + len - (d_int % len)) % len;
    let idx1 = (idx0 + len - 1) % len;
    buf[idx0] * (1.0 - frac) + buf[idx1] * frac
}

#[derive(Clone, Copy)]
pub(crate) struct SimpleDelayParams {
    pub(crate) delay_ms: f32,
    pub(crate) feedback: f32,
    pub(crate) wet: f32,
}

pub(crate) struct StereoSimpleDelay {
    sample_rate: f32,
    buf_l: Vec<f32>,
    buf_r: Vec<f32>,
    write_idx: usize,
    was_active: bool,
}

impl StereoSimpleDelay {
    pub(crate) fn new(sample_rate: f32) -> Self {
        let len = ((sample_rate.max(8000.0) * 2.05) as usize).max(256);
        Self {
            sample_rate: sample_rate.max(8000.0),
            buf_l: vec![0.0; len],
            buf_r: vec![0.0; len],
            write_idx: 0,
            was_active: false,
        }
    }

    pub(crate) fn clear(&mut self) {
        if self.was_active {
            self.buf_l.fill(0.0);
            self.buf_r.fill(0.0);
            self.write_idx = 0;
            self.was_active = false;
        }
    }

    pub(crate) fn process_block(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        p: SimpleDelayParams,
    ) {
        self.was_active = true;
        let delay_s = (p.delay_ms.clamp(1.0, 2000.0) * 0.001) * self.sample_rate;
        let fb = p.feedback.clamp(0.0, 0.95);
        let wet = p.wet.clamp(0.0, 1.0);
        let len = self.buf_l.len();

        for i in 0..left.len() {
            let dl = read_delay_linear(&self.buf_l, self.write_idx, delay_s);
            let dr = read_delay_linear(&self.buf_r, self.write_idx, delay_s);
            let in_l = left[i];
            let in_r = right[i];
            self.buf_l[self.write_idx] = (in_l + dl * fb).clamp(-8.0, 8.0);
            self.buf_r[self.write_idx] = (in_r + dr * fb).clamp(-8.0, 8.0);
            self.write_idx = (self.write_idx + 1) % len;
            left[i] = in_l + dl * wet;
            right[i] = in_r + dr * wet;
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct FourTapDelayParams {
    pub(crate) delay_ms: [f32; 4],
    pub(crate) mix: [f32; 4],
    pub(crate) feedback: f32,
    pub(crate) wet: f32,
}

pub(crate) struct StereoFourTapDelay {
    sample_rate: f32,
    buf_l: Vec<f32>,
    buf_r: Vec<f32>,
    write_idx: usize,
    was_active: bool,
}

impl StereoFourTapDelay {
    pub(crate) fn new(sample_rate: f32) -> Self {
        let len = ((sample_rate.max(8000.0) * 2.05) as usize).max(256);
        Self {
            sample_rate: sample_rate.max(8000.0),
            buf_l: vec![0.0; len],
            buf_r: vec![0.0; len],
            write_idx: 0,
            was_active: false,
        }
    }

    pub(crate) fn clear(&mut self) {
        if self.was_active {
            self.buf_l.fill(0.0);
            self.buf_r.fill(0.0);
            self.write_idx = 0;
            self.was_active = false;
        }
    }

    pub(crate) fn process_block(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        p: FourTapDelayParams,
    ) {
        self.was_active = true;
        let len = self.buf_l.len();
        let fb = p.feedback.clamp(0.0, 0.95);
        let wet = p.wet.clamp(0.0, 1.0);
        let mut d_s = [0.0_f32; 4];
        let mut m = [0.0_f32; 4];
        let mut max_d = 0.0_f32;
        for t in 0..4 {
            d_s[t] = (p.delay_ms[t].clamp(0.0, 2000.0) * 0.001) * self.sample_rate;
            m[t] = p.mix[t].clamp(0.0, 1.0);
            if d_s[t] > max_d && m[t] > 0.001 {
                max_d = d_s[t];
            }
        }
        let fb_d = if max_d >= 1.0 {
            max_d
        } else {
            self.sample_rate * 0.333
        };

        for i in 0..left.len() {
            let in_l = left[i];
            let in_r = right[i];
            let mut sum_l = 0.0_f32;
            let mut sum_r = 0.0_f32;
            for t in 0..4 {
                if m[t] > 0.001 && d_s[t] >= 1.0 {
                    sum_l += read_delay_linear(&self.buf_l, self.write_idx, d_s[t]) * m[t];
                    sum_r += read_delay_linear(&self.buf_r, self.write_idx, d_s[t]) * m[t];
                } else if m[t] > 0.001 {
                    sum_l += in_l * m[t];
                    sum_r += in_r * m[t];
                }
            }
            let fb_l = read_delay_linear(&self.buf_l, self.write_idx, fb_d);
            let fb_r = read_delay_linear(&self.buf_r, self.write_idx, fb_d);
            self.buf_l[self.write_idx] = (in_l + fb_l * fb).clamp(-8.0, 8.0);
            self.buf_r[self.write_idx] = (in_r + fb_r * fb).clamp(-8.0, 8.0);
            self.write_idx = (self.write_idx + 1) % len;
            left[i] = in_l * (1.0 - wet * 0.5) + sum_l * wet;
            right[i] = in_r * (1.0 - wet * 0.5) + sum_r * wet;
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct CompressorParams {
    pub(crate) threshold_db: f32,
    pub(crate) ratio: f32,
    pub(crate) release_ms: f32,
    pub(crate) output_gain_db: f32,
}

pub(crate) struct StereoCompressor {
    sample_rate: f32,
    env: f32,
    pub(crate) last_gr_db: f32,
}

impl StereoCompressor {
    pub(crate) fn new(sample_rate: f32) -> Self {
        Self {
            sample_rate: sample_rate.max(8000.0),
            env: 0.0,
            last_gr_db: 0.0,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.env = 0.0;
        self.last_gr_db = 0.0;
    }

    pub(crate) fn process_block(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        p: CompressorParams,
    ) {
        let thresh = p.threshold_db.clamp(-60.0, 0.0);
        let ratio = p.ratio.clamp(1.0, 20.0);
        let release_s = (p.release_ms.clamp(10.0, 1000.0) * 0.001).max(0.01);
        let attack_coeff = (-1.0 / (0.005 * self.sample_rate)).exp();
        let release_coeff = (-1.0 / (release_s * self.sample_rate)).exp();
        let out_gain = db_to_gain(p.output_gain_db.clamp(-12.0, 24.0));
        let slope = 1.0 - 1.0 / ratio;
        let knee = 4.0_f32;
        let mut max_gr_db = 0.0_f32;

        for i in 0..left.len() {
            let det = left[i].abs().max(right[i].abs());
            if det > self.env {
                self.env = attack_coeff * self.env + (1.0 - attack_coeff) * det;
            } else {
                self.env = release_coeff * self.env + (1.0 - release_coeff) * det;
            }
            let level_db = if self.env > 1e-6 {
                20.0 * self.env.log10()
            } else {
                -120.0
            };
            let diff = level_db - thresh;
            let gr_db = if diff <= -knee * 0.5 {
                0.0
            } else if diff < knee * 0.5 {
                let x = diff + knee * 0.5;
                slope * (x * x) / (2.0 * knee)
            } else {
                slope * diff
            };
            if gr_db > max_gr_db {
                max_gr_db = gr_db;
            }
            let gain = db_to_gain(-gr_db) * out_gain;
            left[i] *= gain;
            right[i] *= gain;
        }
        self.last_gr_db = max_gr_db;
    }
}

#[derive(Clone, Copy)]
pub(crate) struct FlangerParams {
    pub(crate) delay_ms: f32,
    pub(crate) speed_hz: f32,
    pub(crate) width_ms: f32,
    pub(crate) depth: f32,
    pub(crate) feedback: f32,
    pub(crate) lfo_wave: u32,
    pub(crate) input_gain: f32,
    pub(crate) output_gain: f32,
}

pub(crate) struct StereoFlanger {
    sample_rate: f32,
    buf_l: Vec<f32>,
    buf_r: Vec<f32>,
    write_idx: usize,
    phase: f32,
    was_active: bool,
}

impl StereoFlanger {
    pub(crate) fn new(sample_rate: f32) -> Self {
        let len = ((sample_rate.max(8000.0) * 0.05) as usize).max(128);
        Self {
            sample_rate: sample_rate.max(8000.0),
            buf_l: vec![0.0; len],
            buf_r: vec![0.0; len],
            write_idx: 0,
            phase: 0.0,
            was_active: false,
        }
    }

    pub(crate) fn clear(&mut self) {
        if self.was_active {
            self.buf_l.fill(0.0);
            self.buf_r.fill(0.0);
            self.write_idx = 0;
            self.was_active = false;
        }
    }

    pub(crate) fn process_block(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        p: FlangerParams,
    ) {
        self.was_active = true;
        let len = self.buf_l.len();
        let base_ms = p.delay_ms.clamp(0.1, 15.0);
        let width_ms = p.width_ms.clamp(0.0, 15.0);
        let depth = p.depth.clamp(0.0, 1.0);
        let fb = p.feedback.clamp(-0.95, 0.95);
        let in_g = p.input_gain.clamp(0.0, 2.0);
        let out_g = p.output_gain.clamp(0.0, 2.0);
        let d_phase = p.speed_hz.clamp(0.05, 5.0) / self.sample_rate;

        for i in 0..left.len() {
            let lfo_l = 0.5 + 0.5 * lfo_sample(self.phase, p.lfo_wave);
            let lfo_r = 0.5 + 0.5 * lfo_sample((self.phase + 0.25).fract(), p.lfo_wave);
            self.phase = (self.phase + d_phase).fract();

            let dl_s = (base_ms + width_ms * lfo_l) * 0.001 * self.sample_rate;
            let dr_s = (base_ms + width_ms * lfo_r) * 0.001 * self.sample_rate;
            let wet_l = read_delay_linear(&self.buf_l, self.write_idx, dl_s);
            let wet_r = read_delay_linear(&self.buf_r, self.write_idx, dr_s);

            let in_l = left[i] * in_g;
            let in_r = right[i] * in_g;
            self.buf_l[self.write_idx] = (in_l + wet_l * fb).clamp(-4.0, 4.0);
            self.buf_r[self.write_idx] = (in_r + wet_r * fb).clamp(-4.0, 4.0);
            self.write_idx = (self.write_idx + 1) % len;

            left[i] = (in_l * (1.0 - depth * 0.5) + wet_l * depth) * out_g;
            right[i] = (in_r * (1.0 - depth * 0.5) + wet_r * depth) * out_g;
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct ChorusParams {
    pub(crate) delay_ms: f32,
    pub(crate) speed_hz: f32,
    pub(crate) width_ms: f32,
    pub(crate) depth: f32,
    pub(crate) lfo_wave: u32,
    pub(crate) count: u32,
    pub(crate) input_gain: f32,
    pub(crate) output_gain: f32,
}

// VSampler's 7-voice chorus base offsets & speed ratios
const CHORUS_VOICE_DELAY_RATIO: [f32; 7] = [1.00, 1.94, 1.35, 0.59, 1.12, 2.00, 1.70];
const CHORUS_VOICE_SPEED_RATIO: [f32; 7] = [1.00, 1.50, 1.80, 1.20, 2.60, 2.70, 2.90];
const CHORUS_VOICE_PHASE_INIT: [f32; 7] = [0.00, 0.14, 0.29, 0.43, 0.57, 0.71, 0.86];

pub(crate) struct StereoChorus {
    sample_rate: f32,
    buf_l: Vec<f32>,
    buf_r: Vec<f32>,
    write_idx: usize,
    phases: [f32; 7],
    was_active: bool,
}

impl StereoChorus {
    pub(crate) fn new(sample_rate: f32) -> Self {
        let len = ((sample_rate.max(8000.0) * 0.08) as usize).max(256);
        Self {
            sample_rate: sample_rate.max(8000.0),
            buf_l: vec![0.0; len],
            buf_r: vec![0.0; len],
            write_idx: 0,
            phases: CHORUS_VOICE_PHASE_INIT,
            was_active: false,
        }
    }

    pub(crate) fn clear(&mut self) {
        if self.was_active {
            self.buf_l.fill(0.0);
            self.buf_r.fill(0.0);
            self.write_idx = 0;
            self.phases = CHORUS_VOICE_PHASE_INIT;
            self.was_active = false;
        }
    }

    pub(crate) fn process_block(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        p: ChorusParams,
    ) {
        self.was_active = true;
        let len = self.buf_l.len();
        let count = p.count.clamp(1, 7) as usize;
        let base_ms = p.delay_ms.clamp(0.5, 20.0);
        let width_ms = p.width_ms.clamp(0.0, 20.0);
        let depth = p.depth.clamp(0.0, 1.0);
        let base_spd = p.speed_hz.clamp(0.05, 5.0) / self.sample_rate;
        let in_g = p.input_gain.clamp(0.0, 2.0);
        let out_g = p.output_gain.clamp(0.0, 2.0);
        let norm = 1.0 / (count as f32).sqrt();

        for i in 0..left.len() {
            let in_l = left[i] * in_g;
            let in_r = right[i] * in_g;
            self.buf_l[self.write_idx] = in_l;
            self.buf_r[self.write_idx] = in_r;

            let mut wet_l = 0.0_f32;
            let mut wet_r = 0.0_f32;
            for v in 0..count {
                let wave = if v % 2 == 0 {
                    p.lfo_wave
                } else {
                    1 - p.lfo_wave.min(1)
                };
                let lfo_l = 0.5 + 0.5 * lfo_sample(self.phases[v], wave);
                let lfo_r = 0.5 + 0.5 * lfo_sample((self.phases[v] + 0.25).fract(), wave);
                self.phases[v] = (self.phases[v] + base_spd * CHORUS_VOICE_SPEED_RATIO[v]).fract();

                let vd = base_ms * CHORUS_VOICE_DELAY_RATIO[v];
                let dl_s = (vd + width_ms * lfo_l) * 0.001 * self.sample_rate;
                let dr_s = (vd + width_ms * lfo_r) * 0.001 * self.sample_rate;
                wet_l += read_delay_linear(&self.buf_l, self.write_idx, dl_s);
                wet_r += read_delay_linear(&self.buf_r, self.write_idx, dr_s);
            }
            self.write_idx = (self.write_idx + 1) % len;
            wet_l *= norm;
            wet_r *= norm;

            left[i] = (in_l * (1.0 - depth * 0.35) + wet_l * depth) * out_g;
            right[i] = (in_r * (1.0 - depth * 0.35) + wet_r * depth) * out_g;
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct PhaserParams {
    pub(crate) delay_ms: f32,
    pub(crate) speed_hz: f32,
    pub(crate) width_ms: f32,
    pub(crate) depth: f32,
    pub(crate) feedback: f32,
    pub(crate) lfo_wave: u32,
    pub(crate) input_gain: f32,
    pub(crate) output_gain: f32,
}

const PHASER_STAGES: usize = 6;

pub(crate) struct StereoPhaser {
    sample_rate: f32,
    ap_l: [f32; PHASER_STAGES],
    ap_r: [f32; PHASER_STAGES],
    zm1_l: f32,
    zm1_r: f32,
    phase: f32,
}

impl StereoPhaser {
    pub(crate) fn new(sample_rate: f32) -> Self {
        Self {
            sample_rate: sample_rate.max(8000.0),
            ap_l: [0.0; PHASER_STAGES],
            ap_r: [0.0; PHASER_STAGES],
            zm1_l: 0.0,
            zm1_r: 0.0,
            phase: 0.0,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.ap_l = [0.0; PHASER_STAGES];
        self.ap_r = [0.0; PHASER_STAGES];
        self.zm1_l = 0.0;
        self.zm1_r = 0.0;
    }

    #[inline]
    fn allpass_1(state: &mut f32, x: f32, a1: f32) -> f32 {
        let y = x * -a1 + *state;
        *state = y * a1 + x;
        y
    }

    pub(crate) fn process_block(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        p: PhaserParams,
    ) {
        let depth = p.depth.clamp(0.0, 1.0);
        let fb = p.feedback.clamp(-0.95, 0.95);
        let in_g = p.input_gain.clamp(0.0, 2.0);
        let out_g = p.output_gain.clamp(0.0, 2.0);
        let d_phase = p.speed_hz.clamp(0.05, 5.0) / self.sample_rate;
        let min_hz = (200.0 + (p.delay_ms.clamp(0.1, 10.0) - 0.1) * 160.0).clamp(120.0, 4000.0);
        let max_hz = (min_hz + p.width_ms.clamp(0.0, 10.0) * 600.0)
            .clamp(min_hz + 50.0, self.sample_rate * 0.42);
        let sr = self.sample_rate;

        for i in 0..left.len() {
            let lfo_l = 0.5 + 0.5 * lfo_sample(self.phase, p.lfo_wave);
            let lfo_r = 0.5 + 0.5 * lfo_sample((self.phase + 0.25).fract(), p.lfo_wave);
            self.phase = (self.phase + d_phase).fract();

            let f_l = min_hz + (max_hz - min_hz) * lfo_l;
            let f_r = min_hz + (max_hz - min_hz) * lfo_r;
            let t_l = (std::f32::consts::PI * f_l / sr).tan();
            let t_r = (std::f32::consts::PI * f_r / sr).tan();
            let a1_l = (1.0 - t_l) / (1.0 + t_l);
            let a1_r = (1.0 - t_r) / (1.0 + t_r);

            let in_l = left[i] * in_g;
            let in_r = right[i] * in_g;
            let mut yl = (in_l + self.zm1_l * fb).clamp(-4.0, 4.0);
            let mut yr = (in_r + self.zm1_r * fb).clamp(-4.0, 4.0);
            for st in 0..PHASER_STAGES {
                yl = Self::allpass_1(&mut self.ap_l[st], yl, a1_l);
                yr = Self::allpass_1(&mut self.ap_r[st], yr, a1_r);
            }
            self.zm1_l = yl;
            self.zm1_r = yr;

            left[i] = (in_l + yl * depth) * out_g;
            right[i] = (in_r + yr * depth) * out_g;
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct DistortionParams {
    pub(crate) level_db: f32,
    pub(crate) threshold_db: f32,
    pub(crate) noise_gate_db: f32,
    pub(crate) hi_cutoff_hz: f32,
    pub(crate) lo_cutoff_hz: f32,
    pub(crate) input_gain: f32,
    pub(crate) output_gain: f32,
}

pub(crate) struct StereoDistortion {
    sample_rate: f32,
    hp_l: f32,
    hp_r: f32,
    hp_prev_l: f32,
    hp_prev_r: f32,
    lp_l: f32,
    lp_r: f32,
    gate_env: f32,
}

impl StereoDistortion {
    pub(crate) fn new(sample_rate: f32) -> Self {
        Self {
            sample_rate: sample_rate.max(8000.0),
            hp_l: 0.0,
            hp_r: 0.0,
            hp_prev_l: 0.0,
            hp_prev_r: 0.0,
            lp_l: 0.0,
            lp_r: 0.0,
            gate_env: 0.0,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.hp_l = 0.0;
        self.hp_r = 0.0;
        self.hp_prev_l = 0.0;
        self.hp_prev_r = 0.0;
        self.lp_l = 0.0;
        self.lp_r = 0.0;
        self.gate_env = 0.0;
    }

    pub(crate) fn process_block(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        p: DistortionParams,
    ) {
        let drive = db_to_gain(p.level_db.clamp(0.0, 36.0));
        let thresh = db_to_gain(p.threshold_db.clamp(-40.0, 0.0)).max(0.01);
        let gate_thresh = db_to_gain(p.noise_gate_db.clamp(-80.0, 0.0));
        let in_g = p.input_gain.clamp(0.0, 2.0);
        let out_g = p.output_gain.clamp(0.0, 2.0);
        let sr = self.sample_rate;

        let lo_hz = p.lo_cutoff_hz.clamp(20.0, 2000.0);
        let hi_hz = p.hi_cutoff_hz.clamp(300.0, sr * 0.45);
        let hp_rc = 1.0 / (std::f32::consts::TAU * lo_hz);
        let dt = 1.0 / sr;
        let hp_alpha = hp_rc / (hp_rc + dt);
        let lp_rc = 1.0 / (std::f32::consts::TAU * hi_hz);
        let lp_alpha = dt / (lp_rc + dt);
        let gate_rel = (-1.0 / (0.04 * sr)).exp();

        for i in 0..left.len() {
            let raw_l = left[i] * in_g;
            let raw_r = right[i] * in_g;
            let peak = raw_l.abs().max(raw_r.abs());
            if peak > self.gate_env {
                self.gate_env = peak;
            } else {
                self.gate_env = self.gate_env * gate_rel + peak * (1.0 - gate_rel);
            }
            let gate_gain = if self.gate_env < gate_thresh {
                (self.gate_env / gate_thresh.max(1e-6)).clamp(0.0, 1.0)
            } else {
                1.0
            };

            // Pre high-pass
            let xl = raw_l * gate_gain;
            let xr = raw_r * gate_gain;
            self.hp_l = hp_alpha * (self.hp_l + xl - self.hp_prev_l);
            self.hp_r = hp_alpha * (self.hp_r + xr - self.hp_prev_r);
            self.hp_prev_l = xl;
            self.hp_prev_r = xr;

            // Soft-saturation drive normalized against threshold
            let dl = ((self.hp_l * drive) / thresh).tanh() * thresh;
            let dr = ((self.hp_r * drive) / thresh).tanh() * thresh;

            // Post low-pass cabinet/tone filter
            self.lp_l += lp_alpha * (dl - self.lp_l);
            self.lp_r += lp_alpha * (dr - self.lp_r);

            left[i] = self.lp_l * out_g;
            right[i] = self.lp_r * out_g;
        }
    }
}

pub(crate) struct ChannelExtraFx {
    pub(crate) distortion: StereoDistortion,
    pub(crate) compressor: StereoCompressor,
    pub(crate) chorus: StereoChorus,
    pub(crate) flanger: StereoFlanger,
    pub(crate) phaser: StereoPhaser,
    pub(crate) delay: StereoSimpleDelay,
    pub(crate) tap_delay: StereoFourTapDelay,
}

impl ChannelExtraFx {
    pub(crate) fn new(sample_rate: f32) -> Self {
        Self {
            distortion: StereoDistortion::new(sample_rate),
            compressor: StereoCompressor::new(sample_rate),
            chorus: StereoChorus::new(sample_rate),
            flanger: StereoFlanger::new(sample_rate),
            phaser: StereoPhaser::new(sample_rate),
            delay: StereoSimpleDelay::new(sample_rate),
            tap_delay: StereoFourTapDelay::new(sample_rate),
        }
    }

    pub(crate) fn clear_all(&mut self) {
        self.distortion.clear();
        self.compressor.clear();
        self.chorus.clear();
        self.flanger.clear();
        self.phaser.clear();
        self.delay.clear();
        self.tap_delay.clear();
    }
}

