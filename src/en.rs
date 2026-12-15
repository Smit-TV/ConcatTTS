//! English front end: text normalization, CMUdict lookup and a rule-based
//! fallback for out-of-vocabulary words. Output phones use the CMU ARCTIC
//! (Festival "radio") phone set, which is CMUdict's set plus `ax`.

use crate::lts::RuleSet;
use crate::text::{self, Pron, Seg, Token};
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::path::Path;

pub struct English {
    lex: HashMap<String, Pron>,
    /// Alternative pronunciations (CMUdict `word(2)` ...), for the aligner.
    alts: HashMap<String, Vec<Pron>>,
    lts: RuleSet,
}

const VOWELS: &[&str] = &[
    "aa", "ae", "ah", "ao", "aw", "ax", "ay", "eh", "er", "ey", "ih", "iy", "ow", "oy", "uh", "uw",
];

pub fn is_vowel(p: &str) -> bool {
    VOWELS.contains(&p)
}

/// Convert one CMUdict phone ("AH0") to an ARCTIC phone and stress flag.
fn map_cmu(p: &str) -> (String, bool) {
    let (base, digit) = match p.chars().last() {
        Some(d @ '0'..='2') => (&p[..p.len() - 1], Some(d)),
        _ => (p, None),
    };
    let base = base.to_ascii_lowercase();
    let stressed = matches!(digit, Some('1') | Some('2'));
    let base = if base == "ah" && digit == Some('0') { "ax".to_string() } else { base };
    (base, stressed)
}

fn pron_from_cmu(phones: &[&str]) -> Pron {
    let mut pr = Pron::default();
    for p in phones {
        let (ph, st) = map_cmu(p);
        pr.phones.push(ph);
        pr.stress.push(st);
    }
    pr
}

const LETTER_NAMES: &[(char, &str)] = &[
    ('a', "EY1"),
    ('b', "B IY1"),
    ('c', "S IY1"),
    ('d', "D IY1"),
    ('e', "IY1"),
    ('f', "EH1 F"),
    ('g', "JH IY1"),
    ('h', "EY1 CH"),
    ('i', "AY1"),
    ('j', "JH EY1"),
    ('k', "K EY1"),
    ('l', "EH1 L"),
    ('m', "EH1 M"),
    ('n', "EH1 N"),
    ('o', "OW1"),
    ('p', "P IY1"),
    ('q', "K Y UW1"),
    ('r', "AA1 R"),
    ('s', "EH1 S"),
    ('t', "T IY1"),
    ('u', "Y UW1"),
    ('v', "V IY1"),
    ('w', "D AH1 B AH0 L Y UW0"),
    ('x', "EH1 K S"),
    ('y', "W AY1"),
    ('z', "Z IY1"),
];

/// Letter-to-sound rules for words missing from the dictionary.
const EN_RULES: &str = r#"
@SET V = a e i o u y
@SET C = b c d f g h j k l m n p q r s t v w x z
@SET FRONT = e i y
@SET VL = p k f x
@SET VD = b d g l m n r v w
@SET SIB = s z x

;; common suffixes
[ a t i v e ] # = ax t ih v
[ i v e ] # = ih v
[ a b l e ] # = ax b ax l
[ i b l e ] # = ax b ax l
[ m e n t ] # = m ax n t
[ n e s s ] # = n ax s
[ l e s s ] # = l ax s
[ f u l ] # = f ax l
[ o u s ] # = ax s
[ i t y ] # = ax t iy
[ i z e ] # = ay z
[ i c ] # = ih k
[ e r ] # = er
[ l y ] # = l iy

;; a
[ a i r ] = eh r
[ a i ] = ey
[ a y ] = ey
[ a u ] = ao
[ a w ] = ao
[ a l l ] = ao l
[ a l k ] = ao k
[ a r e ] # = eh r
[ a r ] = aa r
[ a ] C e # = ey
[ a ] C i n g # = ey
[ a ] C i o n = ey
# [ a ] # = ax
[ a ] # = ax
[ a ] = ae

;; b c d
[ b b ] = b
[ m b ] # = m
[ b ] = b
[ c h ] = ch
[ c k ] = k
[ c c ] FRONT = k s
[ c ] FRONT = s
[ c ] = k
[ d d ] = d
[ d g e ] = jh
[ d ] = d

