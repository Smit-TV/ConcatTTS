//! Russian front end. Phone set, letter-to-sound rules, vowel reduction and
//! voicing assimilation follow the msu_ru_nsh Festival voice
//! (Nickolay V. Shmyrev, MIT-style licence) that the corpus was labelled
//! with, so the phones predicted here match the recorded units.
//! Changes from the original: rewritten in Rust; word-final obstruents are
//! also devoiced before a voiceless consonant of the next word.

use crate::cart::Tree;
use crate::lts::RuleSet;
use crate::text::{self, Pron, Seg, Token};
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::path::Path;

const RU_RULES: &str = r#"
@SET SOFT = я ё ю и ь е
@SET STARTSYL = # ъ ь а я о ё у ю э е и ы

# [ ч т ] о = sh t
и [ ч ] н а я = sh
о [ ч ] н и к = sh
н е [ ч ] н о = sh
р о [ ч ] н о = sh
с и н [ т ] е з = t
и н [ т ] е р в = t
и н [ т ] е р ф = t
и н [ т ] е р п = t
э с [ т ] е т = t
а [ н ] е л я = n
# с о [ н ] е т = n
т у н [ н ] е л = n
# [ б ] е к и н г = b
# [ б ] е й к е р = b
# м о [ д ] е с т = d
# э к [ з ] е м = z
# э [ н ] е й = n
# б [ р ] е н д и # = r
# а р т и [ л л ] е р = ll
# ж е [ н ] щ и н = nn
п о л о [ г ] о # = g
с т р о [ г ] о # = g
# н е м н о [ г ] о = g
# н а м н о [ г ] о = g
# м н о [ г ] о = g
# д о р о [ г ] о # = g
# б о [ г ] # = h
е [ г ] о д н я # = v
о [ г ] о # = v
е [ г ] о # = v
е [ г ] о с я # = v
е [ г ] о - н = v
[ г ] к = h
к р е м л [ е ] в = o
# [ е е ] # = j e j o
л [ ь о ] = j o
[ с ь о ] = ss j o
# [ э ] к с к у р = i
# [ э ] л е к т р = i
[ + а ] = aa
[ + ы ] = yy
[ + о ] = oo
[ + у ] = uu
[ + э ] = ee
STARTSYL [ + ю ] = j uu
STARTSYL [ + я ] = j aa
STARTSYL [ + е ] = j ee
STARTSYL [ + ё ] = j oo
[ + ё ] = oo
[ + е ] = ee
[ + я ] = aa
[ + ю ] = uu
[ + и ] = ii
[ а ] = a
[ ы ] = y
[ о ] = o
[ у ] = u
[ э ] = e
STARTSYL [ ю ] = j u
STARTSYL [ я ] = j a
STARTSYL [ е ] = j e
STARTSYL [ ё ] = j oo
[ ё ] = oo
[ е ] = e
[ я ] = a
[ ю ] = u
[ и ] = i
[ в ] с т в =
[ с т ] с = s
[ с т ь ] с = s
[ р д ] ц = r
[ р д ] ч = r
[ л н ] ц = n
[ с т ] ц = s
[ з д ] ц = z
[ н т ] ц = n
[ н д ] ц = n
[ н д ] ш = n
[ с т ] н = s
[ з д ] н = z
[ н т ] с = n
[ н д ] с = n
[ н г ] т = n
[ с ш ] е с т = sh
[ с ч ] = sch
[ ч ] ш = t
[ д ] ц =
[ т с ] я = c
# э [ м ] м = m
[ б ] б =
[ р ] р =
[ н ] н =
[ м ] м =
[ с ] с =
[ к ] к =
[ п ] п =
[ б ] SOFT = bb
[ в ] SOFT = vv
[ г ] SOFT = gg
[ д ] SOFT = dd
[ з ] SOFT = zz
[ к ] SOFT = kk
[ л ] SOFT = ll
[ м ] SOFT = mm
[ н ] SOFT = nn
[ п ] SOFT = pp
[ р ] SOFT = rr
[ с ] SOFT = ss
[ т ] SOFT = tt
[ ф ] SOFT = ff
[ х ] SOFT = hh
[ б ] + SOFT = bb
[ в ] + SOFT = vv
[ г ] + SOFT = gg
[ д ] + SOFT = dd
[ з ] + SOFT = zz
[ к ] + SOFT = kk
[ л ] + SOFT = ll
[ м ] + SOFT = mm
[ н ] + SOFT = nn
[ п ] + SOFT = pp
[ р ] + SOFT = rr
[ с ] + SOFT = ss
[ т ] + SOFT = tt
[ ф ] + SOFT = ff
[ х ] + SOFT = hh
[ б ] = b
[ в ] = v
[ г ] = g
[ д ] = d
[ ж ] = zh
[ з ] = z
[ к ] = k
[ л ] = l
[ м ] = m
[ н ] = n
[ п ] = p
[ р ] = r
[ с ] = s
[ т ] = t
[ ф ] = f
[ х ] = h
[ ц ] = c
[ ч ] = ch
[ ш ] = sh
[ щ ] = sch
[ й ] = j
[ ъ ] =
[ ь ] =
[ - ] =
[ + ] =
"#;

