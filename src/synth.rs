//! Unit selection and waveform concatenation.
//!
//! Every target phone is split into two half-phone targets. For each target
//! we pre-select the candidates with the lowest target cost (plus the natural
//! successors of the previous target's candidates, so that runs of
//! consecutive corpus audio stay available), then a Viterbi search minimises
//! the sum of target and join costs. Units that were adjacent in the corpus
//! join at zero cost, so the search prefers long contiguous stretches.

use crate::dsp::{self, N_MFCC};
use crate::frontend::Frontend;
use crate::text::Seg;
use crate::voice::{LEFT, RIGHT, Unit, Voice};
use std::collections::HashSet;

#[derive(Debug, Clone)]
pub struct Weights {
    pub ctx: f32,
    pub ctx_far: f32,
    pub stress: f32,
    pub word_pos: f32,
    pub phrase_final: f32,
    pub duration: f32,
    pub substitute: f32,
    /// Cost per unit of log F0 between a unit and the predicted pitch.
    pub f0_target: f32,
    /// Units shorter than this fraction of the mean duration (for the
    /// phone at the target's stress) cost `duration_short` per log ratio.
    pub dur_short: f32,
    pub duration_short: f32,
    pub join_base: f32,
    pub join_phone_boundary: f32,
    pub join_mfcc: f32,
    pub join_f0: f32,
    pub join_voicing: f32,
    pub join_energy: f32,
    /// English p, t, k: their release half from after "s" (unaspirated,
    /// "stop") used where no "s" precedes ("top"), or the other way round:
    /// a "t" from "Estella" makes "Telegram" sound like "Delegram". Also a
    /// word-initial one taken from inside a word, where it may be a flap.
    pub aspiration: f32,
    /// A single letter spoken: cost of a piece that is not from a letter
    /// recording, where the speaker says the name as a name.
    pub letter_name: f32,
    /// Candidates kept per target after pre-selection.
    pub beam: usize,
}

impl Weights {
    /// Set a weight by name, as `name=value` on the command line.
    pub fn set(&mut self, assignment: &str) -> anyhow::Result<()> {
        let (k, v) = assignment.split_once('=').ok_or_else(|| anyhow::anyhow!("expected name=value: {assignment}"))?;
        let v: f32 = v.trim().parse()?;
        match k.trim() {
            "ctx" => self.ctx = v,
            "ctx_far" => self.ctx_far = v,
            "stress" => self.stress = v,
            "word_pos" => self.word_pos = v,
            "phrase_final" => self.phrase_final = v,
            "duration" => self.duration = v,
            "substitute" => self.substitute = v,
            "f0_target" => self.f0_target = v,
            "dur_short" => self.dur_short = v,
            "duration_short" => self.duration_short = v,
            "join_base" => self.join_base = v,
            "join_phone_boundary" => self.join_phone_boundary = v,
            "join_mfcc" => self.join_mfcc = v,
            "join_f0" => self.join_f0 = v,
            "join_voicing" => self.join_voicing = v,
            "join_energy" => self.join_energy = v,
            "beam" => self.beam = v as usize,
            "letter_name" => self.letter_name = v,
            "aspiration" => self.aspiration = v,
            other => anyhow::bail!("unknown weight {other}"),
        }
        Ok(())
    }
}

impl Default for Weights {
    fn default() -> Self {
        Weights {
            ctx: 6.0,
            ctx_far: 0.8,
            stress: 2.0,
            word_pos: 0.5,
            phrase_final: 1.5,
            duration: 1.0,
            substitute: 6.0,
            f0_target: 0.0,
            dur_short: 0.7,
            duration_short: 4.0,
            join_base: 3.0,
            join_phone_boundary: 4.0,
            join_mfcc: 2.0,
            join_f0: 8.0,
            join_voicing: 1.0,
            join_energy: 0.6,
            beam: 50,
            letter_name: 15.0,
            aspiration: 4.0,
        }
    }
}

#[derive(Debug, Clone)]
struct Target {
    phone: u16,
    /// Extra cost when `phone` is a stand-in for a phone the voice lacks.
    sub_cost: f32,
    half: u8,
    prev: u16,
    next: u16,
    prev_vowel: bool,
    next_vowel: bool,
    stressed: bool,
    word_initial: bool,
    word_final: bool,
    phrase_final: bool,
    pause_ms: u32,
    /// Predicted log F0 (0 for pauses).
    lf0: f32,
    /// The utterance is this letter's name (index in `Voice::letter_names`):
    /// prefer the recording of that letter. -1: not a letter.
    letter: i32,
}