;; e
# C * [ e ] # = iy
[ e ] # =
t [ e d ] # = ih d
d [ e d ] # = ih d
VL [ e d ] # = t
s [ e d ] # = t
c h [ e d ] # = t
s h [ e d ] # = t
[ e d ] # = d
SIB [ e s ] # = ih z
h [ e s ] # = ih z
c [ e s ] # = ih z
g [ e s ] # = ih z
VL [ e s ] # = s
t [ e s ] # = s
[ e s ] # = z
[ e e ] = iy
[ e a r ] = ih r
[ e a ] = iy
[ e w ] = uw
[ e y ] = ey
[ e i ] = ey
[ e r ] = er
[ e ] C e # = iy
[ e ] = eh

;; f g h
[ f f ] = f
[ f ] = f
[ g h ] # =
[ g h t ] = t
[ g g ] = g
[ g ] e # = jh
[ g ] FRONT = jh
[ g ] = g
V [ h ] # =
[ h ] = hh

;; i
[ i g h ] = ay
[ i r ] = er
[ i e ] # = ay
[ i e ] = iy
[ i n d ] = ay n d
[ i l d ] = ay l d
[ i ] C e # = ay
[ i ] C i n g # = ay
# C * [ i ] # = ay
[ i ] = ih

;; j k l m n
[ j ] = jh
# [ k ] n =
[ k ] = k
C [ l e ] # = ax l
[ l l ] = l
[ l ] = l
[ m m ] = m
[ m ] = m
[ n n ] = n
[ n g ] = ng
[ n ] k = ng
[ n ] = n

;; o
[ o o r ] = ao r
[ o o ] = uw
[ o a ] = ow
[ o u g h t ] = ao t
[ o u ] = aw
[ o w ] # = ow
[ o w ] = aw
[ o i ] = oy
[ o y ] = oy
[ o r ] = ao r
[ o l d ] = ow l d
[ o ] C e # = ow
[ o ] # = ow
[ o ] = aa

;; p q r s t
[ p h ] = f
[ p p ] = p
[ p ] = p
[ q u ] = k w
[ q ] = k
[ r r ] = r
[ r ] = r
[ s s i o n ] = sh ax n
[ s i o n ] = zh ax n
[ s h ] = sh
[ s s ] = s
V [ s ] V = z
VD [ s ] # = z
[ s ] = s
[ t i o n ] = sh ax n
[ t i a l ] = sh ax l
[ t u r e ] = ch er
[ t c h ] = ch
[ t h ] = th
[ t t ] = t
[ t ] = t

;; u
[ u r ] = er
[ u e ] # = uw
[ u ] C e # = uw
# [ u n ] = ah n
[ u ] = ah

;; v w x y z
[ v ] = v
[ w h ] = w
# [ w r ] = r
[ w ] = w
# [ x ] = z
[ x ] = k s
# [ y ] = y
[ y ] V = y
[ y ] # = iy
[ y ] = ih
[ z z ] = z
[ z ] = z
"#;

const ONES: [&str; 20] = [
    "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
    "eleven", "twelve", "thirteen", "fourteen", "fifteen", "sixteen", "seventeen", "eighteen",
    "nineteen",
];
const TENS: [&str; 10] = [
    "", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
];

fn below_thousand(n: u64, out: &mut Vec<String>) {
    let h = n / 100;
    let r = n % 100;
    if h > 0 {
        out.push(ONES[h as usize].into());
        out.push("hundred".into());
    }
    if r > 0 {
        if r < 20 {
            out.push(ONES[r as usize].into());
        } else {
            out.push(TENS[(r / 10) as usize].into());
            if r % 10 > 0 {
                out.push(ONES[(r % 10) as usize].into());
            }
        }
    }
}

pub fn cardinal(n: u64) -> Vec<String> {
    if n == 0 {
        return vec!["zero".into()];
    }
    let mut out = Vec::new();
    let scales = [
        (1_000_000_000_000u64, "trillion"),
        (1_000_000_000, "billion"),
        (1_000_000, "million"),
        (1_000, "thousand"),
    ];
    let mut rest = n;
    for (v, name) in scales {
        if rest >= v {
            below_thousand(rest / v, &mut out);
            out.push(name.into());
            rest %= v;
        }
    }
    below_thousand(rest, &mut out);
    out
}

