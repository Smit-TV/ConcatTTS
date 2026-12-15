//! Language dispatch for the text front ends.

use crate::{en::English, ru::Russian, text::Seg};
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, clap::ValueEnum)]
pub enum Lang {
    En,
    Ru,
}

impl Lang {
    /// File name of the lexicon inside a voice directory.
    pub fn lexicon_name(self) -> &'static str {
        match self {
            Lang::En => "cmudict.dict",
            Lang::Ru => "msu_ru_nsh_dict.scm",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Ru => "ru",
        }
    }

    pub fn parse(s: &str) -> Result<Lang> {
        match s.trim() {
            "en" => Ok(Lang::En),
            "ru" => Ok(Lang::Ru),
            o => bail!("unknown language {o:?}"),
        }
    }
}

pub enum Frontend {
    En(English),
    Ru(Russian),
}

impl Frontend {
    pub fn load(lang: Lang, lexicon: &Path) -> Result<Frontend> {
        Ok(match lang {
            Lang::En => Frontend::En(English::load(lexicon)?),
            Lang::Ru => Frontend::Ru(Russian::load(lexicon)?),
        })
    }

    /// Load the front end stored in a voice directory.
    pub fn from_voice_dir(dir: &Path) -> Result<Frontend> {
        let lang = Lang::parse(&std::fs::read_to_string(dir.join("lang"))?)?;
        let lex: PathBuf = dir.join(lang.lexicon_name());
        Frontend::load(lang, &lex)
    }

    pub fn lang(&self) -> Lang {
        match self {
            Frontend::En(_) => Lang::En,
            Frontend::Ru(_) => Lang::Ru,
        }
    }

    pub fn analyze(&self, text: &str) -> Vec<Seg> {
        // A single letter on its own, as a screen reader sends when moving by
        // character, is read by its name ("a" is "ey", "в" is "вэ").
        let t = text.trim();
        let mut cs = t.chars();
        if let (Some(c), None) = (cs.next(), cs.next()) {
            if c.is_alphabetic() {
                return self.analyze_spelled(t);
            }
        }
        self.analyze_words(text)
    }

    /// Like `analyze`, but a lone letter stays a word ("в" is the preposition):
    /// for looking at the words of a sentence one at a time.
    pub fn analyze_words(&self, text: &str) -> Vec<Seg> {
        match self {
            Frontend::En(e) => e.analyze(text),
            Frontend::Ru(r) => r.analyze(text),
        }
    }

    pub fn analyze_spelled(&self, text: &str) -> Vec<Seg> {
        match self {
            Frontend::En(e) => e.analyze_spelled(text),
            Frontend::Ru(r) => r.analyze_spelled(text),
        }
    }

    /// Alternative pronunciations of one word (English dictionary variants;
    /// none for Russian).
    pub fn alternates(&self, word: &str) -> Vec<Vec<String>> {
        match self {
            Frontend::En(e) => e.alternates(word),
            Frontend::Ru(_) => Vec::new(),
        }
    }

    pub fn is_vowel(&self, p: &str) -> bool {
        match self {
            Frontend::En(_) => crate::en::is_vowel(p),
            Frontend::Ru(_) => crate::ru::is_vowel(p),
        }
    }

    /// Coarse class of a phone for context matching: 0 pause, 1 vowel, and
    /// for consonants 10 + place (0 labial, 1 coronal, 2 dorsal, 3 palatal,
    /// 4 glottal), plus 10 more when palatalised (Russian soft consonants).
    pub fn class(&self, p: &str) -> u8 {
        if p == "pau" {
            return 0;
        }
        if self.is_vowel(p) {
            return 1;
        }
        let ru = matches!(self, Frontend::Ru(_));
        let b = p.as_bytes();
        let soft = ru && ((b.len() == 2 && b[0] == b[1]) || matches!(p, "ch" | "sch" | "j"));
        let base = if ru && b.len() == 2 && b[0] == b[1] { &p[..1] } else { p };
        let place = match base {
            "p" | "b" | "m" | "f" | "v" | "w" => 0,
            "k" | "g" | "ng" => 2,
            "h" if ru => 2,
            "y" | "j" => 3,
            "hh" => 4,
            _ => 1,
        };
        10 + place + if soft { 10 } else { 0 }
    }

    /// Phones whose identity already encodes stress (Russian stressed vowels).
    pub fn inherent_stress(&self, p: &str) -> bool {
        matches!(self, Frontend::Ru(_)) && matches!(p, "aa" | "ee" | "ii" | "oo" | "uu" | "yy")
    }

    /// Fallback phones to try when the voice has no unit for `p`.
    pub fn substitutes(&self, p: &str) -> &'static [&'static str] {
        match self {
            Frontend::En(_) => match p {
                "ax" => &["ah", "ih"],
                "ah" => &["ax"],
                "zh" => &["sh", "jh"],
                "oy" => &["ao"],
                "uh" => &["uw", "ax"],
                "er" => &["r"],
                _ => &[],
            },
            Frontend::Ru(_) => match p {
                "ur" => &["u"],
                "ae" => &["i", "e"],
                "ay" => &["a"],
                "hh" => &["h"],
                "ff" => &["f"],
                "gg" => &["g"],
                "kk" => &["k"],
                "zz" => &["z"],
                "sch" => &["sh"],
                "yy" => &["y"],
                "y" => &["i"],
                "ee" => &["e"],
                _ => &[],
            },
        }
    }
}
