//! Forced alignment: phone labels for a corpus that has only audio,
//! transcripts and word timings (`words/<id>.txt`: "start end word" lines,
//! such as a TTS service reports).
//!
//! Each phone is a 3-state left-to-right HMM with one diagonal Gaussian per
//! state, over MFCCs with deltas (5 ms frames, per-utterance mean and
//! variance normalisation). The models start from an even split of each
//! word's span among its phones. Each iteration then re-estimates them from a
//! Viterbi alignment of every utterance. An utterance is a chain of phone
//! models, with an optional pause before, between and after its words. A
//! word's phones may only fall within its reported span, give or take
//! `TOLERANCE`, which keeps the alignment from drifting.

use crate::dsp::{self, Analyzer, N_MFCC};
use crate::frontend::Frontend;
use anyhow::{Context, Result, bail};
use std::collections::HashMap;
use std::path::Path;

const HOP_S: f32 = 0.005;
const DIM: usize = N_MFCC * 3;
const STATES: usize = 3;
const TOLERANCE_S: f32 = 0.08;
/// Log-likelihood cost of inserting an optional pause between words.
const PAUSE_PENALTY: f32 = 15.0;

struct Utt {
    id: String,
    feats: Vec<[f32; DIM]>,
    /// Slots in order: (phone id, optional pause?, first allowed frame, last allowed frame).
    slots: Vec<Slot>,
    /// Words with alternative pronunciations of the same length.
    variants: Vec<WordVariants>,
}

/// A word occupying slots `first..first + n`, and the phone ids of each of
/// its pronunciations (the dictionary's first one at index 0).
struct WordVariants {
    first: usize,
    options: Vec<Vec<usize>>,
}

#[derive(Clone)]
struct Slot {
    phone: usize,
    optional: bool,
    lo: usize,
    hi: usize,
}

#[derive(Clone)]
struct Gauss {
    mean: [f32; DIM],
    ivar: [f32; DIM],
    /// -0.5 * (DIM ln 2π + Σ ln var)
    norm: f32,
}

impl Gauss {
    fn loglik(&self, x: &[f32; DIM]) -> f32 {
        let mut s = 0.0;
        for d in 0..DIM {
            let z = x[d] - self.mean[d];
            s += z * z * self.ivar[d];
        }
        self.norm - 0.5 * s
    }
}

#[derive(Clone)]
struct Acc {
    n: f64,
    sum: [f64; DIM],
    sq: [f64; DIM],
}

impl Default for Acc {
    fn default() -> Self {
        Acc { n: 0.0, sum: [0.0; DIM], sq: [0.0; DIM] }
    }
}

impl Acc {
    fn add(&mut self, x: &[f32; DIM]) {
        self.n += 1.0;
        for d in 0..DIM {
            self.sum[d] += x[d] as f64;
            self.sq[d] += (x[d] as f64).powi(2);
        }
    }
    fn gauss(&self, floor: &[f32; DIM]) -> Option<Gauss> {
        if self.n < 3.0 {
            return None;
        }
        let mut g = Gauss { mean: [0.0; DIM], ivar: [0.0; DIM], norm: 0.0 };
        let mut lv = 0.0;
        for d in 0..DIM {
            let m = self.sum[d] / self.n;
            let v = ((self.sq[d] / self.n - m * m) as f32).max(floor[d]);
            g.mean[d] = m as f32;
            g.ivar[d] = 1.0 / v;
            lv += v.ln();
        }
        g.norm = -0.5 * (DIM as f32 * (2.0 * std::f32::consts::PI).ln() + lv);
        Some(g)
    }
}