fn year(n: u64) -> Vec<String> {
    let hi = n / 100;
    let lo = n % 100;
    let mut out = Vec::new();
    below_thousand(hi, &mut out);
    if lo == 0 {
        out.push("hundred".into());
    } else if lo < 10 {
        out.push("oh".into());
        below_thousand(lo, &mut out);
    } else {
        below_thousand(lo, &mut out);
    }
    out
}

fn ordinalize(mut words: Vec<String>) -> Vec<String> {
    if let Some(last) = words.pop() {
        let o = match last.as_str() {
            "one" => "first".to_string(),
            "two" => "second".into(),
            "three" => "third".into(),
            "five" => "fifth".into(),
            "eight" => "eighth".into(),
            "nine" => "ninth".into(),
            "twelve" => "twelfth".into(),
            w if w.ends_with('y') => format!("{}ieth", &w[..w.len() - 1]),
            w => format!("{w}th"),
        };
        words.push(o);
    }
    words
}

fn digits(s: &str) -> Vec<String> {
    s.chars()
        .filter_map(|c| c.to_digit(10))
        .map(|d| ONES[d as usize].to_string())
        .collect()
}

/// Read a number token. Commas between groups of three are thousands
/// separators; a dot introduces decimals.
fn number_words(s: &str, as_year_ok: bool) -> Vec<String> {
    let s = if s.contains(',') && s.split(',').skip(1).all(|g| g.len() == 3) {
        s.replace(',', "")
    } else {
        s.replace(',', ".")
    };
    let (int, frac) = match s.split_once('.') {
        Some((a, b)) => (a.to_string(), Some(b.to_string())),
        None => (s.clone(), None),
    };
    let mut out = Vec::new();
    if int.len() > 15 {
        out.extend(digits(&int));
    } else {
        let n: u64 = int.parse().unwrap_or(0);
        if as_year_ok && frac.is_none() && int.len() == 4 && !int.starts_with('0') {
            if (1100..2000).contains(&n) || (2010..2100).contains(&n) {
                return year(n);
            }
        }
        if int.len() > 1 && int.starts_with('0') {
            out.extend(digits(&int));
        } else {
            out.extend(cardinal(n));
        }
    }
    if let Some(f) = frac {
        out.push("point".into());
        out.extend(digits(&f));
    }
    out
}

fn abbreviation(w: &str) -> Option<&'static [&'static str]> {
    Some(match w {
        "mr" => &["mister"],
        "mrs" => &["missus"],
        "ms" => &["miz"],
        "dr" => &["doctor"],
        "prof" => &["professor"],
        "st" => &["saint"],
        "jr" => &["junior"],
        "sr" => &["senior"],
        "vs" => &["versus"],
        "etc" => &["et", "cetera"],
        "approx" => &["approximately"],
        "dept" => &["department"],
        "no" => return None,
        _ => return None,
    })
}

/// Give a pronunciation with no stressed vowel a stress on its first vowel
/// (a reduced "ax" becomes a full "ah").
fn stress_if_unstressed(p: &mut Pron) {
    if p.phones.iter().zip(&p.stress).any(|(ph, &s)| s && is_vowel(ph)) {
        return;
    }
    if let Some(i) = p.phones.iter().position(|ph| is_vowel(ph)) {
        p.stress[i] = true;
        if p.phones[i] == "ax" {
            p.phones[i] = "ah".to_string();
        }
    }
}

/// Whether a short word reads as one English syllable: consonants that can
/// start a syllable, vowels, then consonants that can end one ("tik", "ost"),
/// unlike "ocr" or "tsk".
fn pronounceable(w: &str) -> bool {
    const ONSETS: &[&str] = &["bl", "br", "ch", "cl", "cr", "dr", "fl", "fr", "gl", "gr", "kn", "ph", "pl", "pr", "sc", "sh", "sk", "sl", "sm", "sn", "sp", "st", "sw", "th", "tr", "tw", "wh", "wr"];
    const CODAS: &[&str] = &["ch", "ck", "ct", "ft", "ld", "lf", "lk", "lm", "lp", "lt", "mp", "nd", "ng", "nk", "nt", "pt", "rb", "rd", "rk", "rm", "rn", "rt", "sh", "sk", "sp", "ss", "st", "th", "ll", "ff", "zz", "xt"];
    let vowel = |c: char| "aeiouy".contains(c);
    let Some(first) = w.find(vowel) else { return false };
    let last = w.rfind(vowel).unwrap();
    let (onset, coda) = (&w[..first], &w[last + 1..]);
    let ok = |part: &str, legal: &[&str]| part.len() <= 1 || legal.contains(&part);
    ok(onset, ONSETS) && ok(coda, CODAS) && !w[first..=last].chars().any(|c| !vowel(c))
}

