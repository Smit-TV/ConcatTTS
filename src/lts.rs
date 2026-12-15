//! A small letter-to-sound rule engine in the style of Festival's `lts.ruleset`.
//!
//! Rules are written one per line:
//!
//! ```text
//! LEFT-CONTEXT [ TARGET ] RIGHT-CONTEXT = OUTPUT PHONES
//! ```
//!
//! * Context and target items are single characters or the name of a set
//!   (declared with `@SET NAME = a b c`).
//! * `#` is the word boundary.
//! * An item followed by `*` matches zero or more times.
//! * Rules are tried in order and the first one that matches wins; the
//!   target letters are then consumed and the output phones emitted.
//!
//! Contexts are always matched against the original letters, never against
//! the rewritten output, as in Festival.

use std::collections::HashMap;

#[derive(Debug, Clone)]
enum Item {
    Char(char),
    Set(Vec<char>),
}

impl Item {
    fn matches(&self, c: char) -> bool {
        match self {
            Item::Char(x) => *x == c,
            Item::Set(s) => s.contains(&c),
        }
    }
}

#[derive(Debug, Clone)]
struct Ctx {
    item: Item,
    star: bool,
}

#[derive(Debug, Clone)]
struct Rule {
    left: Vec<Ctx>,
    target: Vec<char>,
    right: Vec<Ctx>,
    output: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct RuleSet {
    rules: Vec<Rule>,
    /// Rules indexed by the first target letter, preserving order.
    by_first: HashMap<char, Vec<usize>>,
}

impl RuleSet {
    pub fn parse(src: &str) -> Result<RuleSet, String> {
        let mut sets: HashMap<String, Vec<char>> = HashMap::new();
        let mut rules = Vec::new();
        for (ln, raw) in src.lines().enumerate() {
            let line = raw.split(";;").next().unwrap().trim();
            if line.is_empty() {
                continue;
            }
            if let Some(rest) = line.strip_prefix("@SET") {
                let (name, members) = rest
                    .split_once('=')
                    .ok_or_else(|| format!("line {}: bad set", ln + 1))?;
                let chars = members
                    .split_whitespace()
                    .filter_map(|t| t.chars().next())
                    .collect();
                sets.insert(name.trim().to_string(), chars);
                continue;
            }
            let toks: Vec<&str> = line.split_whitespace().collect();
            let lb = toks.iter().position(|t| *t == "[");
            let rb = toks.iter().position(|t| *t == "]");
            let eq = toks.iter().position(|t| *t == "=");
            let (Some(lb), Some(rb), Some(eq)) = (lb, rb, eq) else {
                return Err(format!("line {}: malformed rule: {}", ln + 1, line));
            };
            if !(lb < rb && rb < eq) {
                return Err(format!("line {}: malformed rule: {}", ln + 1, line));
            }
            let parse_ctx = |ts: &[&str]| -> Result<Vec<Ctx>, String> {
                let mut out: Vec<Ctx> = Vec::new();
                for t in ts {
                    if *t == "*" {
                        match out.last_mut() {
                            Some(c) => c.star = true,
                            None => return Err(format!("line {}: dangling *", ln + 1)),
                        }
                        continue;
                    }
                    let item = if let Some(s) = sets.get(*t) {
                        Item::Set(s.clone())
                    } else {
                        let mut cs = t.chars();
                        let c = cs.next().unwrap();
                        if cs.next().is_some() {
                            return Err(format!("line {}: unknown set {}", ln + 1, t));
                        }
                        Item::Char(c)
                    };
                    out.push(Ctx { item, star: false });
                }
                Ok(out)
            };
            let left = parse_ctx(&toks[..lb])?;
            let right = parse_ctx(&toks[rb + 1..eq])?;
            let target: Vec<char> = toks[lb + 1..rb].iter().flat_map(|t| t.chars()).collect();
            if target.is_empty() {
                return Err(format!("line {}: empty target", ln + 1));
            }
            let output = toks[eq + 1..].iter().map(|s| s.to_string()).collect();
            rules.push(Rule { left, target, right, output });
        }
        let mut by_first: HashMap<char, Vec<usize>> = HashMap::new();
        for (i, r) in rules.iter().enumerate() {
            by_first.entry(r.target[0]).or_default().push(i);
        }
        Ok(RuleSet { rules, by_first })
    }

    /// Apply the rules to a word (letters only; boundaries are added here).
    /// Letters with no matching rule are skipped.
    pub fn apply(&self, word: &str) -> Vec<String> {
        let mut letters: Vec<char> = vec!['#'];
        letters.extend(word.chars());
        letters.push('#');
        let mut out = Vec::new();
        let mut i = 1;
        while i < letters.len() - 1 {
            let mut advanced = false;
            if let Some(cands) = self.by_first.get(&letters[i]) {
                for &ri in cands {
                    let r = &self.rules[ri];
                    let end = i + r.target.len();
                    if end > letters.len() || letters[i..end] != r.target[..] {
                        continue;
                    }
                    if !match_right(&r.right, &letters, end) {
                        continue;
                    }
                    if !match_left(&r.left, &letters, i) {
                        continue;
                    }
                    out.extend(r.output.iter().cloned());
                    i = end;
                    advanced = true;
                    break;
                }
            }
            if !advanced {
                i += 1;
            }
        }
        out
    }
}

/// Match context items forward starting at `pos`.
fn match_right(ctx: &[Ctx], s: &[char], pos: usize) -> bool {
    if ctx.is_empty() {
        return true;
    }
    let c = &ctx[0];
    if c.star {
        // Zero occurrences, or one more and stay on this item.
        if match_right(&ctx[1..], s, pos) {
            return true;
        }
        return pos < s.len() && c.item.matches(s[pos]) && match_right(ctx, s, pos + 1);
    }
    pos < s.len() && c.item.matches(s[pos]) && match_right(&ctx[1..], s, pos + 1)
}

/// Match context items backward; the last item must sit at `pos - 1`.
fn match_left(ctx: &[Ctx], s: &[char], pos: usize) -> bool {
    if ctx.is_empty() {
        return true;
    }
    let n = ctx.len();
    let c = &ctx[n - 1];
    if c.star {
        if match_left(&ctx[..n - 1], s, pos) {
            return true;
        }
        return pos > 0 && c.item.matches(s[pos - 1]) && match_left(ctx, s, pos - 1);
    }
    pos > 0 && c.item.matches(s[pos - 1]) && match_left(&ctx[..n - 1], s, pos - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_rules() {
        let rs = RuleSet::parse(
            "@SET V = a e i o u\n\
             # [ c ] e = s\n\
             [ c h ] = ch\n\
             [ c ] = k\n\
             V [ s ] V = z\n\
             [ s ] = s\n\
             [ a ] = ae\n\
             [ e ] # = \n\
             [ e ] = eh\n\
             [ o ] = ow\n",
        )
        .unwrap();
        assert_eq!(rs.apply("chase"), vec!["ch", "ae", "z"]);
        assert_eq!(rs.apply("cose"), vec!["k", "ow", "z"]);
        assert_eq!(rs.apply("ces"), vec!["s", "eh", "s"]);
    }

    #[test]
    fn star_context() {
        let rs = RuleSet::parse("@SET C = b c d\n[ a ] C * # = A\n[ a ] = a\n").unwrap();
        assert_eq!(rs.apply("abc"), vec!["A"]);
        assert_eq!(rs.apply("aba"), vec!["a", "A"]);
    }
}
