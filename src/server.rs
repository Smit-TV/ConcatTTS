//! `ctts serve`: a long-running synthesis server for screen readers.
//!
//! The voices stay loaded and requests come one per line on stdin. Replies go
//! to stdout, in order. The protocol is line based, with binary audio
//! following an AUDIO header:
//!
//! ```text
//! -> (at start)   READY <voice>,<voice>      voices found, not yet loaded
//! <- LOAD <voice>
//! -> LOADED <voice> <sample-rate>  |  ERROR - <message>
//! <- SPEAK <id> <voice> <rate> <pitch> <volume> <spell>\t<text>
//! -> AUDIO <id> <nbytes>\n<nbytes of s16le mono PCM>
//! -> DONE <id>                     |  ERROR <id> <message>
//! <- QUIT
//! ```
//!
//! * A voice is a directory under the voices root holding `voice.bin` and
//!   `lang`, and optionally `family` (default `default`) and `name`. Its id is
//!   the directory name.
//! * `voice` in SPEAK is a voice id, or `auto:<lang>[:<family>]`: in auto mode
//!   Latin text goes to the family's English voice and Cyrillic text to its
//!   Russian one, and text in neither script uses `<lang>`.
//! * `rate` is a tempo factor (1.0 natural), `pitch` a pitch factor (1.0
//!   natural), `volume` a gain from 0.0 to 1.0, `spell` is 1 to read letter
//!   by letter.
//! * Leading silence is trimmed so speech starts at once.

use crate::dsp;
use crate::frontend::{Frontend, Lang};
use crate::synth::Synthesizer;
use crate::voice::Voice;
use anyhow::{Result, anyhow, bail};
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

struct Loaded {
    fe: Frontend,
    voice: Voice,
}

#[derive(Debug, Clone)]
pub struct VoiceEntry {
    pub id: String,
    pub lang: Lang,
    pub family: String,
}