const PLAIN_VOWELS: &[&str] = &["a", "e", "i", "o", "u", "y"];
const STRESSED: &[&str] = &["aa", "ee", "ii", "oo", "uu", "yy"];
const REDUCED: &[&str] = &["ae", "ay", "ur"];
const SOFT: &[&str] = &[
    "pp", "bb", "tt", "dd", "kk", "gg", "ch", "ff", "vv", "ss", "zz", "sch", "hh", "mm", "nn", "ll", "rr", "j",
];
const VOICE_PAIRS: &[(&str, &str)] = &[
    ("b", "p"),
    ("bb", "pp"),
    ("v", "f"),
    ("vv", "ff"),
    ("zh", "sh"),
    ("z", "s"),
    ("zz", "ss"),
    ("g", "k"),
    ("gg", "kk"),
    ("d", "t"),
    ("dd", "tt"),
];
const SONORANTS: &[&str] = &["m", "mm", "n", "nn", "l", "ll", "r", "rr", "j"];
const VOICED: &[&str] = &["b", "bb", "zh", "z", "zz", "d", "dd", "g", "gg"];
const VOICELESS: &[&str] = &["p", "pp", "sh", "s", "ss", "t", "tt", "k", "kk", "sch", "ch", "h", "hh"];
/// Parts of speech that are clitics (no word-final devoicing context).
const CLITIC_POS: &[&str] = &["aux", "in", "wp", "cc"];

pub fn is_vowel(p: &str) -> bool {
    PLAIN_VOWELS.contains(&p) || STRESSED.contains(&p) || REDUCED.contains(&p)
}

fn stressed_form(v: &str) -> &'static str {
    match v {
        "a" => "aa",
        "o" => "oo",
        "y" => "yy",
        "i" => "ii",
        "e" => "ee",
        "u" => "uu",
        _ => "aa",
    }
}

struct DictEntry {
    spelling: String,
    pos: String,
    stress: u8,
}

pub struct Russian {
    dict: HashMap<String, DictEntry>,
    /// Same entries keyed with ё written as е.
    yo_less: HashMap<String, String>,
    lts: RuleSet,
    stress_tree: Option<Tree>,
    /// Second stress dictionary (`ru_accents.txt`), for words the first lacks.
    accents: Option<StressList>,
}

/// A large sorted word list kept as one block of text, searched by bisection:
/// lines `word<TAB>vowel number[<TAB>spelling with ё]`, sorted by bytes.
pub struct StressList {
    text: String,
    lines: Vec<u32>,
}

