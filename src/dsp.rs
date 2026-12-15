//! Signal processing: WAV I/O, the acoustic features used by the join cost
//! (MFCC, F0, energy), and WSOLA time-scale modification.

use anyhow::{Context, Result, bail};
use rustfft::{FftPlanner, num_complex::Complex};
use std::path::Path;
use std::sync::Arc;

pub const N_MFCC: usize = 13;

/// Read a mono WAV file as f32 samples in [-1, 1].
pub fn read_wav(path: &Path) -> Result<(Vec<f32>, u32)> {
    let mut r = hound::WavReader::open(path).with_context(|| format!("opening {}", path.display()))?;
    let spec = r.spec();
    let ch = spec.channels as usize;
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1i64 << (spec.bits_per_sample - 1)) as f32;
            r.samples::<i32>().map(|s| s.map(|v| v as f32 * scale)).collect::<Result<_, _>>()?
        }
        hound::SampleFormat::Float => r.samples::<f32>().collect::<Result<_, _>>()?,
    };
    if ch == 0 {
        bail!("{}: no channels", path.display());
    }
    // Downmix to mono.
    let mono = samples.chunks(ch).map(|c| c.iter().sum::<f32>() / ch as f32).collect();
    Ok((mono, spec.sample_rate))
}

pub fn wav_bytes(samples: &[f32], rate: u32) -> Result<Vec<u8>> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut cur = std::io::Cursor::new(Vec::new());
    {
        let mut w = hound::WavWriter::new(&mut cur, spec)?;
        for &s in samples {
            w.write_sample((s.clamp(-1.0, 1.0) * 32767.0).round() as i16)?;
        }
        w.finalize()?;
    }
    Ok(cur.into_inner())
}

/// Zero crossings of the resampling kernel on each side.
const RS_ZC: usize = 12;
/// Kernel table steps per zero crossing (linear interpolation between them).
const RS_RES: usize = 256;

/// Hann-windowed sinc, tabulated from 0 to RS_ZC.
fn rs_table() -> &'static [f32] {
    static T: std::sync::OnceLock<Vec<f32>> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        (0..=RS_ZC * RS_RES + 1)
            .map(|i| {
                let d = i as f64 / RS_RES as f64;
                if d >= RS_ZC as f64 {
                    return 0.0;
                }
                let sinc = if d == 0.0 { 1.0 } else { (std::f64::consts::PI * d).sin() / (std::f64::consts::PI * d) };
                (sinc * (0.5 + 0.5 * (std::f64::consts::PI * d / RS_ZC as f64).cos())) as f32
            })
            .collect()
    })
}

/// Band-limited resampler (table-driven Hann-windowed sinc). When
/// downsampling, the cutoff follows the lower rate, so nothing aliases.
pub fn resample(x: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || x.is_empty() {
        return x.to_vec();
    }
    let table = rs_table();
    let ratio = from as f64 / to as f64; // input samples per output sample
    let cutoff = (1.0 / ratio).min(1.0);
    let half = (RS_ZC as f64 / cutoff).ceil() as isize;
    let step = (cutoff * RS_RES as f64) as f32; // table steps per input sample
    let n = ((x.len() as f64) / ratio).floor() as usize;
    let len = x.len() as isize;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f64 * ratio;
        let c = t.floor() as isize;
        let frac = (t - c as f64) as f32;
        let (mut acc, mut wsum) = (0f32, 0f32);
        for k in (c - half + 1).max(0)..=(c + half).min(len - 1) {
            let pos = ((k - c) as f32 - frac).abs() * step;
            let j = pos as usize;
            if j + 1 >= table.len() {
                continue;
            }
            let f = pos - j as f32;
            let h = table[j] + (table[j + 1] - table[j]) * f;
            acc += x[k as usize] * h;
            wsum += h;
        }
        out.push(if wsum.abs() > 1e-6 { acc / wsum } else { 0.0 });
    }
    out
}

/// Acoustic description of a short window of speech.
#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
pub struct Frame {
    pub mfcc: [f32; N_MFCC],
    /// log F0 in Hz; 0 when unvoiced.
    pub lf0: f32,
    /// log RMS energy.
    pub energy: f32,
}