/// Split a word at changes of case: before an uppercase letter that follows a
/// lowercase one ("chatGPT"), and before the last capital of a run of capitals
/// that a lowercase letter follows ("XMLHttp" → "XML", "Http"). A word in one
/// case, or capitalized only at the start, stays whole.
fn camel_parts(w: &str) -> Vec<String> {
    let c: Vec<char> = w.chars().collect();
    let mut parts = vec![];
    let mut start = 0;
    for i in 1..c.len() {
        let lower_to_upper = c[i - 1].is_lowercase() && c[i].is_uppercase();
        let run_end = c[i - 1].is_uppercase() && c[i].is_uppercase() && c.get(i + 1).is_some_and(|n| n.is_lowercase());
        if lower_to_upper || run_end {
            parts.push(c[start..i].iter().collect());
            start = i;
        }
    }
    parts.push(c[start..].iter().collect());
    parts
}

fn translit_cyrillic(w: &str) -> String {
    let mut s = String::new();
    for c in w.chars() {
        let t = match c {
            'а' => "a", 'б' => "b", 'в' => "v", 'г' => "g", 'д' => "d", 'е' => "e", 'ё' => "yo",
            'ж' => "zh", 'з' => "z", 'и' => "i", 'й' => "y", 'к' => "k", 'л' => "l", 'м' => "m",
            'н' => "n", 'о' => "o", 'п' => "p", 'р' => "r", 'с' => "s", 'т' => "t", 'у' => "u",
            'ф' => "f", 'х' => "kh", 'ц' => "ts", 'ч' => "ch", 'ш' => "sh", 'щ' => "shch",
            'ы' => "y", 'э' => "e", 'ю' => "yu", 'я' => "ya", 'ъ' | 'ь' | '+' => "",
            c if c.is_ascii() => {
                s.push(c);
                continue;
            }
            _ => "",
        };
        s.push_str(t);
    }
    s
}

/// Prefixes that make new words from known ones, with their pronunciation.
const PREFIXES: &[(&str, &str)] = &[
    ("counter", "k aw n t er"), ("crypto", "k r ih p t ow"), ("micro", "m ay k r ow"), ("multi", "m ah l t iy"),
    ("cyber", "s ay b er"), ("hyper", "h ay p er"), ("super", "s uw p er"), ("inter", "ih n t er"),
    ("under", "ah n d er"), ("over", "ow v er"), ("anti", "ae n t iy"), ("auto", "ao t ow"), ("mega", "m eh g ax"),
    ("tele", "t eh l ax"), ("semi", "s eh m iy"), ("mis", "m ih s"), ("dis", "d ih s"), ("non", "n aa n"),
    ("pre", "p r iy"), ("sub", "s ah b"), ("out", "aw t"), ("un", "ah n"), ("re", "r iy"), ("de", "d iy"),
];

/// Words that are normally unstressed in running speech.
/// Corrections to CMUdict, applied over it: entries that are wrong for
/// present-day American speech (CMUdict has "you-tyube").
const LEX_FIXES: &[(&str, &str)] = &[
    ("youtube", "Y UW1 T UW2 B"),
    ("youtube's", "Y UW1 T UW2 B Z"),
    ("youtuber", "Y UW1 T UW2 B ER0"),
    ("youtubers", "Y UW1 T UW2 B ER0 Z"),
    // CMUdict has "wuts-ahp"; and Linda sends "WhatsApp" as "Whats App",
    // where CMUdict's "whats" is unstressed.
    ("whatsapp", "W AA1 T S AE2 P"),
    ("whats", "W AA1 T S"),
    // The letter H spelled as said (a letter recording).
    ("aitch", "EY1 CH"),
];

const FUNCTION_WORDS: &[&str] = &[
    "a", "an", "the", "and", "or", "but", "nor", "of", "to", "in", "on", "at", "for", "with", "from", "by", "as",
    "into", "onto", "upon", "than", "if", "is", "are", "was", "were", "be", "been", "am", "has", "have", "had",
    "do", "does", "did", "can", "could", "will", "would", "shall", "should", "may", "might", "must", "i", "you",
    "he", "she", "it", "we", "they", "me", "him", "her", "us", "them", "my", "your", "his", "its", "our",
    "their", "that", "some", "there", "so", "just", "who", "which", "what", "when", "were", "where", "how",
    "i'm", "it's", "you're", "we're", "they're", "i've", "don't", "can't",
];