impl StressList {
    pub fn load(path: &Path) -> Result<StressList> {
        let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let mut lines = Vec::with_capacity(text.len() / 24);
        let mut start = 0usize;
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                if i > start {
                    lines.push(start as u32);
                }
                start = i + 1;
            }
        }
        Ok(StressList { text, lines })
    }

    fn line(&self, start: u32) -> &str {
        let s = start as usize;
        let e = self.text[s..].find('\n').map(|e| s + e).unwrap_or(self.text.len());
        &self.text[s..e]
    }

    /// The stressed vowel (1-based) and the spelling (with ё, if it has one).
    pub fn get(&self, word: &str) -> Option<(usize, String)> {
        let key = word.replace('ё', "е");
        let i = self
            .lines
            .binary_search_by(|&start| self.line(start).split('\t').next().unwrap_or("").as_bytes().cmp(key.as_bytes()))
            .ok()?;
        let mut parts = self.line(self.lines[i]).split('\t');
        parts.next();
        let n: usize = parts.next()?.parse().ok()?;
        let spelling = parts.next().map(str::to_string).unwrap_or(key);
        Some((n, spelling))
    }
}

/// A word after letter-to-sound, before phrase-level rules.
struct RWord {
    phones: Vec<String>,
    /// Index of the stressed phone, if any.
    stress_at: Option<usize>,
    clitic: bool,
}

const ONES_M: [&str; 20] = [
    "ноль", "один", "два", "три", "четыре", "пять", "шесть", "семь", "восемь", "девять",
    "десять", "одиннадцать", "двенадцать", "тринадцать", "четырнадцать", "пятнадцать",
    "шестнадцать", "семнадцать", "восемнадцать", "девятнадцать",
];
const TENS: [&str; 10] = [
    "", "", "двадцать", "тридцать", "сорок", "пятьдесят", "шестьдесят", "семьдесят",
    "восемьдесят", "девяносто",
];
const HUNDREDS: [&str; 10] = [
    "", "сто", "двести", "триста", "четыреста", "пятьсот", "шестьсот", "семьсот", "восемьсот",
    "девятьсот",
];

fn below_thousand(n: u64, feminine: bool, out: &mut Vec<String>) {
    let h = n / 100;
    let r = n % 100;
    if h > 0 {
        out.push(HUNDREDS[h as usize].into());
    }
    let push_unit = |u: u64, out: &mut Vec<String>| {
        let w = match (u, feminine) {
            (1, true) => "одна",
            (2, true) => "две",
            _ => ONES_M[u as usize],
        };
        out.push(w.into());
    };
    if r >= 20 {
        out.push(TENS[(r / 10) as usize].into());
        if r % 10 > 0 {
            push_unit(r % 10, out);
        }
    } else if r > 0 {
        push_unit(r, out);
    }
}

/// Russian plural form: 1 → one, 2–4 → few, else many.
fn plural<'a>(n: u64, one: &'a str, few: &'a str, many: &'a str) -> &'a str {
    let r100 = n % 100;
    let r10 = n % 10;
    if (11..=14).contains(&r100) {
        many
    } else if r10 == 1 {
        one
    } else if (2..=4).contains(&r10) {
        few
    } else {
        many
    }
}

pub fn cardinal(n: u64) -> Vec<String> {
    if n == 0 {
        return vec!["ноль".into()];
    }
    let mut out = Vec::new();
    let scales: [(u64, bool, [&str; 3]); 4] = [
        (1_000_000_000_000, false, ["триллион", "триллиона", "триллионов"]),
        (1_000_000_000, false, ["миллиард", "миллиарда", "миллиардов"]),
        (1_000_000, false, ["миллион", "миллиона", "миллионов"]),
        (1_000, true, ["тысяча", "тысячи", "тысяч"]),
    ];
    let mut rest = n;
    for (v, fem, forms) in scales {
        if rest >= v {
            let k = rest / v;
            below_thousand(k, fem, &mut out);
            out.push(plural(k, forms[0], forms[1], forms[2]).into());
            rest %= v;
        }
    }
    below_thousand(rest, false, &mut out);
    out
}