fn features(an: &Analyzer, x: &[f32], rate: u32) -> Vec<[f32; DIM]> {
    let hop = (rate as f32 * HOP_S) as usize;
    let n = x.len() / hop;
    let base: Vec<[f32; N_MFCC]> = (0..n).map(|t| an.mfcc(x, t * hop + hop / 2).0).collect();
    let get = |t: isize| base[t.clamp(0, n as isize - 1) as usize];
    let delta = |f: &dyn Fn(isize) -> [f32; N_MFCC], t: isize| {
        let mut d = [0f32; N_MFCC];
        for k in 1..=2isize {
            let (a, b) = (f(t + k), f(t - k));
            for i in 0..N_MFCC {
                d[i] += k as f32 * (a[i] - b[i]) / 10.0;
            }
        }
        d
    };
    let d1: Vec<[f32; N_MFCC]> = (0..n as isize).map(|t| delta(&get, t)).collect();
    let get1 = |t: isize| d1[t.clamp(0, n as isize - 1) as usize];
    let mut out: Vec<[f32; DIM]> = (0..n as isize)
        .map(|t| {
            let mut v = [0f32; DIM];
            v[..N_MFCC].copy_from_slice(&base[t as usize]);
            v[N_MFCC..2 * N_MFCC].copy_from_slice(&d1[t as usize]);
            v[2 * N_MFCC..].copy_from_slice(&delta(&get1, t));
            v
        })
        .collect();
    // Per-utterance mean and variance normalisation.
    if n > 1 {
        for d in 0..DIM {
            let m = out.iter().map(|v| v[d]).sum::<f32>() / n as f32;
            let sd = (out.iter().map(|v| (v[d] - m).powi(2)).sum::<f32>() / n as f32).sqrt().max(1e-4);
            for v in out.iter_mut() {
                v[d] = (v[d] - m) / sd;
            }
        }
    }
    out
}

fn read_words(path: &Path) -> Result<Vec<(f32, f32, String)>> {
    let src = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    Ok(src
        .lines()
        .filter_map(|l| {
            let mut it = l.splitn(3, ' ');
            Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?, it.next()?.trim().to_string()))
        })
        .collect())
}

/// Phones per reported word: the phones of the whole sentence (in context),
/// cut into words by the counts each word has on its own.
fn word_phones(fe: &Frontend, text: &str, words: &[(f32, f32, String)]) -> Vec<Vec<String>> {
    let iso: Vec<Vec<String>> = words
        .iter()
        .map(|(_, _, w)| fe.analyze_words(w).into_iter().filter(|s| !s.is_pau()).map(|s| s.phone).collect())
        .collect();
    let ctx: Vec<String> = fe.analyze(text).into_iter().filter(|s| !s.is_pau()).map(|s| s.phone).collect();
    if iso.iter().map(|w| w.len()).sum::<usize>() != ctx.len() {
        return iso;
    }
    let mut out = Vec::new();
    let mut i = 0;
    for w in &iso {
        out.push(ctx[i..i + w.len()].to_vec());
        i += w.len();
    }
    out
}

pub struct AlignReport {
    pub utterances: usize,
    pub skipped: usize,
    pub phones: usize,
    pub pauses: usize,
    pub loglik_per_frame: f32,
}

struct Models {
    ids: HashMap<String, usize>,
    names: Vec<String>,
    states: Vec<Gauss>,
}

impl Models {
    fn id(&mut self, p: &str) -> usize {
        let next = self.names.len();
        let id = *self.ids.entry(p.to_string()).or_insert(next);
        if id == next {
            self.names.push(p.to_string());
        }
        id
    }

    /// Best log-likelihood of `frames` under one phone's left-to-right states.
    fn segment_score(&self, phone: usize, frames: &[[f32; DIM]]) -> f32 {
        let neg = f32::NEG_INFINITY;
        let mut d = [neg; STATES];
        for (t, x) in frames.iter().enumerate() {
            let mut n = [neg; STATES];
            for s in 0..STATES {
                let from = if t == 0 { if s == 0 { 0.0 } else { neg } } else if s == 0 { d[0] } else { d[s].max(d[s - 1]) };
                if from > neg {
                    n[s] = from + self.states[phone * STATES + s].loglik(x);
                }
            }
            d = n;
        }
        d.iter().copied().fold(neg, f32::max)
    }
}