pub struct Analyzer {
    rate: u32,
    win: usize,
    nfft: usize,
    fft: Arc<dyn rustfft::Fft<f32>>,
    ac_fft: Arc<dyn rustfft::Fft<f32>>,
    ac_ifft: Arc<dyn rustfft::Fft<f32>>,
    ac_n: usize,
    ac_win: usize,
    hamming: Vec<f32>,
    mel: Vec<Vec<(usize, f32)>>,
    dct: Vec<Vec<f32>>,
}

fn hz_to_mel(f: f32) -> f32 {
    2595.0 * (1.0 + f / 700.0).log10()
}
fn mel_to_hz(m: f32) -> f32 {
    700.0 * (10f32.powf(m / 2595.0) - 1.0)
}

impl Analyzer {
    pub fn new(rate: u32) -> Analyzer {
        let win = (rate as f32 * 0.025) as usize;
        let nfft = win.next_power_of_two();
        let mut planner = FftPlanner::new();
        let fft = planner.plan_fft_forward(nfft);
        // F0 window: 40 ms, autocorrelation via zero-padded FFT.
        let ac_win = (rate as f32 * 0.040) as usize;
        let ac_n = (2 * ac_win).next_power_of_two();
        let ac_fft = planner.plan_fft_forward(ac_n);
        let ac_ifft = planner.plan_fft_inverse(ac_n);
        let hamming = (0..win)
            .map(|i| 0.54 - 0.46 * (2.0 * std::f32::consts::PI * i as f32 / (win - 1) as f32).cos())
            .collect();
        let n_mel = 26;
        let fmax = rate as f32 / 2.0;
        let mmax = hz_to_mel(fmax);
        let pts: Vec<f32> = (0..n_mel + 2).map(|i| mel_to_hz(mmax * i as f32 / (n_mel + 1) as f32)).collect();
        let bin = |f: f32| f * nfft as f32 / rate as f32;
        let mel = (0..n_mel)
            .map(|m| {
                let (l, c, r) = (bin(pts[m]), bin(pts[m + 1]), bin(pts[m + 2]));
                (0..=nfft / 2)
                    .filter_map(|k| {
                        let k_f = k as f32;
                        let w = if k_f > l && k_f <= c {
                            (k_f - l) / (c - l)
                        } else if k_f > c && k_f < r {
                            (r - k_f) / (r - c)
                        } else {
                            0.0
                        };
                        (w > 0.0).then_some((k, w))
                    })
                    .collect()
            })
            .collect();
        let dct = (0..N_MFCC)
            .map(|i| {
                (0..n_mel)
                    .map(|j| (std::f32::consts::PI * i as f32 * (j as f32 + 0.5) / n_mel as f32).cos())
                    .collect()
            })
            .collect();
        Analyzer { rate, win, nfft, fft, ac_fft, ac_ifft, ac_n, ac_win, hamming, mel, dct }
    }

    /// Analyse the window centred on sample `center`.
    pub fn frame(&self, x: &[f32], center: usize) -> Frame {
        let (mfcc, energy) = self.mfcc(x, center);
        Frame { mfcc, lf0: self.f0(x, center).map(|f| f.ln()).unwrap_or(0.0), energy }
    }

    /// MFCCs and log RMS energy of the window centred on sample `center`.
    pub fn mfcc(&self, x: &[f32], center: usize) -> ([f32; N_MFCC], f32) {
        let get = |i: isize| -> f32 { if i < 0 || i as usize >= x.len() { 0.0 } else { x[i as usize] } };
        // MFCC.
        let start = center as isize - (self.win / 2) as isize;
        let mut buf: Vec<Complex<f32>> = vec![Complex::new(0.0, 0.0); self.nfft];
        let mut prev = get(start - 1);
        let mut energy = 0.0f32;
        for i in 0..self.win {
            let s = get(start + i as isize);
            energy += s * s;
            buf[i] = Complex::new((s - 0.97 * prev) * self.hamming[i], 0.0);
            prev = s;
        }
        self.fft.process(&mut buf);
        let power: Vec<f32> = buf[..=self.nfft / 2].iter().map(|c| c.norm_sqr()).collect();
        let logmel: Vec<f32> = self
            .mel
            .iter()
            .map(|f| (f.iter().map(|&(k, w)| power[k] * w).sum::<f32>() + 1e-10).ln())
            .collect();
        let mut mfcc = [0f32; N_MFCC];
        for (i, row) in self.dct.iter().enumerate() {
            mfcc[i] = row.iter().zip(&logmel).map(|(a, b)| a * b).sum();
        }
        let energy = (energy / self.win as f32 + 1e-10).ln() * 0.5;
        (mfcc, energy)
    }

