//! Voice database: half-phone units cut from a labelled speech corpus, the
//! audio they point into, and the statistics the selector needs.
//!
//! A corpus directory is expected in the Festvox layout used by CMU ARCTIC
//! and the msu_ru_nsh voice:
//!
//! ```text
//! etc/txt.done.data   ( utt_id "transcript" )
//! lab/utt_id.lab      xwaves labels: end-time 125 phone
//! wav/utt_id.wav      mono speech
//! ```

use crate::dsp::{self, Analyzer, Frame, N_MFCC};
use crate::frontend::{Frontend, Lang};
use crate::text::Seg;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{BufReader, BufWriter};
use std::path::Path;

pub const LEFT: u8 = 0;
pub const RIGHT: u8 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Unit {
    pub phone: u16,
    /// LEFT (first half of the phone) or RIGHT (second half).
    pub half: u8,
    pub utt: u32,
    /// Sample range in the utterance audio.
    pub start: u32,
    pub end: u32,
    pub prev: u16,
    pub next: u16,
    pub stressed: bool,
    pub word_initial: bool,
    pub word_final: bool,
    pub phrase_final: bool,
    /// Duration of the whole phone, seconds.
    pub phone_dur: f32,
    /// Phones since the last pause and until the next one (this one excluded).
    pub from_start: u8,
    pub to_end: u8,
    pub vowel: bool,
    /// Part of a letter's name in a letter recording ("Буква гэ.", "The letter B.").
    pub letter_name: bool,
    /// Acoustics at the start and end of the unit.
    pub first: Frame,
    pub last: Frame,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Utterance {
    pub name: String,
    /// Where the recording is in the voice's audio, in samples.
    pub offset: u64,
    pub len: u32,
}

/// All recordings of a voice, one after another, as 16-bit samples: kept in
/// memory while a voice is built, memory-mapped from `audio.pcm` when one is
/// loaded, so loading reads no audio and the system pages it in as needed.
pub enum Audio {
    Owned(Vec<i16>),
    Mapped { ptr: *const i16, len: usize, bytes: usize },
}

// The mapping is read-only and lives as long as the Audio.
unsafe impl Send for Audio {}
unsafe impl Sync for Audio {}

impl Default for Audio {
    fn default() -> Self {
        Audio::Owned(Vec::new())
    }
}

impl Audio {
    pub fn samples(&self) -> &[i16] {
        match self {
            Audio::Owned(v) => v,
            // SAFETY: ptr/len describe a live read-only mapping of whole i16s.
            Audio::Mapped { ptr, len, .. } => unsafe { std::slice::from_raw_parts(*ptr, *len) },
        }
    }

    fn map(path: &Path) -> Result<Audio> {
        use std::os::fd::AsRawFd;
        let f = std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
        let bytes = f.metadata()?.len() as usize;
        if bytes < 2 {
            return Ok(Audio::default());
        }
        // SAFETY: a private read-only mapping of an open file; checked below.
        let ptr = unsafe {
            libc::mmap(std::ptr::null_mut(), bytes, libc::PROT_READ, libc::MAP_PRIVATE, f.as_raw_fd(), 0)
        };
        if ptr == libc::MAP_FAILED {
            bail!("cannot map {}: {}", path.display(), std::io::Error::last_os_error());
        }
        Ok(Audio::Mapped { ptr: ptr as *const i16, len: bytes / 2, bytes })
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        if let Audio::Mapped { ptr, bytes, .. } = *self {
            // SAFETY: unmapping the mapping made in `map`, once.
            unsafe { libc::munmap(ptr as *mut libc::c_void, bytes) };
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct Voice {
    pub lang: Lang,
    pub sample_rate: u32,
    pub phones: Vec<String>,
    pub units: Vec<Unit>,
    pub utts: Vec<Utterance>,
    /// Per phone: mean and standard deviation of duration (s).
    /// Duration mean and deviation, indexed by `phone * 2 + stressed`.
    pub dur_stats: Vec<(f32, f32)>,
    /// Per MFCC dimension: 1 / standard deviation.
    pub mfcc_norm: [f32; N_MFCC],
    /// Typical log F0 by position in the phrase, stress and vowel-ness (see `f0_key`).
    pub f0_model: Vec<((u8, u8, u8), f32)>,
    pub f0_mean: f32,
    /// The phones of each letter name the voice has a letter recording of
    /// (space-separated, pauses left out), for preferring those recordings
    /// when a single letter is spoken.
    pub letter_names: Vec<String>,
    /// For each utterance: the index in `letter_names` of the letter it is a
    /// recording of, or -1.
    pub utt_letter: Vec<i32>,
    /// The recordings (`audio.pcm` next to `voice.bin`).
    #[serde(skip)]
    pub audio: Audio,
    #[serde(skip)]
    pub f0_map: HashMap<(u8, u8, u8), f32>,
    #[serde(skip)]
    pub index: HashMap<(u16, u8), Vec<u32>>,
    #[serde(skip)]
    phone_ids: HashMap<String, u16>,
}

struct LabPhone {
    name: String,
    start: f32,
    end: f32,
}

fn read_lab(path: &Path) -> Result<Vec<LabPhone>> {
    let src = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let mut out: Vec<LabPhone> = Vec::new();
    let mut in_body = false;
    let mut t0 = 0.0f32;
    for line in src.lines() {
        if !in_body {
            if line.trim() == "#" {
                in_body = true;
            }
            continue;
        }
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 3 {
            continue;
        }
        let end: f32 = f[0].parse().unwrap_or(t0);
        let name = match f[2] {
            "ssil" | "sil" | "h#" | "SIL" => "pau",
            n => n,
        }
        .to_string();
        if end <= t0 && name != "pau" {
            continue;
        }
        if name == "pau" && out.last().is_some_and(|p| p.name == "pau") {
            out.last_mut().unwrap().end = end; // merge adjacent pauses
        } else {
            out.push(LabPhone { name, start: t0, end });
        }
        t0 = end;
    }
    Ok(out)
}

fn read_prompts(path: &Path) -> Result<Vec<(String, String)>> {
    let src = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let mut out = Vec::new();
    for line in src.lines() {
        // ( id "text" )
        let l = line.trim().trim_start_matches('(').trim_end_matches(')').trim();
        let Some((id, rest)) = l.split_once(char::is_whitespace) else { continue };
        let text = rest.trim().trim_matches('"').replace("\\\"", "\"");
        out.push((id.to_string(), text));
    }
    Ok(out)
}

/// Align predicted phones to labelled phones (edit distance) so that stress
/// and word-position features can be copied onto the recorded phones.
fn align(lab: &[&str], pred: &[&str], is_vowel: &dyn Fn(&str) -> bool) -> Vec<Option<usize>> {
    let (n, m) = (lab.len(), pred.len());
    let mut d = vec![vec![0f32; m + 1]; n + 1];
    for i in 0..=n {
        d[i][0] = i as f32;
    }
    for j in 0..=m {
        d[0][j] = j as f32;
    }
    let sub = |a: &str, b: &str| {
        if a == b {
            0.0
        } else if is_vowel(a) == is_vowel(b) {
            0.6
        } else {
            1.5
        }
    };
    for i in 1..=n {
        for j in 1..=m {
            d[i][j] = (d[i - 1][j - 1] + sub(lab[i - 1], pred[j - 1]))
                .min(d[i - 1][j] + 1.0)
                .min(d[i][j - 1] + 1.0);
        }
    }
    let mut map = vec![None; n];
    let (mut i, mut j) = (n, m);
    while i > 0 && j > 0 {
        if (d[i][j] - (d[i - 1][j - 1] + sub(lab[i - 1], pred[j - 1]))).abs() < 1e-4 {
            map[i - 1] = Some(j - 1);
            i -= 1;
            j -= 1;
        } else if (d[i][j] - (d[i - 1][j] + 1.0)).abs() < 1e-4 {
            i -= 1;
        } else {
            j -= 1;
        }
    }
    map
}

/// For each segment, the number of non-pause segments since the last pause
/// and until the next one, capped at 255.
pub fn phrase_positions(is_pau: &[bool]) -> (Vec<u8>, Vec<u8>) {
    let n = is_pau.len();
    let (mut from, mut to) = (vec![0u8; n], vec![0u8; n]);
    let mut c = 0usize;
    for i in 0..n {
        if is_pau[i] {
            c = 0;
        } else {
            from[i] = c.min(255) as u8;
            c += 1;
        }
    }
    c = 0;
    for i in (0..n).rev() {
        if is_pau[i] {
            c = 0;
        } else {
            to[i] = c.min(255) as u8;
            c += 1;
        }
    }
    (from, to)
}

fn bucket(n: u8) -> u8 {
    match n {
        0..=3 => n,
        4..=5 => 4,
        6..=8 => 5,
        9..=12 => 6,
        _ => 7,
    }
}

/// Key of the pitch model: position buckets from the phrase start and end,
/// and stress × vowel.
pub fn f0_key(from_start: u8, to_end: u8, stressed: bool, vowel: bool) -> (u8, u8, u8) {
    (bucket(from_start), bucket(to_end), stressed as u8 * 2 + vowel as u8)
}

/// A unit's log F0: the mean of its voiced edges, 0 if both are unvoiced.
pub fn unit_lf0(u: &Unit) -> f32 {
    match (u.first.lf0 > 0.0, u.last.lf0 > 0.0) {
        (true, true) => 0.5 * (u.first.lf0 + u.last.lf0),
        (true, false) => u.first.lf0,
        (false, true) => u.last.lf0,
        _ => 0.0,
    }
}

impl Voice {
    /// Predicted log F0 for a target position; the voice's mean if the
    /// combination was not seen often enough.
    pub fn predict_lf0(&self, key: (u8, u8, u8)) -> f32 {
        self.f0_map.get(&key).copied().unwrap_or(self.f0_mean)
    }
}

/// The file beside `voice.bin` that holds a voice's audio.
pub const AUDIO_FILE: &str = "audio.pcm";

/// Vowel RMS level every recording is scaled to when a voice is built.
pub const VOWEL_RMS: f32 = 0.1;

pub fn is_held_out(index: usize, holdout: Option<usize>) -> bool {
    holdout.is_some_and(|n| n > 1 && index % n == n - 1)
}

pub fn read_prompts_pub(path: &Path) -> Result<Vec<(String, String)>> {
    read_prompts(path)
}

pub struct BuildReport {
    pub utterances: usize,
    pub phones: usize,
    pub seconds: f32,
    pub mismatched: usize,
}

impl Voice {
    pub fn phone_id(&self, p: &str) -> Option<u16> {
        self.phone_ids.get(p).copied()
    }

    fn reindex(&mut self) {
        self.phone_ids = self.phones.iter().enumerate().map(|(i, p)| (p.clone(), i as u16)).collect();
        self.f0_map = self.f0_model.iter().copied().collect();
        self.index.clear();
        for (i, u) in self.units.iter().enumerate() {
            self.index.entry((u.phone, u.half)).or_default().push(i as u32);
        }
    }

    /// `holdout`: leave out every n-th utterance (indices n-1, 2n-1, ...),
    /// to test the voice on recordings it has not seen.
    pub fn build(
        corpus: &Path,
        frontend: &Frontend,
        limit: Option<usize>,
        holdout: Option<usize>,
    ) -> Result<(Voice, BuildReport)> {
        let prompts = read_prompts(&corpus.join("etc/txt.done.data"))?;
        if prompts.is_empty() {
            bail!("no prompts in {}", corpus.join("etc/txt.done.data").display());
        }
        let mut v = Voice {
            lang: frontend.lang(),
            sample_rate: 0,
            phones: vec!["pau".into()],
            units: Vec::new(),
            utts: Vec::new(),
            dur_stats: Vec::new(),
            mfcc_norm: [1.0; N_MFCC],
            f0_model: Vec::new(),
            f0_mean: 0.0,
            letter_names: Vec::new(),
            utt_letter: Vec::new(),
            audio: Audio::default(),
            f0_map: HashMap::new(),
            index: HashMap::new(),
            phone_ids: HashMap::new(),
        };
        let mut ids: HashMap<String, u16> = HashMap::from([("pau".to_string(), 0)]);
        let mut analyzer: Option<Analyzer> = None;
        let mut report = BuildReport { utterances: 0, phones: 0, seconds: 0.0, mismatched: 0 };
        let is_vowel = |p: &str| frontend.is_vowel(p);

        for (k, (id, text)) in prompts.iter().enumerate() {
            if limit.is_some_and(|l| k >= l) {
                break;
            }
            if is_held_out(k, holdout) {
                continue;
            }
            let lab_path = corpus.join("lab").join(format!("{id}.lab"));
            let wav_path = corpus.join("wav").join(format!("{id}.wav"));
            if !lab_path.exists() || !wav_path.exists() {
                eprintln!("skip {id}: missing lab or wav");
                continue;
            }
            let lab = read_lab(&lab_path)?;
            let (mut audio, rate) = dsp::read_wav(&wav_path)?;
            if v.sample_rate == 0 {
                v.sample_rate = rate;
                analyzer = Some(Analyzer::new(rate));
            } else if rate != v.sample_rate {
                audio = dsp::resample(&audio, rate, v.sample_rate);
            }
            // Even out loudness between recordings, as Festvox's
            // find_powerfactors does: scale each so its vowels have the same
            // RMS level, so that units from different recordings (and short
            // utterances such as letters) come out equally loud.
            {
                let sr = v.sample_rate as f32;
                let (mut sum, mut n) = (0f64, 0usize);
                for p in lab.iter().filter(|p| is_vowel(&p.name)) {
                    let a = ((p.start * sr) as usize).min(audio.len());
                    let b = ((p.end * sr) as usize).min(audio.len());
                    sum += audio[a..b].iter().map(|x| (*x as f64).powi(2)).sum::<f64>();
                    n += b - a;
                }
                if n > (sr as usize) / 20 {
                    let rms = (sum / n as f64).sqrt() as f32;
                    let gain = (VOWEL_RMS / rms.max(1e-4)).clamp(0.25, 4.0);
                    audio.iter_mut().for_each(|x| *x = (*x * gain).clamp(-1.0, 1.0));
                }
            }
            let an = analyzer.as_ref().unwrap();
            let sr = v.sample_rate as f32;

            // Transfer stress and word boundaries from the front end's
            // prediction onto the labelled phones.
            let pred: Vec<Seg> = frontend.analyze(text).into_iter().filter(|s| !s.is_pau()).collect();
            let lab_sp: Vec<(usize, &str)> =
                lab.iter().enumerate().filter(|(_, p)| p.name != "pau").map(|(i, p)| (i, p.name.as_str())).collect();
            let lab_names: Vec<&str> = lab_sp.iter().map(|x| x.1).collect();
            let pred_names: Vec<&str> = pred.iter().map(|s| s.phone.as_str()).collect();
            let map = align(&lab_names, &pred_names, &is_vowel);
            if std::env::var_os("CTTS_SHOW_MISMATCH").is_some() && lab_names != pred_names {
                eprintln!("{id}: labels {:?}\n{id}: front end {:?}", lab_names.join(" "), pred_names.join(" "));
            }
            let mut feats: Vec<Seg> = lab.iter().map(|p| Seg { phone: p.name.clone(), ..Seg::pau(0) }).collect();
            for (k, (li, name)) in lab_sp.iter().enumerate() {
                match map[k] {
                    Some(j) => {
                        let s = &pred[j];
                        if s.phone != *name {
                            report.mismatched += 1;
                        }
                        feats[*li].stressed = s.stressed && is_vowel(name);
                        feats[*li].word_initial = s.word_initial;
                        feats[*li].word_final = s.word_final;
                    }
                    None => report.mismatched += 1,
                }
                if frontend.inherent_stress(name) {
                    feats[*li].stressed = true;
                }
            }
            // Word boundaries also fall at every pause.
            for i in 0..feats.len() {
                if feats[i].is_pau() {
                    continue;
                }
                if i == 0 || feats[i - 1].is_pau() {
                    feats[i].word_initial = true;
                }
                if i + 1 == feats.len() || feats[i + 1].is_pau() {
                    feats[i].word_final = true;
                }
            }
            // Phrase-final: the last word before each pause.
            let mut in_last_word = true;
            for i in (0..feats.len()).rev() {
                if feats[i].is_pau() {
                    in_last_word = true;
                    continue;
                }
                feats[i].phrase_final = in_last_word;
                if feats[i].word_initial {
                    in_last_word = false;
                }
            }

            // A letter recording (id with "_letter"): after the carrier word
            // ("буква", "letter") comes the letter's name. Its phones, counted
            // without pauses from `name_from` on, are marked.
            let mut name_from = usize::MAX;
            let mut letter = -1i32;
            if id.contains("_letter") {
                let words: Vec<&str> = text.split_whitespace().collect();
                let carrier_end = words
                    .iter()
                    .position(|w| {
                        let w = w.replace('+', "").to_lowercase();
                        w == "буква" || w == "letter"
                    })
                    .map(|k| k + 1)
                    .unwrap_or(0);
                let carrier = words[..carrier_end].join(" ");
                name_from = frontend.analyze_words(&carrier).iter().filter(|s| !s.is_pau()).count();
                // The name's phones as aligned, up to the next pause (the text
                // alone may mislead: "A" reads as the article).
                let mut name = Vec::new();
                let mut seen = 0;
                for p in &lab {
                    if p.name == "pau" {
                        if !name.is_empty() {
                            break;
                        }
                    } else {
                        if seen >= name_from {
                            name.push(p.name.clone());
                        }
                        seen += 1;
                    }
                }
                let key = name.join(" ");
                if !key.is_empty() && !v.letter_names.contains(&key) {
                    v.letter_names.push(key.clone());
                }
                letter = v.letter_names.iter().position(|k| *k == key).map_or(-1, |i| i as i32);
            }
            v.utt_letter.push(letter);
            let mut spoken = 0usize; // phones before this one, pauses left out
            let utt = v.utts.len() as u32;
            let to_samp = |t: f32| ((t * sr).round().max(0.0) as usize).min(audio.len());
            let mut phone_id = |name: &str, phones: &mut Vec<String>| -> u16 {
                *ids.entry(name.to_string()).or_insert_with(|| {
                    phones.push(name.to_string());
                    (phones.len() - 1) as u16
                })
            };
            let pids: Vec<u16> = lab.iter().map(|p| phone_id(&p.name, &mut v.phones)).collect();
            let (from_start, to_end) = phrase_positions(&lab.iter().map(|p| p.name == "pau").collect::<Vec<_>>());
            for (i, p) in lab.iter().enumerate() {
                let s = to_samp(p.start);
                let e = to_samp(p.end).max(s);
                let mid = (s + e) / 2;
                let fs = an.frame(&audio, s);
                let fm = an.frame(&audio, mid);
                let fe = an.frame(&audio, e);
                let prev = if i > 0 { pids[i - 1] } else { 0 };
                let next = if i + 1 < lab.len() { pids[i + 1] } else { 0 };
                let f = &feats[i];
                for (half, a, b, fa, fb) in [(LEFT, s, mid, fs, fm), (RIGHT, mid, e, fm, fe)] {
                    v.units.push(Unit {
                        phone: pids[i],
                        half,
                        utt,
                        start: a as u32,
                        end: b as u32,
                        prev,
                        next,
                        stressed: f.stressed,
                        word_initial: f.word_initial,
                        word_final: f.word_final,
                        phrase_final: f.phrase_final,
                        phone_dur: p.end - p.start,
                        from_start: from_start[i],
                        to_end: to_end[i],
                        vowel: is_vowel(&p.name),
                        // Not the first half of the name's first sound after a
                        // carrier word: it glides out of it ("letter" → an "r").
                        letter_name: p.name != "pau" && spoken >= name_from && !(name_from > 0 && spoken == name_from && half == LEFT),
                        first: fa,
                        last: fb,
                    });
                }
                if p.name != "pau" {
                    report.phones += 1;
                    spoken += 1;
                }
            }
            report.seconds += audio.len() as f32 / sr;
            report.utterances += 1;
            let Audio::Owned(all) = &mut v.audio else { unreachable!("a voice being built owns its audio") };
            v.utts.push(Utterance { name: id.clone(), offset: all.len() as u64, len: audio.len() as u32 });
            all.extend(audio.iter().map(|x| (x.clamp(-1.0, 1.0) * 32767.0) as i16));
            if report.utterances % 100 == 0 {
                eprintln!("  {} utterances", report.utterances);
            }
        }
        if v.units.is_empty() {
            bail!("no units were built");
        }

        // Duration statistics per phone and stress (one sample per phone: the
        // left half).
        let np = v.phones.len();
        let mut sum = vec![(0f64, 0f64, 0usize); np * 2];
        for u in v.units.iter().filter(|u| u.half == LEFT) {
            let e = &mut sum[u.phone as usize * 2 + u.stressed as usize];
            e.0 += u.phone_dur as f64;
            e.1 += (u.phone_dur as f64).powi(2);
            e.2 += 1;
        }
        v.dur_stats = sum
            .iter()
            .map(|&(s, s2, n)| {
                if n < 5 {
                    return (0.0, 0.0); // filled from the other stress below
                }
                let m = s / n as f64;
                let var = (s2 / n as f64 - m * m).max(1e-6);
                (m as f32, var.sqrt().max(0.005) as f32)
            })
            .collect();
        for p in 0..np {
            for s in 0..2 {
                if v.dur_stats[p * 2 + s].1 == 0.0 {
                    let other = v.dur_stats[p * 2 + 1 - s];
                    v.dur_stats[p * 2 + s] = if other.1 > 0.0 { other } else { (0.08, 0.03) };
                }
            }
        }

        // MFCC normalisation over speech frames.
        let mut acc = [(0f64, 0f64); N_MFCC];
        let mut n = 0usize;
        for u in v.units.iter().filter(|u| u.phone != 0) {
            for (d, a) in acc.iter_mut().enumerate() {
                let x = u.first.mfcc[d] as f64;
                a.0 += x;
                a.1 += x * x;
            }
            n += 1;
        }
        for d in 0..N_MFCC {
            let m = acc[d].0 / n.max(1) as f64;
            let var = (acc[d].1 / n.max(1) as f64 - m * m).max(1e-6);
            v.mfcc_norm[d] = (1.0 / var.sqrt()) as f32;
        }
        // Pitch model: mean log F0 of voiced units for each key.
        let mut acc: HashMap<(u8, u8, u8), (f64, usize)> = HashMap::new();
        let (mut all, mut nall) = (0f64, 0usize);
        for u in v.units.iter().filter(|u| u.phone != 0) {
            let lf0 = unit_lf0(u);
            if lf0 > 0.0 {
                let e = acc.entry(f0_key(u.from_start, u.to_end, u.stressed, u.vowel)).or_default();
                e.0 += lf0 as f64;
                e.1 += 1;
                all += lf0 as f64;
                nall += 1;
            }
        }
        v.f0_mean = (all / nall.max(1) as f64) as f32;
        v.f0_model = acc.into_iter().filter(|(_, (_, n))| *n >= 5).map(|(k, (s, n))| (k, (s / n as f64) as f32)).collect();
        v.f0_model.sort_by_key(|(k, _)| *k);
        v.reindex();
        Ok((v, report))
    }

    /// Write `path` (everything but the audio) and `audio.pcm` beside it
    /// (16-bit little-endian samples).
    pub fn save(&self, path: &Path) -> Result<()> {
        use std::io::Write;
        let f = std::fs::File::create(path).with_context(|| format!("creating {}", path.display()))?;
        bincode::serialize_into(BufWriter::new(f), self)?;
        let pcm = path.with_file_name(AUDIO_FILE);
        let mut w = BufWriter::new(std::fs::File::create(&pcm).with_context(|| format!("creating {}", pcm.display()))?);
        for x in self.audio.samples() {
            w.write_all(&x.to_le_bytes())?;
        }
        w.flush()?;
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Voice> {
        let f = std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
        let mut v: Voice = bincode::deserialize_from(BufReader::new(f))
            .with_context(|| format!("decoding {} (a voice built by an older version: rebuild it)", path.display()))?;
        v.audio = Audio::map(&path.with_file_name(AUDIO_FILE))?;
        let need = v.utts.iter().map(|u| u.offset + u.len as u64).max().unwrap_or(0);
        if (v.audio.samples().len() as u64) < need {
            bail!("{} is shorter than {} says: rebuild the voice", AUDIO_FILE, path.display());
        }
        v.reindex();
        Ok(v)
    }

    /// Sample `i` of utterance `utt` as f32, zero outside the recording.
    #[inline]
    pub fn sample(&self, utt: u32, i: isize) -> f32 {
        let u = &self.utts[utt as usize];
        if i < 0 || i as usize >= u.len as usize {
            0.0
        } else {
            self.audio.samples()[u.offset as usize + i as usize] as f32 / 32768.0
        }
    }

    pub fn utt_len(&self, utt: u32) -> usize {
        self.utts[utt as usize].len as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aligns_with_substitution() {
        let v = |p: &str| matches!(p, "a" | "e" | "o");
        let m = align(&["k", "a", "t", "o"], &["k", "e", "t"], &v);
        assert_eq!(m, vec![Some(0), Some(1), Some(2), None]);
    }
}