/// For each word with alternative pronunciations, keep the one that best fits
/// the frames the current alignment gives its phones. Returns how many words
/// use a non-first pronunciation.
fn choose_variants(u: &mut Utt, path: &[usize], m: &Models) -> usize {
    let mut spans = vec![(usize::MAX, 0usize); u.slots.len()];
    for (t, &s) in path.iter().enumerate() {
        let sl = s / STATES;
        spans[sl].0 = spans[sl].0.min(t);
        spans[sl].1 = t + 1;
    }
    let mut alt = 0;
    for w in &u.variants {
        let n = w.options[0].len();
        if (w.first..w.first + n).any(|k| spans[k].0 == usize::MAX) {
            continue;
        }
        let score = |o: &Vec<usize>| -> f32 {
            (0..n).map(|k| m.segment_score(o[k], &u.feats[spans[w.first + k].0..spans[w.first + k].1])).sum()
        };
        let best = (0..w.options.len()).max_by(|&a, &b| score(&w.options[a]).total_cmp(&score(&w.options[b]))).unwrap();
        for k in 0..n {
            u.slots[w.first + k].phone = w.options[best][k];
        }
        if best != 0 {
            alt += 1;
        }
    }
    alt
}

/// Viterbi over the slot chain; returns, per frame, the (slot, state) index.
fn viterbi(u: &Utt, m: &Models) -> Option<(Vec<usize>, f32)> {
    let t_n = u.feats.len();
    let s_n = u.slots.len() * STATES;
    if t_n < u.slots.iter().filter(|s| !s.optional).count() * STATES {
        return None;
    }
    let neg = f32::NEG_INFINITY;
    let allowed = |s: usize, t: usize| {
        let sl = &u.slots[s / STATES];
        t >= sl.lo && t <= sl.hi
    };
    let emit = |s: usize, t: usize| m.states[u.slots[s / STATES].phone * STATES + s % STATES].loglik(&u.feats[t]);
    let entry_cost = |slot: usize| if u.slots[slot].optional && slot > 0 && slot + 1 < u.slots.len() { -PAUSE_PENALTY } else { 0.0 };
    let mut prev = vec![neg; s_n];
    let mut back = vec![u32::MAX; t_n * s_n];
    // Start: first slot, or the second if the first is optional.
    for slot in 0..u.slots.len() {
        let s = slot * STATES;
        if allowed(s, 0) {
            prev[s] = emit(s, 0) + entry_cost(slot);
        }
        if !u.slots[slot].optional {
            break;
        }
    }
    let mut cur = vec![neg; s_n];
    for t in 1..t_n {
        for s in 0..s_n {
            cur[s] = neg;
            if !allowed(s, t) {
                continue;
            }
            let mut best = (neg, u32::MAX);
            // Stay.
            if prev[s] > best.0 {
                best = (prev[s], s as u32);
            }
            if s % STATES != 0 {
                if prev[s - 1] > best.0 {
                    best = (prev[s - 1], (s - 1) as u32);
                }
            } else {
                // Enter this slot from the end of an earlier one, skipping
                // optional slots in between.
                let slot = s / STATES;
                let mut k = slot;
                while k > 0 {
                    let p = k * STATES - 1;
                    let v = prev[p] + entry_cost(slot);
                    if v > best.0 {
                        best = (v, p as u32);
                    }
                    if !u.slots[k - 1].optional {
                        break;
                    }
                    k -= 1;
                }
            }
            if best.0 > neg {
                cur[s] = best.0 + emit(s, t);
                back[t * s_n + s] = best.1;
            }
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    // End: last slot, or an earlier one if all after it are optional.
    let mut end = (neg, 0usize);
    for slot in (0..u.slots.len()).rev() {
        let s = slot * STATES + STATES - 1;
        if prev[s] > end.0 {
            end = (prev[s], s);
        }
        if !u.slots[slot].optional {
            break;
        }
    }
    if end.0 == neg {
        return None;
    }
    let mut path = vec![0usize; t_n];
    let mut s = end.1;
    for t in (0..t_n).rev() {
        path[t] = s;
        if t > 0 {
            s = back[t * s_n + s] as usize;
        }
    }
    Some((path, end.0 / t_n as f32))
}

/// Align every utterance of `corpus` that has `words/<id>.txt` and write
/// `lab/<id>.lab`.
pub fn align_corpus(corpus: &Path, fe: &Frontend, iterations: usize, variants: bool) -> Result<AlignReport> {
    let prompts = std::fs::read_to_string(corpus.join("etc/txt.done.data"))?;
    let mut utts: Vec<Utt> = Vec::new();
    let mut models = Models { ids: HashMap::from([("pau".to_string(), 0)]), names: vec!["pau".into()], states: vec![] };
    let mut skipped = 0;
    let mut analyzer: Option<(Analyzer, u32)> = None;
    for line in prompts.lines() {
        let l = line.trim().trim_start_matches('(').trim_end_matches(')').trim();
        let Some((id, rest)) = l.split_once(char::is_whitespace) else { continue };
        let text = rest.trim().trim_matches('"');
        let wpath = corpus.join("words").join(format!("{id}.txt"));
        let wav = corpus.join("wav").join(format!("{id}.wav"));
        if !wpath.exists() || !wav.exists() {
            continue;
        }
        let words = read_words(&wpath)?;
        let (x, rate) = dsp::read_wav(&wav)?;
        if analyzer.as_ref().is_none_or(|a| a.1 != rate) {
            analyzer = Some((Analyzer::new(rate), rate));
        }
        let feats = features(&analyzer.as_ref().unwrap().0, &x, rate);
        let t_n = feats.len();
        let fr = |s: f32| ((s / HOP_S).round().max(0.0) as usize).min(t_n.saturating_sub(1));
        let tol = (TOLERANCE_S / HOP_S) as usize;
        let phones = word_phones(fe, text, &words);
        let spans: Vec<(usize, usize, &Vec<String>, &str)> = words
            .iter()
            .zip(&phones)
            .filter(|(_, p)| !p.is_empty())
            .map(|((s, e, w), p)| (fr(*s), fr(*e), p, w.as_str()))
            .collect();
        if spans.is_empty() {
            skipped += 1;
            continue;
        }
        let mut slots = Vec::new();
        let mut variants = Vec::new();
        slots.push(Slot { phone: 0, optional: true, lo: 0, hi: spans[0].0 + tol });
        for (i, (s, e, ps, word)) in spans.iter().enumerate() {
            let iso: Vec<String> = fe.analyze_words(word).into_iter().filter(|s| !s.is_pau()).map(|s| s.phone).collect();
            let alts: Vec<Vec<String>> = if iso == **ps {
                fe.alternates(word.trim_matches(|c: char| !c.is_alphanumeric() && c != '\''))
                    .into_iter()
                    .filter(|a| a.len() == ps.len() && a != *ps)
                    .collect()
            } else {
                Vec::new()
            };
            if !alts.is_empty() {
                let options = std::iter::once((*ps).clone())
                    .chain(alts)
                    .map(|o| o.iter().map(|p| models.id(p)).collect())
                    .collect();
                variants.push(WordVariants { first: slots.len(), options });
            }
            for p in ps.iter() {
                let id = models.id(p);
                slots.push(Slot { phone: id, optional: false, lo: s.saturating_sub(tol), hi: (e + tol).min(t_n - 1) });
            }
            let next_start = spans.get(i + 1).map(|n| n.0 + tol).unwrap_or(t_n - 1);
            slots.push(Slot { phone: 0, optional: true, lo: e.saturating_sub(tol), hi: next_start.min(t_n - 1) });
        }
        utts.push(Utt { id: id.to_string(), feats, slots, variants });
    }
    if utts.is_empty() {
        bail!("nothing to align in {} (need wav/ and words/)", corpus.display());
    }

    // Variance floor: a fraction of the global variance (≈1 after CMVN).
    let floor = [0.02f32; DIM];
    let nstates = models.names.len() * STATES;

    // Initial models: even split of each word's span; gaps are pauses.
    let mut accs = vec![Acc::default(); nstates];
    for u in &utts {
        let t_n = u.feats.len();
        let mut t = 0usize;
        let mut k = 0;
        while k < u.slots.len() {
            if u.slots[k].optional {
                // Frames up to the next word's start are pause.
                let next_word_start = u.slots[k + 1..].iter().find(|s| !s.optional).map(|s| s.lo + (TOLERANCE_S / HOP_S) as usize);
                let end = next_word_start.unwrap_or(t_n).min(t_n).max(t);
                for f in t..end {
                    accs[(f - t) * STATES / (end - t).max(1)].add(&u.feats[f]);
                }
                t = end;
                k += 1;
                continue;
            }
            // A word: consecutive non-optional slots.
            let first = k;
            while k < u.slots.len() && !u.slots[k].optional {
                k += 1;
            }
            let n = k - first;
            let tol = (TOLERANCE_S / HOP_S) as usize;
            let end = (u.slots[first].hi.saturating_sub(tol)).clamp(t, t_n);
            let len = (end - t).max(1);
            for f in t..end {
                let pos = (f - t) * n * STATES / len;
                let slot = first + pos / STATES;
                accs[u.slots[slot].phone * STATES + pos % STATES].add(&u.feats[f]);
            }
            t = end;
        }
    }
    let fallback = Acc { n: 3.0, ..Acc::default() };
    let make = |accs: &Vec<Acc>| -> Vec<Gauss> {
        accs.iter().map(|a| a.gauss(&floor).unwrap_or_else(|| fallback.gauss(&[1.0; DIM]).unwrap())).collect()
    };
    models.states = make(&accs);

    let mut paths: Vec<Option<Vec<usize>>> = vec![None; utts.len()];
    let mut ll = 0.0;
    let with_variants: usize = utts.iter().map(|u| u.variants.len()).sum();
    for it in 0..iterations {
        let mut accs = vec![Acc::default(); nstates];
        let mut total = 0.0;
        let mut ok = 0;
        let mut alt = 0;
        for (ui, u) in utts.iter_mut().enumerate() {
            paths[ui] = viterbi(u, &models).map(|(p, l)| {
                total += l;
                ok += 1;
                p
            });
            if let Some(p) = &paths[ui] {
                for (t, &s) in p.iter().enumerate() {
                    accs[u.slots[s / STATES].phone * STATES + s % STATES].add(&u.feats[t]);
                }
                // From the second pass on, the models are good enough to
                // tell pronunciations apart.
                if variants && it > 0 {
                    alt += choose_variants(u, p, &models);
                }
            }
        }
        ll = total / ok.max(1) as f32;
        eprintln!(
            "  iteration {}: {} of {} utterances aligned, log-likelihood/frame {:.2}; {} of {} words use another pronunciation",
            it + 1,
            ok,
            utts.len(),
            ll,
            alt,
            with_variants
        );
        models.states = make(&accs);
    }

    // Final alignment and labels.
    std::fs::create_dir_all(corpus.join("lab"))?;
    let mut rep = AlignReport { utterances: 0, skipped, phones: 0, pauses: 0, loglik_per_frame: ll };
    for u in &utts {
        let Some((path, _)) = viterbi(u, &models) else {
            rep.skipped += 1;
            continue;
        };
        let mut lab = String::from("separator ;\nnfields 1\n#\n");
        let t_n = path.len();
        let mut t = 0;
        while t < t_n {
            let slot = path[t] / STATES;
            let mut e = t;
            while e < t_n && path[e] / STATES == slot {
                e += 1;
            }
            let name = &models.names[u.slots[slot].phone];
            lab.push_str(&format!("{:.5} 125 {}\n", e as f32 * HOP_S, name));
            if u.slots[slot].optional {
                rep.pauses += 1;
            } else {
                rep.phones += 1;
            }
            t = e;
        }
        std::fs::write(corpus.join("lab").join(format!("{}.lab", u.id)), lab)?;
        rep.utterances += 1;
    }
    Ok(rep)
}