impl English {
    /// Load CMUdict (`word PH1 PH2 ...`, alternates marked `word(2)`).
    pub fn load(lexicon: &Path) -> Result<English> {
        let src = std::fs::read_to_string(lexicon)
            .with_context(|| format!("reading lexicon {}", lexicon.display()))?;
        let mut lex = HashMap::new();
        let mut alts: HashMap<String, Vec<Pron>> = HashMap::new();
        for line in src.lines() {
            let line = line.split('#').next().unwrap().trim();
            if line.is_empty() || line.starts_with(";;;") {
                continue;
            }
            let mut it = line.split_whitespace();
            let Some(word) = it.next() else { continue };
            let phones: Vec<&str> = it.collect();
            if let Some((base, _)) = word.split_once('(') {
                // Synthesis uses the first (most common) pronunciation only.
                alts.entry(base.to_lowercase()).or_default().push(pron_from_cmu(&phones));
                continue;
            }
            lex.entry(word.to_lowercase()).or_insert_with(|| pron_from_cmu(&phones));
        }
        for (w, p) in LEX_FIXES {
            lex.insert(w.to_string(), pron_from_cmu(&p.split(' ').collect::<Vec<_>>()));
        }
        let lts = RuleSet::parse(EN_RULES).map_err(anyhow::Error::msg)?;
        Ok(English { lex, alts, lts })
    }

    /// Alternative pronunciations of a dictionary word, besides the one
    /// `word` gives.
    pub fn alternates(&self, w: &str) -> Vec<Vec<String>> {
        self.alts.get(&w.to_lowercase()).map(|v| v.iter().map(|p| p.phones.clone()).collect()).unwrap_or_default()
    }

    fn spell(&self, w: &str) -> Vec<Pron> {
        w.chars()
            .filter_map(|c| {
                let c = c.to_ascii_lowercase();
                LETTER_NAMES.iter().find(|(l, _)| *l == c).map(|(_, p)| {
                    let v: Vec<&str> = p.split_whitespace().collect();
                    pron_from_cmu(&v)
                })
            })
            .collect()
    }

    fn rules(&self, w: &str) -> Pron {
        let phones = self.lts.apply(w);
        let mut stress = vec![false; phones.len()];
        if let Some(i) = phones.iter().position(|p| is_vowel(p)) {
            stress[i] = true;
        }
        Pron { phones, stress }
    }

    /// Pronounce one plain word (may return several for spelled acronyms).
    pub fn word(&self, raw: &str) -> Vec<Pron> {
        self.word_opts(raw, true)
    }

    /// `spell_short`: spell an unknown word of up to three letters ("Ocr").
    /// Off for the pieces of a mixed-case word, which are syllables of a name
    /// ("TikTok" → "Tik" "Tok"), unless the piece is in capitals ("GPT").
    fn word_opts(&self, raw: &str, spell_short: bool) -> Vec<Pron> {
        let raw = if raw.chars().any(|c| !c.is_ascii()) { translit_cyrillic(&raw.to_lowercase()) } else { raw.to_string() };
        if raw.is_empty() {
            return vec![];
        }
        let lower = raw.to_lowercase();
        let all_caps = raw.len() > 1 && raw.chars().all(|c| c.is_ascii_uppercase());
        let has_vowel = lower.chars().any(|c| "aeiouy".contains(c));
        if let Some(p) = self.lex.get(&lower) {
            if !(all_caps && raw.len() <= 4 && !has_vowel) {
                let mut p = p.clone();
                if FUNCTION_WORDS.contains(&lower.as_str()) {
                    // Spoken unstressed and often reduced; the dictionary
                    // still marks their vowel stressed.
                    p.stress.iter_mut().for_each(|s| *s = false);
                }
                return vec![p];
            }
        }
        if (all_caps && raw.len() <= 5) || !has_vowel {
            return self.spell(&raw);
        }
        if lower.contains('-') {
            return lower.split('-').flat_map(|p| self.word(p)).collect();
        }
        if let Some(base) = lower.strip_suffix("'s") {
            if let Some(p) = self.lex.get(base) {
                let mut p = p.clone();
                let last = p.phones.last().cloned().unwrap_or_default();
                let suffix: &[&str] = match last.as_str() {
                    "s" | "z" | "sh" | "zh" | "ch" | "jh" => &["ih", "z"],
                    "p" | "t" | "k" | "f" | "th" => &["s"],
                    _ => &["z"],
                };
                for s in suffix {
                    p.phones.push(s.to_string());
                    p.stress.push(false);
                }
                return vec![p];
            }
        }
        // An unknown word in mixed case is several words run together:
        // "ChatGPT" → "Chat" "GPT", "iPhone" → "i" "Phone", "XMLHttp" → "XML" "Http".
        let parts = camel_parts(&raw);
        if parts.len() > 1 {
            return parts.iter().flat_map(|p| self.word_opts(p, false)).collect();
        }
        let plain = lower.replace('\'', "");
        // A short word in no dictionary that cannot be said as an English
        // syllable is an abbreviation ("Ocr"): spell it. One that can ("Tik",
        // "Tok": Linda splits "TikTok" before it reaches us) is read.
        if spell_short && plain.chars().count() <= 3 && !pronounceable(&plain) {
            return self.spell(&plain);
        }
        if let Some(p) = self.decompose(&plain, 0) {
            return vec![p];
        }
        vec![self.rules(&plain)]
    }