/// The voices under `root`, sorted by id.
pub fn discover(root: &Path) -> Vec<VoiceEntry> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(root) else { return out };
    for e in rd.flatten() {
        let dir = e.path();
        let read = |f: &str| std::fs::read_to_string(dir.join(f)).ok().map(|s| s.trim().to_string());
        let (Some(lang), true) = (read("lang"), dir.join("voice.bin").exists()) else { continue };
        let Ok(lang) = Lang::parse(&lang) else { continue };
        let family = read("family").filter(|f| !f.is_empty()).unwrap_or_else(|| "default".into());
        out.push(VoiceEntry { id: e.file_name().to_string_lossy().into_owned(), lang, family });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

pub struct Server {
    root: PathBuf,
    available: Vec<VoiceEntry>,
    loaded: HashMap<String, Loaded>,
    /// Output rate; every voice is resampled to the first one loaded.
    rate: Option<u32>,
}

#[derive(Debug, PartialEq, Clone, Copy)]
enum Script {
    Latin,
    Cyrillic,
    Neutral,
}

fn script(c: char) -> Script {
    if c.is_ascii_alphabetic() {
        Script::Latin
    } else if ('\u{0400}'..='\u{04ff}').contains(&c) {
        Script::Cyrillic
    } else {
        Script::Neutral
    }
}

/// Split text into runs of one script. Text in neither script (digits,
/// punctuation) stays with the run before it, or else the run after it.
fn split_scripts(text: &str, default: Lang) -> Vec<(Lang, String)> {
    let mut runs: Vec<(Option<Lang>, String)> = Vec::new();
    for c in text.chars() {
        let lang = match script(c) {
            Script::Latin => Some(Lang::En),
            Script::Cyrillic => Some(Lang::Ru),
            Script::Neutral => None,
        };
        match runs.last_mut() {
            Some((cur, s)) if lang.is_none() || *cur == lang || cur.is_none() => {
                if cur.is_none() {
                    *cur = lang;
                }
                s.push(c);
            }
            _ => runs.push((lang, c.to_string())),
        }
    }
    // Words in one script inside a run joined by "-" or "'" stay together,
    // and a run of only spaces carries nothing.
    runs.into_iter()
        .filter(|(_, s)| !s.trim().is_empty())
        .map(|(l, s)| (l.unwrap_or(default), s))
        .collect()
}

#[derive(Debug, Clone)]
pub struct Request {
    pub id: String,
    pub voice: String,
    pub rate: f32,
    pub pitch: f32,
    pub volume: f32,
    pub spell: bool,
    pub text: String,
}

fn parse_speak(rest: &str) -> Result<Request> {
    let (head, text) = rest.split_once('\t').ok_or_else(|| anyhow!("missing tab before text"))?;
    let f: Vec<&str> = head.split_whitespace().collect();
    if f.len() != 6 {
        bail!("expected 6 fields, got {}", f.len());
    }
    let num = |s: &str, lo: f32, hi: f32| -> Result<f32> {
        let v: f32 = s.parse().map_err(|_| anyhow!("bad number {s:?}"))?;
        Ok(v.clamp(lo, hi))
    };
    Ok(Request {
        id: f[0].to_string(),
        voice: f[1].to_string(),
        rate: num(f[2], 0.25, 4.0)?,
        pitch: num(f[3], 0.5, 2.0)?,
        volume: num(f[4], 0.0, 1.0)?,
        spell: f[5] == "1",
        text: text.to_string(),
    })
}

impl Server {
    /// `rate` fixes the output sample rate; without it, the first voice
    /// loaded sets it. Voices at other rates are resampled.
    pub fn new(root: &Path, rate: Option<u32>) -> Result<Server> {
        let available = discover(root);
        if available.is_empty() {
            bail!("no voices in {} (directories made by `ctts build`)", root.display());
        }
        Ok(Server { root: root.to_path_buf(), available, loaded: HashMap::new(), rate })
    }

    fn load(&mut self, id: &str) -> Result<&Loaded> {
        if !self.loaded.contains_key(id) {
            if !self.available.iter().any(|v| v.id == id) {
                bail!("no voice {id:?} installed");
            }
            let dir = self.root.join(id);
            let fe = Frontend::from_voice_dir(&dir)?;
            let voice = Voice::load(&dir.join("voice.bin"))?;
            self.rate.get_or_insert(voice.sample_rate);
            self.loaded.insert(id.to_string(), Loaded { fe, voice });
        }
        Ok(&self.loaded[id])
    }

    /// The voice for a language: of the family if it has one, else of the
    /// default family, else any of that language, else any at all.
    fn pick(&self, lang: Lang, family: &str) -> String {
        let a = &self.available;
        a.iter()
            .find(|v| v.lang == lang && v.family == family)
            .or_else(|| a.iter().find(|v| v.lang == lang && v.family == "default"))
            .or_else(|| a.iter().find(|v| v.lang == lang))
            .unwrap_or(&a[0])
            .id
            .clone()
    }

    pub fn synthesize(&mut self, req: &Request) -> Result<Vec<f32>> {
        let runs: Vec<(String, String)> = if let Some(rest) = req.voice.strip_prefix("auto:") {
            let (def, family) = rest.split_once(':').unwrap_or((rest, "default"));
            let def = Lang::parse(def).unwrap_or(Lang::En);
            split_scripts(&req.text, def).into_iter().map(|(l, s)| (self.pick(l, family), s)).collect()
        } else if self.available.iter().any(|v| v.id == req.voice) {
            vec![(req.voice.clone(), req.text.clone())]
        } else {
            // A language code names that language's default voice.
            vec![(self.pick(Lang::parse(&req.voice)?, "default"), req.text.clone())]
        };
        let mut out: Vec<f32> = Vec::new();
        let mut kinds: Vec<u8> = Vec::new();
        for (id, text) in runs {
            self.load(&id)?;
            let out_rate = self.rate.unwrap();
            let l = &self.loaded[&id];
            let syn = Synthesizer::new(&l.voice, &l.fe);
            let segs = if req.spell { l.fe.analyze_spelled(&text) } else { l.fe.analyze(&text) };
            let (wav, k, _) = syn.synthesize_kinds(&segs);
            let wav = dsp::resample(&wav, l.voice.sample_rate, out_rate);
            let k = stretch_kinds(&k, wav.len());
            let skip = wav.len() - trim_leading(&wav, out_rate).len();
            out.extend_from_slice(&wav[skip..]);
            kinds.extend_from_slice(&k[skip..]);
        }
        let sr = self.rate.unwrap_or(16000);
        // Pitch by resampling, then tempo by WSOLA, which also undoes the
        // duration change the resampling made.
        if (req.pitch - 1.0).abs() > 0.01 {
            out = dsp::resample(&out, (req.pitch * 10000.0) as u32, 10000);
            kinds = stretch_kinds(&kinds, out.len());
        }
        // A single character (navigating by letter, or spelling) or a very
        // short word alone is sped up much less than speech: at 3.5x a letter
        // name is squeezed into a 150 ms croak, "the" into 60 ms. sqrt: 3.5x
        // becomes 1.9x.
        let t = req.text.trim();
        let single = req.spell || (!t.contains(char::is_whitespace) && t.chars().count() <= 4);
        let rate = if single && req.rate > 1.0 { req.rate.sqrt() } else { req.rate };
        out = dsp::speed_by_kind(&out, &kinds, rate / req.pitch, sr);
        let peak = out.iter().fold(0f32, |m, x| m.max(x.abs()));
        if peak > 0.97 {
            out.iter_mut().for_each(|x| *x *= 0.97 / peak);
        }
        for x in out.iter_mut() {
            *x *= req.volume;
        }
        Ok(out)
    }

    /// Serve requests from `input` until QUIT or end of input.
    pub fn run(&mut self, input: impl BufRead, mut output: impl Write) -> Result<()> {
        let ids: Vec<&str> = self.available.iter().map(|v| v.id.as_str()).collect();
        writeln!(output, "READY {}", ids.join(","))?;
        output.flush()?;
        for line in input.lines() {
            let line = line?;
            let line = line.trim_end_matches('\r');
            let (cmd, rest) = line.split_once(' ').unwrap_or((line, ""));
            match cmd {
                "QUIT" => break,
                "" => continue,
                "LOAD" => match self.load(rest.trim()).map(|v| v.voice.sample_rate) {
                    Ok(_) => writeln!(output, "LOADED {} {}", rest.trim(), self.rate.unwrap_or(16000))?,
                    Err(e) => writeln!(output, "ERROR - {}", one_line(&e.to_string()))?,
                },
                "SPEAK" => {
                    let req = match parse_speak(rest) {
                        Ok(r) => r,
                        Err(e) => {
                            let id = rest.split_whitespace().next().unwrap_or("-");
                            writeln!(output, "ERROR {id} {}", one_line(&e.to_string()))?;
                            output.flush()?;
                            continue;
                        }
                    };
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.synthesize(&req)));
                    match result {
                        Ok(Ok(wav)) => {
                            let mut bytes = Vec::with_capacity(wav.len() * 2);
                            for s in wav {
                                bytes.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
                            }
                            writeln!(output, "AUDIO {} {}", req.id, bytes.len())?;
                            output.write_all(&bytes)?;
                            writeln!(output, "DONE {}", req.id)?;
                        }
                        Ok(Err(e)) => writeln!(output, "ERROR {} {}", req.id, one_line(&e.to_string()))?,
                        Err(_) => writeln!(output, "ERROR {} synthesis failed", req.id)?,
                    }
                }
                other => writeln!(output, "ERROR - unknown command {}", one_line(other))?,
            }
            output.flush()?;
        }
        Ok(())
    }
}