    /// Normalised-autocorrelation pitch estimate, 60–400 Hz.
    fn f0(&self, x: &[f32], center: usize) -> Option<f32> {
        let n = self.ac_win;
        let start = center as isize - (n / 2) as isize;
        let mut buf = vec![Complex::new(0.0f32, 0.0); self.ac_n];
        let mut mean = 0.0;
        for i in 0..n {
            let j = start + i as isize;
            let s = if j < 0 || j as usize >= x.len() { 0.0 } else { x[j as usize] };
            buf[i].re = s;
            mean += s;
        }
        mean /= n as f32;
        for b in buf.iter_mut().take(n) {
            b.re -= mean;
        }
        let rms = (buf[..n].iter().map(|c| c.re * c.re).sum::<f32>() / n as f32).sqrt();
        if rms < 1e-3 {
            return None;
        }
        self.ac_fft.process(&mut buf);
        for b in buf.iter_mut() {
            *b = Complex::new(b.norm_sqr(), 0.0);
        }
        self.ac_ifft.process(&mut buf);
        let r0 = buf[0].re;
        if r0 <= 0.0 {
            return None;
        }
        let lo = (self.rate as f32 / 400.0) as usize;
        let hi = ((self.rate as f32 / 60.0) as usize).min(n - 1);
        let mut best = (0usize, 0f32);
        for k in lo..=hi {
            // Unbias for the shrinking overlap.
            let v = buf[k].re / r0 * n as f32 / (n - k) as f32;
            if v > best.1 {
                best = (k, v);
            }
        }
        // Prefer the shortest lag that is nearly as good (avoid octave errors).
        let thresh = best.1 * 0.85;
        for k in lo..best.0 {
            let v = buf[k].re / r0 * n as f32 / (n - k) as f32;
            let prev = buf[k - 1].re;
            let next = buf[k + 1].re;
            if v >= thresh && buf[k].re >= prev && buf[k].re >= next {
                best = (k, v);
                break;
            }
        }
        (best.1 > 0.5).then(|| self.rate as f32 / best.0 as f32)
    }
}

/// Time-scale modification by WSOLA, with a rate that may vary along the
/// input: `rate_at(i)` (> 1 speeds up) is the tempo
/// wanted around input sample `i`.
pub fn wsola_varying(x: &[f32], rate_at: &dyn Fn(usize) -> f32, sample_rate: u32) -> Vec<f32> {
    if x.len() < 2048 {
        return x.to_vec();
    }
    let n = (sample_rate as f32 * 0.030) as usize; // frame
    let hs = n / 2; // synthesis hop
    let tol = (sample_rate as f32 * 0.008) as isize;
    let win: Vec<f32> = (0..n).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / n as f32).cos()).collect();
    // Output length: the input's duration at the local rates.
    let expected: f64 = (0..x.len()).map(|i| 1.0 / rate_at(i) as f64).sum();
    let out_len = expected as usize + n;
    let mut y = vec![0f32; out_len + n];
    let mut wsum = vec![0f32; out_len + n];
    let get = |i: isize| -> f32 { if i < 0 || i as usize >= x.len() { 0.0 } else { x[i as usize] } };
    let mut prev_pos: isize = 0;
    let mut k = 0usize;
    let mut read = 0f32; // nominal input position of frame k
    loop {
        let out_pos = k * hs;
        if out_pos + n > out_len {
            break;
        }
        let nominal = read as isize;
        if nominal as usize >= x.len() {
            break;
        }
        let pos = if k == 0 {
            0
        } else {
            // The natural continuation of the previous frame.
            let target = prev_pos + hs as isize;
            let mut best = (nominal, f32::MIN);
            for d in -tol..=tol {
                let cand = nominal + d;
                let mut c = 0.0;
                for i in (0..n).step_by(2) {
                    c += get(target + i as isize) * get(cand + i as isize);
                }
                if c > best.1 {
                    best = (cand, c);
                }
            }
            best.0
        };
        for i in 0..n {
            y[out_pos + i] += get(pos + i as isize) * win[i];
            wsum[out_pos + i] += win[i];
        }
        prev_pos = pos;
        k += 1;
        read += hs as f32 * rate_at((nominal.max(0) as usize).min(x.len() - 1));
    }
    for (v, w) in y.iter_mut().zip(&wsum) {
        if *w > 1e-3 {
            *v /= w;
        }
    }
    y.truncate(expected as usize);
    y
}

