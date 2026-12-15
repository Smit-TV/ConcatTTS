//! Language-independent text handling: tokenization, phrasing and the
//! segment description shared by front ends and the unit selector.

/// One phone of the target utterance, as produced by a front end.
#[derive(Debug, Clone, PartialEq)]
pub struct Seg {
    pub phone: String,
    /// Vowel carries lexical stress (always false for consonants).
    pub stressed: bool,
    pub word_initial: bool,
    pub word_final: bool,
    /// Phone belongs to the last word before a pause.
    pub phrase_final: bool,
    /// For pauses: the length in milliseconds.
    pub pause_ms: u32,
}

impl Seg {
    pub fn pau(ms: u32) -> Seg {
        Seg {
            phone: "pau".into(),
            stressed: false,
            word_initial: false,
            word_final: false,
            phrase_final: false,
            pause_ms: ms,
        }
    }
    pub fn is_pau(&self) -> bool {
        self.phone == "pau"
    }
}

/// A word pronunciation: phones plus a per-phone stress flag.
#[derive(Debug, Clone, Default)]
pub struct Pron {
    pub phones: Vec<String>,
    pub stress: Vec<bool>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Token {
    Word(String),
    Number(String),
    /// Phrase break; `true` for a sentence end.
    Break(bool),
    Symbol(char),
}

fn is_word_char(c: char) -> bool {
    c.is_alphabetic() || c == '+' || c == '\u{301}'
}

/// Split text into words, numbers, symbols and phrase breaks.
pub fn tokenize(text: &str) -> Vec<Token> {
    let chars: Vec<char> = text.chars().collect();
    let mut toks = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if is_word_char(c) {
            let mut w = String::new();
            while i < chars.len() {
                let c = chars[i];
                let next_alpha = i + 1 < chars.len() && is_word_char(chars[i + 1]);
                if is_word_char(c) {
                    w.push(c);
                } else if (c == '\'' || c == '’' || c == '-') && next_alpha && !w.is_empty() {
                    w.push(if c == '’' { '\'' } else { c });
                } else {
                    break;
                }
                i += 1;
            }
            toks.push(Token::Word(w));
        } else if c.is_ascii_digit() {
            let mut n = String::new();
            while i < chars.len() {
                let c = chars[i];
                let next_digit = i + 1 < chars.len() && chars[i + 1].is_ascii_digit();
                if c.is_ascii_digit() {
                    n.push(c);
                } else if (c == '.' || c == ',') && next_digit {
                    n.push(c);
                } else {
                    break;
                }
                i += 1;
            }
            toks.push(Token::Number(n));
        } else {
            match c {
                '.' | '!' | '?' | '…' => {
                    // Collapse runs like "?!" or "...".
                    if !matches!(toks.last(), Some(Token::Break(true))) {
                        if matches!(toks.last(), Some(Token::Break(false))) {
                            toks.pop();
                        }
                        toks.push(Token::Break(true));
                    }
                }
                ',' | ';' | ':' | '(' | ')' | '—' | '–' => {
                    if !matches!(toks.last(), Some(Token::Break(_))) {
                        toks.push(Token::Break(false));
                    }
                }
                '-' => {
                    // A free-standing dash is a phrase break; a minus sign
                    // before a number is read as a symbol.
                    let next_digit = i + 1 < chars.len() && chars[i + 1].is_ascii_digit();
                    if next_digit {
                        toks.push(Token::Symbol('-'));
                    } else if !matches!(toks.last(), Some(Token::Break(_))) && !toks.is_empty() {
                        toks.push(Token::Break(false));
                    }
                }
                c if c.is_whitespace() => {}
                '"' | '\'' | '«' | '»' | '“' | '”' | '„' | '`' | '’' | '‘' => {}
                c => toks.push(Token::Symbol(c)),
            }
            i += 1;
        }
    }
    toks
}

/// A phrase: words (already expanded to plain words) followed by a pause.
#[derive(Debug, Clone)]
pub struct Phrase {
    pub words: Vec<String>,
    pub pause_ms: u32,
}

pub const PAUSE_MINOR_MS: u32 = 220;
pub const PAUSE_MAJOR_MS: u32 = 450;
pub const PAUSE_EDGE_MS: u32 = 120;

/// Turn a token stream into phrases, using `expand` to turn each non-break
/// token into zero or more plain words.
pub fn build_phrases<F>(toks: &[Token], mut expand: F) -> Vec<Phrase>
where
    F: FnMut(&[Token], usize) -> (Vec<String>, usize),
{
    let mut phrases = Vec::new();
    let mut cur: Vec<String> = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        match &toks[i] {
            Token::Break(major) => {
                if !cur.is_empty() {
                    phrases.push(Phrase {
                        words: std::mem::take(&mut cur),
                        pause_ms: if *major { PAUSE_MAJOR_MS } else { PAUSE_MINOR_MS },
                    });
                }
                i += 1;
            }
            _ => {
                let (words, used) = expand(toks, i);
                cur.extend(words.into_iter().filter(|w| !w.is_empty()));
                i += used.max(1);
            }
        }
    }
    if !cur.is_empty() {
        phrases.push(Phrase { words: cur, pause_ms: PAUSE_MAJOR_MS });
    }
    phrases
}

/// Assemble the final segment list from per-word pronunciations.
pub fn segments_from(phrases: &[(Vec<Pron>, u32)]) -> Vec<Seg> {
    let mut segs = vec![Seg::pau(PAUSE_EDGE_MS)];
    let n = phrases.len();
    for (pi, (words, pause)) in phrases.iter().enumerate() {
        let words: Vec<&Pron> = words.iter().filter(|w| !w.phones.is_empty()).collect();
        if words.is_empty() {
            continue;
        }
        let last = words.len() - 1;
        for (wi, w) in words.iter().enumerate() {
            let k = w.phones.len();
            for (j, p) in w.phones.iter().enumerate() {
                segs.push(Seg {
                    phone: p.clone(),
                    stressed: w.stress.get(j).copied().unwrap_or(false),
                    word_initial: j == 0,
                    word_final: j + 1 == k,
                    phrase_final: wi == last,
                    pause_ms: 0,
                });
            }
        }
        let ms = if pi + 1 == n { PAUSE_EDGE_MS.max(*pause / 2) } else { *pause };
        segs.push(Seg::pau(ms));
    }
    segs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizes() {
        let t = tokenize("Hello, world! It's 3.5 o'clock - ok?");
        assert_eq!(
            t,
            vec![
                Token::Word("Hello".into()),
                Token::Break(false),
                Token::Word("world".into()),
                Token::Break(true),
                Token::Word("It's".into()),
                Token::Number("3.5".into()),
                Token::Word("o'clock".into()),
                Token::Break(false),
                Token::Word("ok".into()),
                Token::Break(true),
            ]
        );
    }

    #[test]
    fn russian_stress_mark() {
        let t = tokenize("вол+ос, по-русски");
        assert_eq!(
            t,
            vec![
                Token::Word("вол+ос".into()),
                Token::Break(false),
                Token::Word("по-русски".into()),
            ]
        );
    }
}