    /// Pronounce an unknown word from known parts: an unstressed prefix plus a
    /// word (re+booting), two words (window+sill), or a word plus plural -s.
    fn decompose(&self, w: &str, depth: u8) -> Option<Pron> {
        if depth > 2 || !w.is_ascii() {
            return None;
        }
        let known = |part: &str| -> Option<Pron> {
            self.lex.get(part).cloned().or_else(|| self.decompose(part, depth + 1))
        };
        let join = |a: Pron, b: Pron| -> Pron {
            let mut p = a;
            p.phones.extend(b.phones);
            p.stress.extend(b.stress);
            p
        };
        // Plural or third person -s.
        if let Some(stem) = w.strip_suffix('s').filter(|s| s.len() >= 3 && !s.ends_with('s')) {
            if let Some(mut p) = self.lex.get(stem).cloned() {
                let last = p.phones.last().cloned().unwrap_or_default();
                let suffix: &[&str] = match last.as_str() {
                    "s" | "z" | "sh" | "zh" | "ch" | "jh" => &["ih", "z"],
                    "p" | "t" | "k" | "f" | "th" => &["s"],
                    _ => &["z"],
                };
                for x in suffix {
                    p.phones.push(x.to_string());
                    p.stress.push(false);
                }
                return Some(p);
            }
        }
        for (prefix, phones) in PREFIXES {
            if let Some(rest) = w.strip_prefix(prefix).filter(|r| r.len() >= 4) {
                if let Some(p) = known(rest) {
                    let ph: Vec<String> = phones.split_whitespace().map(str::to_string).collect();
                    let n = ph.len();
                    return Some(join(Pron { phones: ph, stress: vec![false; n] }, p));
                }
            }
        }
        // Compound: two known parts, the most even split winning (window+sill,
        // not windows+ill); ties go to the longer first part.
        let mut best: Option<(usize, Pron)> = None;
        for i in (3..=w.len().saturating_sub(3)).rev() {
            let even = i.min(w.len() - i);
            if best.as_ref().is_some_and(|(e, _)| *e >= even) {
                continue;
            }
            if let Some(a) = self.lex.get(&w[..i]) {
                if let Some(b) = known(&w[i..]) {
                    best = Some((even, join(a.clone(), b)));
                }
            }
        }
        best.map(|(_, p)| p)
    }