/// What a stretch of synthesized audio is, for speeding it up.
pub const PAUSE: u8 = 0;
pub const VOWEL: u8 = 1;
pub const CONSONANT: u8 = 2;
/// Set on the first sample of each sound (phone), together with its kind.
pub const SOUND_START: u8 = 0x80;
/// Shortest a sound is made by speeding up, unless it was shorter (s): a
/// squeezed "h" turns into a "k"-like burst.
const MIN_CONSONANT_S: f32 = 0.045;
const MIN_VOWEL_S: f32 = 0.040;

/// Tempo for each kind of sound when speech as a whole is to go `rate`
/// times faster. As in MACH1 (Covell et al. 1998), the time comes mostly
/// from pauses and least from vowels: each kind goes rate^exponent times as
/// fast, scaled together so the whole is `rate` times shorter. On 60
/// everyday sentences at 2.5x this halved Whisper's word errors (8.5% →
/// 4.6%); sparing consonants instead made them much worse. Slowing down is
/// even.
/// `counts` are the samples of each kind.
pub fn tempo_by_kind(rate: f32, counts: [usize; 3]) -> [f32; 3] {
    const EXPONENT: [f32; 3] = [2.0, 0.85, 1.1]; // pause, vowel, consonant
    if rate <= 1.0 {
        return [rate; 3];
    }
    let n: f32 = counts.iter().sum::<usize>() as f32;
    if n == 0.0 {
        return [rate; 3];
    }
    let slow: f32 = (0..3).map(|k| counts[k] as f32 / rate.powf(EXPONENT[k])).sum();
    let s = rate * slow / n;
    EXPONENT.map(|e| s * rate.powf(e))
}