pub struct Synthesizer<'a> {
    pub voice: &'a Voice,
    pub frontend: &'a Frontend,
    pub weights: Weights,
    pub verbose: bool,
    /// `Frontend::class` of each voice phone id.
    class: Vec<u8>,
    /// English p, t, k (aspirated except after s) and s, as voice phone ids.
    aspirated_stops: Vec<u16>,
    s_id: Option<u16>,
}

#[derive(Debug, Default)]
pub struct Stats {
    pub targets: usize,
    pub joins: usize,
    pub cost: f32,
}

impl<'a> Synthesizer<'a> {
    pub fn new(voice: &'a Voice, frontend: &'a Frontend) -> Self {
        let class = voice.phones.iter().map(|p| frontend.class(p)).collect();
        let english = frontend.lang() == crate::frontend::Lang::En;
        let aspirated_stops = if english { ["p", "t", "k"].iter().filter_map(|p| voice.phone_id(p)).collect() } else { vec![] };
        let s_id = if english { voice.phone_id("s") } else { None };
        Synthesizer { voice, frontend, weights: Weights::default(), verbose: false, class, aspirated_stops, s_id }
    }

    /// Map a front-end phone to a voice phone id, with a substitution cost.
    fn resolve(&self, p: &str) -> Option<(u16, f32)> {
        let has = |id: u16| self.voice.index.contains_key(&(id, LEFT));
        if let Some(id) = self.voice.phone_id(p).filter(|&id| has(id)) {
            return Some((id, 0.0));
        }
        for s in self.frontend.substitutes(p) {
            if let Some(id) = self.voice.phone_id(s).filter(|&id| has(id)) {
                return Some((id, self.weights.substitute));
            }
        }
        None
    }

    fn targets(&self, segs: &[Seg]) -> Vec<Target> {
        // Resolve phones; drop any the voice cannot say at all.
        let mut resolved: Vec<(&Seg, u16, f32)> = Vec::new();
        for s in segs {
            match self.resolve(&s.phone) {
                Some((id, c)) => resolved.push((s, id, c)),
                None => eprintln!("warning: voice has no unit for phone {:?}; skipped", s.phone),
            }
        }
        let n = resolved.len();
        let key = resolved.iter().filter(|r| !r.0.is_pau()).map(|r| r.0.phone.as_str()).collect::<Vec<_>>().join(" ");
        let letter = self.voice.letter_names.iter().position(|k| *k == key).map_or(-1, |i| i as i32);
        let (from_start, to_end) =
            crate::voice::phrase_positions(&resolved.iter().map(|r| r.0.is_pau()).collect::<Vec<_>>());
        let mut out = Vec::new();
        for (i, &(s, id, c)) in resolved.iter().enumerate() {
            let prev = if i > 0 { resolved[i - 1].1 } else { 0 };
            let next = if i + 1 < n { resolved[i + 1].1 } else { 0 };
            let vowel = |k: usize| self.frontend.is_vowel(&self.voice.phones[k]);
            for half in [LEFT, RIGHT] {
                // The utterance starts inside a pause and ends inside one.
                if s.is_pau() && ((i == 0 && half == LEFT) || (i + 1 == n && half == RIGHT)) {
                    continue;
                }
                out.push(Target {
                    phone: id,
                    sub_cost: c,
                    half,
                    prev,
                    next,
                    prev_vowel: vowel(prev as usize),
                    next_vowel: vowel(next as usize),
                    stressed: s.stressed,
                    word_initial: s.word_initial,
                    word_final: s.word_final,
                    phrase_final: s.phrase_final,
                    pause_ms: s.pause_ms,
                    lf0: if s.is_pau() {
                        0.0
                    } else {
                        let v = self.frontend.is_vowel(&self.voice.phones[id as usize]);
                        self.voice.predict_lf0(crate::voice::f0_key(from_start[i], to_end[i], s.stressed, v))
                    },
                    letter,
                });
            }
        }
        out
    }