fn number_words(s: &str) -> Vec<String> {
    let s = s.replace(' ', "");
    let (int, frac) = match s.split_once(['.', ',']) {
        Some((a, b)) => (a.to_string(), Some(b.to_string())),
        None => (s.clone(), None),
    };
    let mut out = Vec::new();
    if int.len() > 15 {
        out.extend(int.chars().filter_map(|c| c.to_digit(10)).map(|d| ONES_M[d as usize].to_string()));
    } else {
        out.extend(cardinal(int.parse().unwrap_or(0)));
    }
    if let Some(f) = frac {
        out.push("запятая".into());
        if f.starts_with('0') {
            out.extend(f.chars().filter_map(|c| c.to_digit(10)).map(|d| ONES_M[d as usize].to_string()));
        } else {
            out.extend(cardinal(f.parse().unwrap_or(0)));
        }
    }
    out
}

const LETTER_NAMES: &[(char, &str)] = &[
    ('а', "+а"), ('б', "б+э"), ('в', "в+э"), ('г', "г+э"), ('д', "д+э"), ('е', "+е"), ('ё', "+ё"),
    ('ж', "ж+э"), ('з', "з+э"), ('и', "+и"), ('й', "+и кр+аткое"), ('к', "к+а"), ('л', "+эль"), ('м', "+эм"),
    ('н', "+эн"), ('о', "+о"), ('п', "п+э"), ('р', "+эр"), ('с', "+эс"), ('т', "т+э"), ('у', "+у"),
    ('ф', "+эф"), ('х', "х+а"), ('ц', "ц+э"), ('ч', "ч+е"), ('ш', "ш+а"), ('щ', "щ+а"), ('ы', "+ы"),
    ('э', "+э"), ('ю', "+ю"), ('я', "+я"),
];

fn translit_latin(w: &str) -> String {
    let mut s = String::new();
    let cs: Vec<char> = w.to_lowercase().chars().collect();
    let mut i = 0;
    while i < cs.len() {
        let two: String = cs[i..(i + 2).min(cs.len())].iter().collect();
        let t = match two.as_str() {
            "sh" => Some("ш"),
            "ch" => Some("ч"),
            "th" => Some("т"),
            "ph" => Some("ф"),
            "oo" => Some("у"),
            "ee" => Some("и"),
            "kh" | "zh" => Some(if two == "kh" { "х" } else { "ж" }),
            _ => None,
        };
        if let Some(t) = t {
            s.push_str(t);
            i += 2;
            continue;
        }
        let t = match cs[i] {
            'a' => "а", 'b' => "б", 'c' => "к", 'd' => "д", 'e' => "е", 'f' => "ф", 'g' => "г",
            'h' => "х", 'i' => "и", 'j' => "дж", 'k' => "к", 'l' => "л", 'm' => "м", 'n' => "н",
            'o' => "о", 'p' => "п", 'q' => "к", 'r' => "р", 's' => "с", 't' => "т", 'u' => "у",
            'v' => "в", 'w' => "в", 'x' => "кс", 'y' => "й", 'z' => "з",
            c => {
                if !c.is_ascii() {
                    s.push(c);
                }
                ""
            }
        };
        s.push_str(t);
        i += 1;
    }
    s
}

/// One-letter Russian words, read as words rather than spelled.
fn explicit_stress_free_word(w: &str) -> bool {
    matches!(w, "в" | "к" | "с" | "у" | "о" | "а" | "и" | "я")
}

/// File name of the second stress dictionary, next to the main one.
pub const ACCENTS_FILE: &str = "ru_accents.txt";

