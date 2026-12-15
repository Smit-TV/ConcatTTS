//! Objective comparison of synthesis with real recordings of the same voice.
//!
//! For each held-out utterance (left out of the voice by `build --holdout`),
//! its transcript is synthesized and compared with the recording after
//! dynamic time warping on MFCCs:
//! * spectral distance: mean Euclidean distance of MFCC 1–12 along the path,
//!   normalised by the recordings' own spread (lower is closer in timbre);
//! * pitch error: RMS difference in cents where both are voiced;
//! * duration ratio: synthesized length over recorded length, speech only.

use crate::dsp::{self, Analyzer, Frame, N_MFCC};
use crate::frontend::Frontend;
use crate::synth::{Synthesizer, Weights};
use crate::voice::{self, Voice};
use anyhow::{Result, bail};
use std::path::Path;

pub struct Report {
    pub sentences: usize,
    pub spectral: f32,
    /// Median absolute pitch difference, and the share within 100 cents.
    pub pitch_cents: f32,
    pub pitch_within_semitone: f32,
    pub duration_ratio: f32,
    pub join_pct: f32,
}

const HOP_S: f32 = 0.005;

/// Frames of the speech part (leading and trailing silence dropped).
fn frames(an: &Analyzer, x: &[f32], rate: u32) -> Vec<Frame> {
    let hop = (rate as f32 * HOP_S) as usize;
    let all: Vec<Frame> = (0..x.len() / hop).map(|t| an.frame(x, t * hop + hop / 2)).collect();
    let peak = all.iter().map(|f| f.energy).fold(f32::MIN, f32::max);
    let speech = |f: &Frame| f.energy > peak - 4.0; // within ~35 dB of the loudest frame
    let first = all.iter().position(speech).unwrap_or(0);
    let last = all.iter().rposition(speech).unwrap_or(all.len().saturating_sub(1));
    all[first..=last.max(first)].to_vec()
}

fn dist(a: &Frame, b: &Frame, scale: &[f32; N_MFCC]) -> f32 {
    let mut d = 0.0;
    for k in 1..N_MFCC {
        let x = (a.mfcc[k] - b.mfcc[k]) * scale[k];
        d += x * x;
    }
    (d / (N_MFCC - 1) as f32).sqrt()
}

/// DTW path cost average, and the matched frame pairs.
fn dtw(a: &[Frame], b: &[Frame], scale: &[f32; N_MFCC]) -> (f32, Vec<(usize, usize)>) {
    let (n, m) = (a.len(), b.len());
    let inf = f32::INFINITY;
    let mut d = vec![inf; (n + 1) * (m + 1)];
    let idx = |i: usize, j: usize| i * (m + 1) + j;
    d[0] = 0.0;
    for i in 1..=n {
        for j in 1..=m {
            let c = dist(&a[i - 1], &b[j - 1], scale);
            let best = d[idx(i - 1, j - 1)].min(d[idx(i - 1, j)]).min(d[idx(i, j - 1)]);
            d[idx(i, j)] = c + best;
        }
    }
    let mut path = Vec::new();
    let (mut i, mut j) = (n, m);
    while i > 0 && j > 0 {
        path.push((i - 1, j - 1));
        let diag = d[idx(i - 1, j - 1)];
        let up = d[idx(i - 1, j)];
        let left = d[idx(i, j - 1)];
        if diag <= up && diag <= left {
            i -= 1;
            j -= 1;
        } else if up <= left {
            i -= 1;
        } else {
            j -= 1;
        }
    }
    path.reverse();
    let total: f32 = path.iter().map(|&(i, j)| dist(&a[i], &b[j], scale)).sum();
    (total / path.len().max(1) as f32, path)
}

pub fn compare(
    v: &Voice,
    fe: &Frontend,
    weights: Weights,
    corpus: &Path,
    holdout: usize,
    wav_dir: Option<&Path>,
) -> Result<Report> {
    let prompts = voice::read_prompts_pub(&corpus.join("etc/txt.done.data"))?;
    let mut syn = Synthesizer::new(v, fe);
    syn.weights = weights;
    let an = Analyzer::new(v.sample_rate);
    if let Some(d) = wav_dir {
        std::fs::create_dir_all(d)?;
    }
    let (mut spec, mut dur, mut joins, mut halves, mut n) = (0.0, 0.0, 0, 0, 0);
    let mut cents: Vec<f32> = Vec::new();
    for (k, (id, text)) in prompts.iter().enumerate() {
        if !voice::is_held_out(k, Some(holdout)) {
            continue;
        }
        let wav = corpus.join("wav").join(format!("{id}.wav"));
        if !wav.exists() {
            continue;
        }
        let (rec, rate) = dsp::read_wav(&wav)?;
        let rec = dsp::resample(&rec, rate, v.sample_rate);
        let (out, stats) = syn.synthesize(text, 1.0);
        if let Some(d) = wav_dir {
            std::fs::write(d.join(format!("{id}.wav")), dsp::wav_bytes(&out, v.sample_rate)?)?;
        }
        let fr = frames(&an, &rec, v.sample_rate);
        let fs = frames(&an, &out, v.sample_rate);
        if fr.len() < 10 || fs.len() < 10 {
            continue;
        }
        let (c, path) = dtw(&fr, &fs, &v.mfcc_norm);
        spec += c;
        for &(i, j) in &path {
            if fr[i].lf0 > 0.0 && fs[j].lf0 > 0.0 {
                cents.push((1200.0 / std::f32::consts::LN_2 * (fr[i].lf0 - fs[j].lf0)).abs());
            }
        }
        dur += fs.len() as f32 / fr.len() as f32;
        joins += stats.joins;
        halves += stats.targets;
        n += 1;
    }
    if n == 0 {
        bail!("no held-out recordings found (was the voice built with --holdout {holdout}?)");
    }
    Ok(Report {
        sentences: n,
        spectral: spec / n as f32,
        pitch_cents: {
            cents.sort_by(f32::total_cmp);
            cents.get(cents.len() / 2).copied().unwrap_or(0.0)
        },
        pitch_within_semitone: 100.0 * cents.iter().filter(|c| **c <= 100.0).count() as f32 / cents.len().max(1) as f32,
        duration_ratio: dur / n as f32,
        join_pct: 100.0 * joins as f32 / halves.max(1) as f32,
    })
}