    fn target_cost(&self, t: &Target, u: &Unit) -> f32 {
        let w = &self.weights;
        let v = self.voice;
        // Neighbours shape a sound's edges: a vowel after "k" starts
        // differently from one after "b". Same place of articulation is a
        // near match; another place, or another kind of sound, is not.
        let ctx_cost = |want: u16, _want_vowel: bool, got: u16| -> f32 {
            if want == got {
                return 0.0;
            }
            let (a, b) = (self.class[want as usize], self.class[got as usize]);
            if a == b {
                if a == 1 { 0.5 } else { 0.3 }
            } else if a >= 10 && b >= 10 && (a % 10) == (b % 10) {
                0.6 // same place, palatalised or not
            } else {
                1.0
            }
        };
        let (near, far) = if t.half == LEFT {
            (ctx_cost(t.prev, t.prev_vowel, u.prev), ctx_cost(t.next, t.next_vowel, u.next))
        } else {
            (ctx_cost(t.next, t.next_vowel, u.next), ctx_cost(t.prev, t.prev_vowel, u.prev))
        };
        let mut c = t.sub_cost + w.ctx * near + w.ctx_far * far;
        if t.letter >= 0 && t.phone != 0 && !(u.letter_name && v.utt_letter[u.utt as usize] == t.letter) {
            c += w.letter_name;
        }
        if t.phone != 0 {
            if t.stressed != u.stressed && self.frontend.is_vowel(&v.phones[t.phone as usize]) {
                c += w.stress;
            }
            if t.half == LEFT && t.word_initial != u.word_initial {
                c += w.word_pos;
            }
            if t.half == RIGHT && t.word_final != u.word_final {
                c += w.word_pos;
            }
            if t.phrase_final != u.phrase_final {
                c += w.phrase_final;
            }
            if t.half == RIGHT && self.aspirated_stops.contains(&t.phone) {
                if let Some(s_id) = self.s_id {
                    if (t.prev == s_id) != (u.prev == s_id) {
                        c += w.aspiration;
                    }
                }
                // Word-initial: always a full, aspirated release. Inside a
                // word it may be a flap ("party" ~ "pardy"): the "T" of
                // "GPT" from "party" sounded like "D".
                if t.word_initial && !u.word_initial {
                    c += w.aspiration;
                }
            }
            let ul = crate::voice::unit_lf0(u);
            if t.lf0 > 0.0 && ul > 0.0 {
                c += w.f0_target * (ul - t.lf0).abs();
            }
            // Compare with the durations of this phone at the target's stress.
            let (m, sd) = v.dur_stats[u.phone as usize * 2 + t.stressed as usize];
            // Too short: by log ratio below a fraction of the mean, so rushed
            // vowels are not used where a full one is wanted.
            let floor = m * w.dur_short;
            if t.stressed && u.phone_dur < floor {
                c += w.duration_short * (floor / u.phone_dur.max(0.005)).ln();
            }
            let z = ((u.phone_dur - m) / sd).abs();
            if z > 1.5 {
                c += w.duration * (z - 1.5);
            }
        } else {
            // Prefer real, reasonably long pauses.
            if u.end - u.start < (v.sample_rate / 50) {
                c += 1.0;
            }
        }
        c
    }

    fn contiguous(&self, a: u32, b: u32) -> bool {
        b == a + 1 && self.voice.units[a as usize].utt == self.voice.units[b as usize].utt
    }

    fn join_cost(&self, a: u32, b: u32) -> f32 {
        if self.contiguous(a, b) {
            return 0.0;
        }
        let w = &self.weights;
        let ua = &self.voice.units[a as usize];
        let ub = &self.voice.units[b as usize];
        let (fa, fb) = (&ua.last, &ub.first);
        let mut d = 0.0;
        for k in 1..N_MFCC {
            let x = (fa.mfcc[k] - fb.mfcc[k]) * self.voice.mfcc_norm[k];
            d += x * x;
        }
        let mut c = w.join_base + w.join_mfcc * (d / (N_MFCC - 1) as f32).sqrt();
        match (fa.lf0 > 0.0, fb.lf0 > 0.0) {
            (true, true) => c += w.join_f0 * (fa.lf0 - fb.lf0).abs(),
            (false, false) => {}
            _ => c += w.join_voicing,
        }
        c += w.join_energy * (fa.energy - fb.energy).abs();
        if ua.half == RIGHT {
            c += w.join_phone_boundary;
        }
        c
    }