impl Russian {
    /// `lexicon` is `msu_ru_nsh_dict.scm`; the stress tree is looked for next
    /// to it as `msu_ru_nsh_stress.tree`.
    pub fn load(lexicon: &Path) -> Result<Russian> {
        let src = std::fs::read_to_string(lexicon)
            .with_context(|| format!("reading lexicon {}", lexicon.display()))?;
        let mut dict = HashMap::new();
        let mut yo_less = HashMap::new();
        for line in src.lines() {
            // ("слово" pos (N))
            let line = line.trim();
            let Some(rest) = line.strip_prefix("(\"") else { continue };
            let Some((word, rest)) = rest.split_once('"') else { continue };
            let mut parts = rest.split_whitespace();
            let pos = parts.next().unwrap_or("nil").to_string();
            let stress: u8 = rest
                .split_once('(')
                .and_then(|(_, r)| r.split(')').next())
                .and_then(|n| n.trim().parse().ok())
                .unwrap_or(0);
            let w = word.to_lowercase();
            if w.contains('ё') {
                yo_less.entry(w.replace('ё', "е")).or_insert_with(|| w.clone());
            }
            dict.entry(w.clone()).or_insert(DictEntry { spelling: w, pos, stress });
        }
        let tree_path = lexicon.with_file_name("msu_ru_nsh_stress.tree");
        let stress_tree = std::fs::read_to_string(&tree_path).ok().and_then(|s| Tree::parse(&s));
        let lts = RuleSet::parse(RU_RULES).map_err(anyhow::Error::msg)?;
        let accents_path = lexicon.with_file_name(ACCENTS_FILE);
        let accents = if accents_path.exists() { Some(StressList::load(&accents_path)?) } else { None };
        Ok(Russian { dict, yo_less, lts, stress_tree, accents })
    }

    fn lookup(&self, w: &str) -> Option<&DictEntry> {
        if let Some(e) = self.dict.get(w) {
            return Some(e);
        }
        self.yo_less.get(w).and_then(|k| self.dict.get(k))
    }

    /// Predict the stressed syllable (1-based) of an unknown word from its
    /// unstressed phones, as Festival's `add_lex_stress` does.
    fn predict_stress(&self, phones: &[String]) -> usize {
        let nsyl = phones.iter().filter(|p| PLAIN_VOWELS.contains(&p.as_str())).count();
        if nsyl <= 1 {
            return nsyl;
        }
        if let Some(tree) = &self.stress_tree {
            let last: Vec<&str> = if phones.len() <= 5 {
                phones.iter().map(|s| s.as_str()).collect()
            } else {
                phones[phones.len() - 5..].iter().map(|s| s.as_str()).collect()
            };
            let get = |v: &[&str], i: usize| v.get(i).copied().unwrap_or("nil").to_string();
            let mut pname = "pau".to_string();
            let mut sylpos = 1usize;
            for (i, p) in phones.iter().enumerate() {
                if p.starts_with(['a', 'e', 'i', 'o', 'u', 'y']) {
                    let all: Vec<&str> = phones.iter().map(|s| s.as_str()).collect();
                    let mut f: HashMap<&str, String> = HashMap::new();
                    f.insert("numsyls", nsyl.to_string());
                    f.insert("sylpos", sylpos.to_string());
                    f.insert("num2end", (nsyl + 1 - sylpos).to_string());
                    f.insert("name", p.clone());
                    f.insert("pname", pname.clone());
                    f.insert("nname", get(&all, i + 1));
                    f.insert("nnname", get(&all, i + 2));
                    f.insert("nnnname", get(&all, i + 3));
                    f.insert("lastttttname", get(&last, 0));
                    f.insert("lasttttname", get(&last, 1));
                    f.insert("lastttname", get(&last, 2));
                    f.insert("lasttname", get(&last, 3));
                    f.insert("lastname", get(&last, 4));
                    if tree.predict(&f) != "0" {
                        return sylpos;
                    }
                    sylpos += 1;
                }
                pname = p.clone();
            }
        }
        // Fallback: penultimate syllable.
        nsyl - 1
    }