    /// Expand a token (and maybe its neighbours) into plain words.
    fn expand(&self, toks: &[Token], i: usize) -> (Vec<String>, usize) {
        let next = toks.get(i + 1);
        match &toks[i] {
            Token::Word(w) => {
                let lw = w.to_lowercase();
                if let Some(exp) = abbreviation(&lw) {
                    // "Dr." — swallow the dot that the tokenizer read as a sentence end.
                    let used = if matches!(next, Some(Token::Break(true))) { 2 } else { 1 };
                    return (exp.iter().map(|s| s.to_string()).collect(), used);
                }
                (vec![w.clone()], 1)
            }
            Token::Number(n) => {
                if let Some(Token::Word(suf)) = next {
                    let s = suf.to_lowercase();
                    if matches!(s.as_str(), "st" | "nd" | "rd" | "th") && !n.contains(['.', ',']) {
                        let v: u64 = n.parse().unwrap_or(0);
                        return (ordinalize(cardinal(v)), 2);
                    }
                    if s == "s" && n.len() == 4 {
                        // 1990s
                        let mut w = number_words(n, true);
                        if let Some(l) = w.pop() {
                            let l = if let Some(b) = l.strip_suffix('y') { format!("{b}ies") } else { format!("{l}s") };
                            w.push(l);
                        }
                        return (w, 2);
                    }
                }
                let mut w = number_words(n, true);
                if matches!(next, Some(Token::Symbol('%'))) {
                    w.push("percent".into());
                    return (w, 2);
                }
                (w, 1)
            }
            Token::Symbol(c) => {
                match c {
                    '$' | '€' | '£' => {
                        if let Some(Token::Number(n)) = next {
                            let unit = match c {
                                '$' => ("dollar", "dollars"),
                                '€' => ("euro", "euros"),
                                _ => ("pound", "pounds"),
                            };
                            let (int, frac) = n.split_once('.').unwrap_or((n, ""));
                            let mut w = number_words(int, false);
                            w.push(if int == "1" { unit.0 } else { unit.1 }.into());
                            if !frac.is_empty() && frac.len() <= 2 {
                                let cents: u64 = format!("{frac:0<2}").parse().unwrap_or(0);
                                if cents > 0 {
                                    w.push("and".into());
                                    w.extend(cardinal(cents));
                                    w.push(if cents == 1 { "cent" } else { "cents" }.into());
                                }
                            }
                            return (w, 2);
                        }
                        (vec![], 1)
                    }
                    '-' => (vec!["minus".into()], 1),
                    '+' => (vec!["plus".into()], 1),
                    '=' => (vec!["equals".into()], 1),
                    '&' => (vec!["and".into()], 1),
                    '@' => (vec!["at".into()], 1),
                    '%' => (vec!["percent".into()], 1),
                    '#' => (vec!["number".into()], 1),
                    _ => (vec![], 1),
                }
            }
            Token::Break(_) => (vec![], 1),
        }
    }

    /// Read text letter by letter (screen reader character mode). Letters
    /// get their names; anything else is read as ordinary text.
    pub fn analyze_spelled(&self, input: &str) -> Vec<Seg> {
        let mut prons = Vec::new();
        let mut rest = String::new();
        let flush = |rest: &mut String, prons: &mut Vec<Pron>| {
            if !rest.trim().is_empty() {
                for seg in self.analyze(rest).split(|s| s.is_pau()) {
                    let mut p = Pron::default();
                    for s in seg {
                        p.phones.push(s.phone.clone());
                        p.stress.push(s.stressed);
                    }
                    prons.push(p);
                }
            }
            rest.clear();
        };
        for c in input.chars() {
            if c.is_ascii_alphabetic() {
                flush(&mut rest, &mut prons);
                prons.extend(self.spell(&c.to_string()));
            } else if c.is_alphabetic() {
                flush(&mut rest, &mut prons);
                prons.extend(self.word(&c.to_string()));
            } else {
                rest.push(c);
            }
        }
        flush(&mut rest, &mut prons);
        text::segments_from(&[(prons, text::PAUSE_MINOR_MS)])
    }

    pub fn analyze(&self, input: &str) -> Vec<Seg> {
        let toks = text::tokenize(input);
        let phrases = text::build_phrases(&toks, |t, i| self.expand(t, i));
        let alone = phrases.iter().map(|p| p.words.len()).sum::<usize>() == 1;
        let prons: Vec<(Vec<Pron>, u32)> = phrases
            .iter()
            .map(|p| {
                let last = p.words.len().saturating_sub(1);
                let prons = p.words.iter().enumerate().flat_map(|(i, w)| {
                    // The article never ends a phrase: a final "A" is the
                    // letter ("vitamin A", "The letter A.", "A.").
                    if i == last && w.eq_ignore_ascii_case("a") { self.spell("a") } else { self.word(w) }
                });
                let mut prons: Vec<Pron> = prons.collect();
                if alone {
                    // A word said on its own is said in full: "the" alone is
                    // a stressed "thuh", not the 60 ms "th'" of a sentence.
                    for p in &mut prons {
                        stress_if_unstressed(p);
                    }
                }
                (prons, p.pause_ms)
            })
            .collect();
        text::segments_from(&prons)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        assert_eq!(cardinal(1234).join(" "), "one thousand two hundred thirty four");
        assert_eq!(number_words("1984", true).join(" "), "nineteen eighty four");
        assert_eq!(number_words("2005", true).join(" "), "two thousand five");
        assert_eq!(number_words("1,000,000", true).join(" "), "one million");
        assert_eq!(number_words("3.14", true).join(" "), "three point one four");
        assert_eq!(ordinalize(cardinal(21)).join(" "), "twenty first");
        assert_eq!(ordinalize(cardinal(40)).join(" "), "fortieth");
    }

