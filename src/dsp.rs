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