    fn select(&self, targets: &[Target]) -> (Vec<u32>, Stats) {
        let v = self.voice;
        let mut cands: Vec<Vec<(u32, f32)>> = Vec::with_capacity(targets.len());
        for (ti, t) in targets.iter().enumerate() {
            let pool = v.index.get(&(t.phone, t.half)).map(|x| x.as_slice()).unwrap_or(&[]);
            let mut scored: Vec<(u32, f32)> =
                pool.iter().map(|&u| (u, self.target_cost(t, &v.units[u as usize]))).collect();
            // Only the best `beam` are needed, in order: partition, then sort that part.
            let beam = self.weights.beam.min(scored.len());
            if beam > 0 && beam < scored.len() {
                scored.select_nth_unstable_by(beam - 1, |a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
                scored.truncate(beam);
            }
            scored.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
            let mut keep: Vec<(u32, f32)> = scored.iter().take(self.weights.beam).copied().collect();
            let mut seen: HashSet<u32> = keep.iter().map(|x| x.0).collect();
            // Natural successors of the previous target's candidates.
            if ti > 0 {
                for &(p, _) in &cands[ti - 1] {
                    let s = p + 1;
                    if (s as usize) < v.units.len() && self.contiguous(p, s) {
                        let u = &v.units[s as usize];
                        if u.phone == t.phone && u.half == t.half && seen.insert(s) {
                            keep.push((s, self.target_cost(t, u)));
                        }
                    }
                }
            }
            cands.push(keep);
        }

        // Viterbi.
        let n = targets.len();
        let mut cost: Vec<Vec<f32>> = Vec::with_capacity(n);
        let mut back: Vec<Vec<usize>> = Vec::with_capacity(n);
        cost.push(cands[0].iter().map(|c| c.1).collect());
        back.push(vec![0; cands[0].len()]);
        for i in 1..n {
            let mut ci = Vec::with_capacity(cands[i].len());
            let mut bi = Vec::with_capacity(cands[i].len());
            for &(u, tc) in &cands[i] {
                let mut best = (f32::INFINITY, 0usize);
                for (j, &(p, _)) in cands[i - 1].iter().enumerate() {
                    let c = cost[i - 1][j] + self.join_cost(p, u);
                    if c < best.0 {
                        best = (c, j);
                    }
                }
                ci.push(best.0 + tc);
                bi.push(best.1);
            }
            cost.push(ci);
            back.push(bi);
        }
        let mut path = vec![0u32; n];
        let (mut j, total) = cost[n - 1]
            .iter()
            .enumerate()
            .min_by(|a, b| a.1.total_cmp(b.1))
            .map(|(j, c)| (j, *c))
            .unwrap();
        for i in (0..n).rev() {
            path[i] = cands[i][j].0;
            j = back[i][j];
        }
        let joins = path.windows(2).filter(|w| !self.contiguous(w[0], w[1])).count();
        (path, Stats { targets: n, joins, cost: total })
    }

    /// Text to waveform (f32, voice sample rate).
    pub fn synthesize(&self, text: &str, rate: f32) -> (Vec<f32>, Stats) {
        let segs = self.frontend.analyze(text);
        self.synthesize_segs(&segs, rate)
    }

    pub fn synthesize_segs(&self, segs: &[Seg], rate: f32) -> (Vec<f32>, Stats) {
        let (wav, kinds, stats) = self.synthesize_kinds(segs);
        let mut wav = dsp::speed_by_kind(&wav, &kinds, rate, self.voice.sample_rate);
        let peak = wav.iter().fold(0f32, |m, x| m.max(x.abs()));
        if peak > 0.97 {
            wav.iter_mut().for_each(|x| *x *= 0.97 / peak);
        }
        (wav, stats)
    }

    /// Synthesize at natural speed, with the kind of sound of every sample
    /// (`dsp::PAUSE`, `VOWEL` or `CONSONANT`, and `SOUND_START`), for speeding up.
    pub fn synthesize_kinds(&self, segs: &[Seg]) -> (Vec<f32>, Vec<u8>, Stats) {
        let targets = self.targets(segs);
        if targets.iter().all(|t| t.phone == 0) {
            let n = self.voice.sample_rate as usize / 4;
            return (vec![0.0; n], vec![dsp::PAUSE; n], Stats::default());
        }
        let (path, stats) = self.select(&targets);
        if self.verbose {
            for (t, &u) in targets.iter().zip(&path) {
                let un = &self.voice.units[u as usize];
                eprintln!(
                    "{:>4}{} <- {} [{:.3}-{:.3}s] tc={:.2}",
                    self.voice.phones[t.phone as usize],
                    if t.half == LEFT { "_L" } else { "_R" },
                    self.voice.utts[un.utt as usize].name,
                    un.start as f32 / self.voice.sample_rate as f32,
                    un.end as f32 / self.voice.sample_rate as f32,
                    self.target_cost(t, un)
                );
            }
            eprintln!("targets={} joins={} cost={:.1}", stats.targets, stats.joins, stats.cost);
        }
        let (wav, kinds) = self.render(&targets, &path);
        (wav, kinds, stats)
    }

    fn render(&self, targets: &[Target], path: &[u32]) -> (Vec<f32>, Vec<u8>) {
        let v = self.voice;
        let sr = v.sample_rate as usize;
        let mut r = Renderer { v, out: Vec::new(), cursor: None, ovl: sr * 8 / 1000, search: sr * 5 / 1000 };
        let edge = sr * 20 / 1000; // audio kept on the speech side of a pause
        let mut kinds: Vec<u8> = Vec::new();
        for (t, &ui) in targets.iter().zip(path) {
            let u = &v.units[ui as usize];
            let kind = if t.phone == 0 {
                dsp::PAUSE
            } else if self.frontend.is_vowel(&v.phones[t.phone as usize]) {
                dsp::VOWEL
            } else {
                dsp::CONSONANT
            };
            if t.phone == 0 {
                let want = t.pause_ms as usize * sr / 1000 / 2;
                let len = (u.end - u.start) as usize;
                let keep = len.min(edge).min(want);
                if t.half == LEFT {
                    // Speech decays into the pause.
                    r.append(u.utt, u.start as usize, u.start as usize + keep);
                    let n = r.out.len();
                    let k = keep.min(n);
                    for i in 0..k {
                        r.out[n - k + i] *= 1.0 - (i + 1) as f32 / k as f32;
                    }
                    r.silence(want - keep);
                } else {
                    r.silence(want - keep);
                    let start = u.end as usize - keep;
                    let n0 = r.out.len();
                    r.append(u.utt, start, u.end as usize);
                    let k = r.out.len() - n0;
                    for i in 0..k {
                        r.out[n0 + i] *= i as f32 / k as f32;
                    }
                }
            } else {
                r.append(u.utt, u.start as usize, u.end as usize);
            }
            // A join may have rewritten the last few samples; the kind of
            // the new samples is this target's. A sound starts with its first half.
            let first = kinds.len();
            kinds.resize(r.out.len(), kind);
            if t.half == LEFT && first < kinds.len() {
                kinds[first] |= dsp::SOUND_START;
            }
        }
        kinds.resize(r.out.len(), dsp::PAUSE);
        (r.out, kinds)
    }
}

struct Renderer<'a> {
    v: &'a Voice,
    out: Vec<f32>,
    /// Source position that would continue the output seamlessly.
    cursor: Option<(u32, usize)>,
    ovl: usize,
    search: usize,
}