fn one_line(s: &str) -> String {
    s.replace(['\n', '\r'], " ")
}

/// Drop leading silence, keeping 5 ms before the first sound.
/// The kinds of sound of a signal resampled to `len` samples.
fn stretch_kinds(k: &[u8], len: usize) -> Vec<u8> {
    if k.is_empty() {
        return vec![dsp::VOWEL; len];
    }
    (0..len).map(|i| k[(i as u64 * k.len() as u64 / len.max(1) as u64) as usize]).collect()
}

fn trim_leading(x: &[f32], rate: u32) -> &[f32] {
    let first = x.iter().position(|s| s.abs() > 0.008).unwrap_or(x.len());
    &x[first.saturating_sub(rate as usize / 200)..]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_by_script() {
        let r = split_scripts("Открой README.md, пожалуйста: 3 файла", Lang::Ru);
        assert_eq!(
            r,
            vec![
                (Lang::Ru, "Открой ".to_string()),
                (Lang::En, "README.md, ".to_string()),
                (Lang::Ru, "пожалуйста: 3 файла".to_string()),
            ]
        );
        assert_eq!(split_scripts("42", Lang::Ru), vec![(Lang::Ru, "42".to_string())]);
    }

    #[test]
    fn parses_requests() {
        let r = parse_speak("7 auto:en 1.5 1.0 0.8 0\tHello\tthere").unwrap();
        assert_eq!(r.id, "7");
        assert_eq!(r.voice, "auto:en");
        assert_eq!(r.rate, 1.5);
        assert_eq!(r.text, "Hello\tthere");
        assert!(parse_speak("7 en 1 1 1\tx").is_err());
    }
}