/// Speed audio up (or slow it down) by `rate`, unevenly by kind of sound:
/// see [`tempo_by_kind`]. `kinds` gives the kind of each sample of `x`.
pub fn speed_by_kind(x: &[f32], kinds: &[u8], rate: f32, sample_rate: u32) -> Vec<f32> {
    if (rate - 1.0).abs() < 1e-3 {
        return x.to_vec();
    }
    let kind = |k: u8| ((k & !SOUND_START) as usize).min(2);
    let mut counts = [0usize; 3];
    for &k in kinds {
        counts[kind(k)] += 1;
    }
    let t = tempo_by_kind(rate, counts);
    // Per sound: its kind's tempo, but no faster than keeps it at its minimum.
    let sr = sample_rate as f32;
    let mut tempo = vec![rate; x.len()];
    let mut start = 0;
    while start < kinds.len().min(x.len()) {
        let mut end = start + 1;
        while end < kinds.len().min(x.len()) && kinds[end] & SOUND_START == 0 {
            end += 1;
        }
        let k = kind(kinds[start]);
        let mut r = t[k];
        let min = match k as u8 {
            CONSONANT => MIN_CONSONANT_S,
            VOWEL => MIN_VOWEL_S,
            _ => 0.0,
        } * sr;
        let len = (end - start) as f32;
        if r > 1.0 && min > 0.0 && len / r < min {
            r = (len / min).max(1.0);
        }
        tempo[start..end].fill(r);
        start = end;
    }
    if x.len() < 2048 {
        return x.to_vec();
    }
    let at = |i: usize| tempo[i.min(tempo.len() - 1)];
    wsola_varying(x, &at, sample_rate)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pitch_of_sine() {
        let rate = 16000;
        let x: Vec<f32> = (0..8000)
            .map(|i| {
                let t = i as f32 / rate as f32;
                0.5 * (2.0 * std::f32::consts::PI * 150.0 * t).sin()
                    + 0.2 * (2.0 * std::f32::consts::PI * 300.0 * t).sin()
            })
            .collect();
        let a = Analyzer::new(rate);
        let f = a.frame(&x, 4000);
        let hz = f.lf0.exp();
        assert!((hz - 150.0).abs() < 5.0, "got {hz}");
        let silent = vec![0f32; 8000];
        assert_eq!(a.frame(&silent, 4000).lf0, 0.0);
    }

    #[test]
    fn resample_keeps_tone_and_removes_alias() {
        let tone = |f: f32, rate: u32, n: usize| -> Vec<f32> {
            (0..n).map(|i| (2.0 * std::f32::consts::PI * f * i as f32 / rate as f32).sin()).collect()
        };
        let rms = |v: &[f32]| (v[200..v.len() - 200].iter().map(|x| x * x).sum::<f32>() / (v.len() - 400) as f32).sqrt();
        // 1 kHz survives 16 kHz -> 24 kHz -> 16 kHz.
        let up = resample(&tone(1000.0, 16000, 8000), 16000, 24000);
        assert_eq!(up.len(), 12000);
        assert!((rms(&up) - 0.7071).abs() < 0.01, "{}", rms(&up));
        // 10 kHz cannot exist at 16 kHz: it must be filtered out, not folded to 6 kHz.
        let down = resample(&tone(10000.0, 24000, 12000), 24000, 16000);
        assert!(rms(&down) < 0.02, "{}", rms(&down));
    }

    #[test]
    fn tempo_split_keeps_total_duration() {
        let counts = [1000, 4000, 5000];
        let t = tempo_by_kind(2.5, counts);
        let out: f32 = (0..3).map(|k| counts[k] as f32 / t[k]).sum();
        assert!((out - 10000.0 / 2.5).abs() < 1.0, "{out}");
        assert!(t[0] > t[2] && t[2] > t[1], "pauses fastest, vowels slowest: {t:?}");
        assert_eq!(tempo_by_kind(0.8, counts), [0.8; 3]);
    }

    #[test]
    fn sounds_keep_a_minimum_length() {
        // 200 ms pause, 88 ms "h", 300 ms vowel, at 24 kHz; sped up 3.5 times.
        let sr = 24000usize;
        let (p, c, v) = (sr / 5, sr * 88 / 1000, sr * 3 / 10);
        let mut kinds = vec![PAUSE; p];
        kinds.extend(vec![CONSONANT; c]);
        kinds.extend(vec![VOWEL; v]);
        kinds[0] |= SOUND_START;
        kinds[p] |= SOUND_START;
        kinds[p + c] |= SOUND_START;
        let x: Vec<f32> = (0..kinds.len()).map(|i| (i as f32 * 0.07).sin()).collect();
        let y = speed_by_kind(&x, &kinds, 3.5, sr as u32);
        // Without the minimum the consonant would get ~30 ms; with it, 45 ms.
        let pause_out = p as f32 / tempo_by_kind(3.5, [p, v, c])[0];
        let consonant_out = y.len() as f32 - pause_out - v as f32 / tempo_by_kind(3.5, [p, v, c])[1];
        assert!(consonant_out >= 0.044 * sr as f32, "consonant kept {:.1} ms", consonant_out / sr as f32 * 1000.0);
    }

    #[test]
    fn wsola_length() {
        let x: Vec<f32> = (0..16000).map(|i| (i as f32 * 0.05).sin()).collect();
        let y = wsola_varying(&x, &|_| 1.25, 16000);
        assert!((y.len() as i64 - 12800).abs() < 10);
    }
}