impl Renderer<'_> {
    fn silence(&mut self, n: usize) {
        self.out.extend(std::iter::repeat_n(0.0, n));
        self.cursor = None;
    }

    fn append(&mut self, utt: u32, s: usize, e: usize) {
        if e <= s {
            return;
        }
        let v = self.v;
        match self.cursor {
            Some((cu, cp)) if cu == utt && cp == s => {
                self.out.extend((s..e).map(|i| v.sample(utt, i as isize)));
            }
            None => {
                // Start from silence with a short fade-in.
                let f = (e - s).min(32);
                self.out.extend((s..e).enumerate().map(|(k, i)| {
                    let g = if k < f { k as f32 / f as f32 } else { 1.0 };
                    v.sample(utt, i as isize) * g
                }));
            }
            Some((cu, cp)) => {
                // Overlap-add join: extend the previous unit past its end and
                // cross-fade into the new one, shifted to best match.
                let len = e - s;
                let l = self.ovl.min((len / 2).max(1));
                let range = self.search.min(len / 2) as isize;
                let a: Vec<f32> = (0..l).map(|k| v.sample(cu, (cp + k) as isize)).collect();
                let mut best = (0isize, f32::MIN);
                for d in -range..=range {
                    let b0 = s as isize + d;
                    if b0 < 0 || (b0 as usize + l) > v.utt_len(utt) {
                        continue;
                    }
                    let (mut xy, mut yy) = (0f32, 1e-9f32);
                    for k in 0..l {
                        let y = v.sample(utt, b0 + k as isize);
                        xy += a[k] * y;
                        yy += y * y;
                    }
                    let score = xy / yy.sqrt();
                    if score > best.1 {
                        best = (d, score);
                    }
                }
                let b0 = (s as isize + best.0).max(0) as usize;
                for k in 0..l {
                    let w = 0.5 - 0.5 * (std::f32::consts::PI * (k as f32 + 0.5) / l as f32).cos();
                    let y = v.sample(utt, (b0 + k) as isize);
                    self.out.push(a[k] * (1.0 - w) + y * w);
                }
                let from = b0 + l;
                if from < e {
                    self.out.extend((from..e).map(|i| v.sample(utt, i as isize)));
                }
                self.cursor = Some((utt, from.max(e)));
                return;
            }
        }
        self.cursor = Some((utt, e));
    }
}