    fn word(&self, raw: &str) -> Vec<RWord> {
        let mut w: String = raw.to_lowercase().replace('\u{301}', "");
        // A combining acute after a vowel marks stress, like "+" before it.
        if raw.contains('\u{301}') {
            let mut s = String::new();
            let cs: Vec<char> = raw.to_lowercase().chars().collect();
            for (i, c) in cs.iter().enumerate() {
                if *c == '\u{301}' {
                    continue;
                }
                if cs.get(i + 1) == Some(&'\u{301}') {
                    s.push('+');
                }
                s.push(*c);
            }
            w = s;
        }
        if w.chars().any(|c| c.is_ascii_alphabetic()) {
            w = translit_latin(&w);
        }
        if w.is_empty() {
            return vec![];
        }
        let plain: String = w.chars().filter(|c| *c != '+').collect();
        // A lone letter that is not a one-letter word ("пункт б") is read by its name.
        if plain.chars().count() == 1 && !w.contains('+') && !explicit_stress_free_word(&plain) {
            if let Some((_, name)) = LETTER_NAMES.iter().find(|(l, _)| plain.starts_with(*l)) {
                return self.word(name);
            }
        }
        let all_caps = raw.chars().count() > 1
            && raw.chars().all(|c| c.is_uppercase())
            && !raw.chars().any(|c| c.is_ascii());
        if all_caps && raw.chars().count() <= 5 && self.lookup(&plain).is_none() {
            return plain
                .chars()
                .filter_map(|c| LETTER_NAMES.iter().find(|(l, _)| *l == c))
                .flat_map(|(_, n)| self.word(n))
                .collect();
        }
        let explicit = w.contains('+');
        let entry = if explicit { None } else { self.lookup(&plain) };
        if entry.is_none() && !explicit && plain.contains('-') {
            return plain.split('-').filter(|p| !p.is_empty()).flat_map(|p| self.word(p)).collect();
        }
        let second = if entry.is_none() && !explicit { self.accents.as_ref().and_then(|a| a.get(&plain)) } else { None };
        let (letters, stress_syl, pos) = match (entry, second) {
            (Some(e), _) => (e.spelling.clone(), Some(e.stress as usize), e.pos.as_str()),
            (None, Some((n, spelling))) => (spelling, Some(n), "nil"),
            (None, None) => (w.clone(), None, "nil"),
        };
        let phones = self.lts.apply(&letters);
        let mut stress_at = phones.iter().position(|p| STRESSED.contains(&p.as_str()));
        if stress_at.is_none() {
            let syl = stress_syl.unwrap_or_else(|| self.predict_stress(&phones));
            if syl > 0 {
                stress_at = phones
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| PLAIN_VOWELS.contains(&p.as_str()))
                    .nth(syl - 1)
                    .map(|(i, _)| i);
            }
        }
        vec![RWord { phones, stress_at, clitic: CLITIC_POS.contains(&pos) }]
    }

    /// Vowel reduction and voicing assimilation over a phrase.
    fn postlex(&self, words: &[RWord]) -> Vec<Pron> {
        struct P {
            name: String,
            stressed: bool,
            word: usize,
            word_end: bool,
            clitic: bool,
        }
        let mut ps: Vec<P> = Vec::new();
        for (wi, w) in words.iter().enumerate() {
            for (i, p) in w.phones.iter().enumerate() {
                ps.push(P {
                    name: p.clone(),
                    stressed: w.stress_at == Some(i),
                    word: wi,
                    word_end: i + 1 == w.phones.len(),
                    clitic: w.clitic,
                });
            }
        }
        let n = ps.len();
        let name = |ps: &Vec<P>, i: isize| -> String {
            if i < 0 || i as usize >= ps.len() { "pau".to_string() } else { ps[i as usize].name.clone() }
        };
        // Vowel reduction.
        for i in 0..n {
            let s = ps[i].name.clone();
            if !PLAIN_VOWELS.contains(&s.as_str()) {
                continue;
            }
            let prev = name(&ps, i as isize - 1);
            let next = name(&ps, i as isize + 1);
            let prev_soft = SOFT.contains(&prev.as_str());
            let edge = prev == "pau" || next == "pau" || prev == "j" || is_vowel(&prev);
            let next_syl_stressed = ps[i + 1..]
                .iter()
                .find(|p| is_vowel(&p.name))
                .map(|p| p.stressed)
                .unwrap_or(false);
            let new = if ps[i].stressed {
                if s == "i" && prev == "s" { "yy".to_string() } else { stressed_form(&s).to_string() }
            } else if (s == "a" || s == "o") && edge {
                "a".into()
            } else if (s == "a" || s == "o") && next_syl_stressed {
                if prev_soft { "i".into() } else { "a".into() }
            } else if matches!(s.as_str(), "y" | "i" | "u") && (next_syl_stressed || edge) {
                s.clone()
            } else if s == "e" && edge {
                "e".into()
            } else if s == "e" && next_syl_stressed {
                if prev_soft { "i".into() } else { "y".into() }
            } else if s == "u" {
                "ur".into()
            } else if prev_soft {
                "ae".into()
            } else {
                "ay".into()
            };
            ps[i].name = new;
        }
        // Voicing assimilation and final devoicing, from the end, so that a
        // change spreads back through a cluster (дождь: ж before devoiced дь).
        for i in (0..n).rev() {
            let s1 = name(&ps, i as isize + 1);
            let s2 = name(&ps, i as isize + 2);
            let is_v = |x: &str| x == "v" || x == "vv";
            if ps[i].word_end && !ps[i].clitic {
                for (vd, vl) in VOICE_PAIRS {
                    if ps[i].name == *vd
                        && (SONORANTS.contains(&s1.as_str())
                            || s1 == "pau"
                            || is_vowel(&s1)
                            || VOICELESS.contains(&s1.as_str())
                            || (is_v(&s1) && (is_vowel(&s2) || SONORANTS.contains(&s2.as_str()))))
                    {
                        ps[i].name = vl.to_string();
                    } else if ps[i].name == *vl && is_v(&s1) && VOICED.contains(&s2.as_str()) {
                        ps[i].name = vd.to_string();
                    }
                }
            } else {
                for (vd, vl) in VOICE_PAIRS {
                    if ps[i].name == *vd && VOICELESS.contains(&s1.as_str()) {
                        ps[i].name = vl.to_string();
                    } else if ps[i].name == *vl && VOICED.contains(&s1.as_str()) {
                        ps[i].name = vd.to_string();
                    }
                }
            }
        }
        let mut out: Vec<Pron> = words.iter().map(|_| Pron::default()).collect();
        for p in ps {
            let st = STRESSED.contains(&p.name.as_str());
            out[p.word].phones.push(p.name);
            out[p.word].stress.push(st);
        }
        out
    }

    fn expand(&self, toks: &[Token], i: usize) -> (Vec<String>, usize) {
        let next = toks.get(i + 1);
        match &toks[i] {
            Token::Word(w) => (vec![w.clone()], 1),
            Token::Number(n) => {
                let mut w = number_words(n);
                if matches!(next, Some(Token::Symbol('%'))) {
                    let k: u64 = n.parse().unwrap_or(5);
                    w.push(if n.contains(['.', ',']) { "процента" } else { plural(k, "процент", "процента", "процентов") }.into());
                    return (w, 2);
                }
                (w, 1)
            }
            Token::Symbol(c) => {
                let w: &[&str] = match c {
                    '-' => &["минус"],
                    '+' => &["плюс"],
                    '=' => &["равно"],
                    '&' => &["и"],
                    '%' => &["процентов"],
                    '№' => &["номер"],
                    '$' => &["долларов"],
                    '€' => &["евро"],
                    '₽' => &["рублей"],
                    _ => &[],
                };
                (w.iter().map(|s| s.to_string()).collect(), 1)
            }
            Token::Break(_) => (vec![], 1),
        }
    }

    /// Read text letter by letter (screen reader character mode).
    pub fn analyze_spelled(&self, input: &str) -> Vec<Seg> {
        let mut words: Vec<String> = Vec::new();
        let mut rest = String::new();
        for c in input.chars() {
            let lc = c.to_lowercase().next().unwrap_or(c);
            if let Some((_, name)) = LETTER_NAMES.iter().find(|(l, _)| *l == lc) {
                if !rest.trim().is_empty() {
                    let toks = text::tokenize(&rest);
                    for p in text::build_phrases(&toks, |t, i| self.expand(t, i)) {
                        words.extend(p.words);
                    }
                }
                rest.clear();
                words.push((*name).to_string());
            } else if lc == 'ь' || lc == 'ъ' {
                words.push(if lc == 'ь' { "мягкий знак" } else { "твёрдый знак" }.to_string());
            } else {
                rest.push(c);
            }
        }
        if !rest.trim().is_empty() {
            let toks = text::tokenize(&rest);
            for p in text::build_phrases(&toks, |t, i| self.expand(t, i)) {
                words.extend(p.words);
            }
        }
        let rwords: Vec<RWord> = words.iter().flat_map(|w| w.split(' ').flat_map(|x| self.word(x)).collect::<Vec<_>>()).collect();
        text::segments_from(&[(self.postlex(&rwords), text::PAUSE_MINOR_MS)])
    }

    pub fn analyze(&self, input: &str) -> Vec<Seg> {
        let toks = text::tokenize(input);
        let phrases = text::build_phrases(&toks, |t, i| self.expand(t, i));
        let prons: Vec<(Vec<Pron>, u32)> = phrases
            .iter()
            .map(|p| {
                let words: Vec<RWord> = p.words.iter().flat_map(|w| self.word(w)).collect();
                (self.postlex(&words), p.pause_ms)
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
        assert_eq!(cardinal(2021).join(" "), "две тысячи двадцать один");
        assert_eq!(cardinal(1_005_000).join(" "), "один миллион пять тысяч");
        assert_eq!(cardinal(11000).join(" "), "одиннадцать тысяч");
    }

    fn ru() -> Russian {
        Russian {
            dict: HashMap::new(),
            yo_less: HashMap::new(),
            lts: RuleSet::parse(RU_RULES).unwrap(),
            stress_tree: None,
            accents: None,
        }
    }

    #[test]
    fn stress_list_and_cluster_devoicing() {
        let dir = std::env::temp_dir().join(format!("ctts-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(ACCENTS_FILE);
        std::fs::write(&path, "елка\t1\tёлка\nмерах\t1\nподключите\t3\n").unwrap();
        let list = StressList::load(&path).unwrap();
        assert_eq!(list.get("мерах"), Some((1, "мерах".to_string())));
        assert_eq!(list.get("ёлка"), Some((1, "ёлка".to_string())));
        assert_eq!(list.get("подключите"), Some((3, "подключите".to_string())));
        assert_eq!(list.get("мера"), None);
        let mut r = ru();
        r.accents = Some(list);
        let phones = |t: &str| -> String {
            r.analyze(t).iter().filter(|s| !s.is_pau()).map(|s| s.phone.clone()).collect::<Vec<_>>().join(" ")
        };
        assert_eq!(phones("мерах"), "mm ee r ay h");
        assert_eq!(phones("д+ождь"), "d oo sh tt");
        std::fs::remove_dir_all(&dir).ok();
    }

    fn phones(r: &Russian, t: &str) -> String {
        r.analyze(t).iter().filter(|s| !s.is_pau()).map(|s| s.phone.clone()).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn g2p_with_explicit_stress() {
        let r = ru();
        // Matches the corpus labels for "Корреспондент".
        assert_eq!(phones(&r, "корреспонд+ент"), "k ay rr ae s p a n dd ee n t");
        assert_eq!(phones(&r, "м+олоко"), "m oo l ay k a");
        assert_eq!(phones(&r, "г+ород"), "g oo r ay t");
        assert_eq!(phones(&r, "л+одка"), "l oo t k a");
    }
}