    #[test]
    fn decomposes_unknown_words() {
        let mut lex = HashMap::new();
        for (w, p) in [("window", "W IH1 N D OW0"), ("windows", "W IH1 N D OW0 Z"), ("sill", "S IH1 L"), ("ill", "IH1 L"),
            ("booting", "B UW1 T IH0 NG"), ("cast", "K AE1 S T")]
        {
            lex.insert(w.to_string(), pron_from_cmu(&p.split(' ').collect::<Vec<_>>()));
        }
        let e = English { lex, alts: HashMap::new(), lts: RuleSet::parse(EN_RULES).unwrap() };
        let ph = |w: &str| e.word(w)[0].phones.join(" ");
        assert_eq!(ph("windowsill"), "w ih n d ow s ih l"); // window+sill, not windows+ill
        assert_eq!(ph("rebooting"), "r iy b uw t ih ng");
        assert_eq!(ph("casts"), "k ae s t s");
    }

    #[test]
    fn mixed_case_and_short_unknown_words() {
        assert_eq!(camel_parts("ChatGPT"), ["Chat", "GPT"]);
        assert_eq!(camel_parts("iPhone"), ["i", "Phone"]);
        assert_eq!(camel_parts("XMLHttp"), ["XML", "Http"]);
        assert_eq!(camel_parts("Window"), ["Window"]);
        let mut lex = HashMap::new();
        lex.insert("chat".to_string(), pron_from_cmu(&["CH", "AE1", "T"]));
        lex.insert("the".to_string(), pron_from_cmu(&["DH", "AH0"]));
        let e = English { lex, alts: HashMap::new(), lts: RuleSet::parse(EN_RULES).unwrap() };
        let all = |w: &str| e.word(w).iter().map(|p| p.phones.join(" ")).collect::<Vec<_>>().join(" | ");
        assert_eq!(all("ChatGPT"), "ch ae t | jh iy | p iy | t iy");
        assert_eq!(all("Ocr"), "ow | s iy | aa r");
        let ph = |t: &str| e.analyze(t).iter().filter(|s| !s.is_pau()).map(|s| s.phone.clone()).collect::<Vec<_>>().join(" ");
        assert!(ph("plan A.").ends_with("ey"), "{}", ph("plan A."));
        assert!(ph("a plan.").starts_with("ax"), "{}", ph("a plan."));
        // Alone, a function word is said in full; in a sentence, reduced.
        let st = |t: &str| e.analyze(t).iter().filter(|s| !s.is_pau()).map(|s| format!("{}{}", s.phone, if s.stressed { "1" } else { "" })).collect::<Vec<_>>().join(" ");
        assert_eq!(st("the"), "dh ah1");
        assert!(st("the chat").starts_with("dh ax "), "{}", st("the chat"));
        // Pieces of a mixed-case name are read as syllables, not spelled,
        // and so are the same pieces as words of their own (Linda sends
        // "TikTok" as "Tik Tok").
        assert_eq!(e.word("TikTok").len(), 2);
        assert_eq!(e.word("Tik").len(), 1);
        assert_eq!(e.word("Tok").len(), 1);
        assert!(pronounceable("tik") && pronounceable("ost") && !pronounceable("ocr") && !pronounceable("tsk"));
    }

    #[test]
    fn rules_fallback() {
        let e = English { lex: HashMap::new(), alts: HashMap::new(), lts: RuleSet::parse(EN_RULES).unwrap() };
        assert_eq!(e.rules("make").phones, vec!["m", "ey", "k"]);
        assert_eq!(e.rules("station").phones, vec!["s", "t", "ey", "sh", "ax", "n"]);
        assert_eq!(e.rules("chip").phones, vec!["ch", "ih", "p"]);
    }
}
