//! Minimal reader and evaluator for Festival/wagon CART trees, used here for
//! Russian lexical stress prediction.

use std::collections::HashMap;

#[derive(Debug, Clone)]
enum Sexp {
    Atom(String),
    List(Vec<Sexp>),
}

fn parse_sexp(chars: &[char], pos: &mut usize) -> Option<Sexp> {
    skip_ws(chars, pos);
    if *pos >= chars.len() {
        return None;
    }
    if chars[*pos] == '(' {
        *pos += 1;
        let mut items = Vec::new();
        loop {
            skip_ws(chars, pos);
            if *pos >= chars.len() {
                return None;
            }
            if chars[*pos] == ')' {
                *pos += 1;
                return Some(Sexp::List(items));
            }
            items.push(parse_sexp(chars, pos)?);
        }
    }
    let mut s = String::new();
    if chars[*pos] == '"' {
        *pos += 1;
        while *pos < chars.len() && chars[*pos] != '"' {
            s.push(chars[*pos]);
            *pos += 1;
        }
        *pos += 1;
        return Some(Sexp::Atom(s));
    }
    while *pos < chars.len() && !chars[*pos].is_whitespace() && chars[*pos] != '(' && chars[*pos] != ')' {
        s.push(chars[*pos]);
        *pos += 1;
    }
    Some(Sexp::Atom(s))
}

fn skip_ws(chars: &[char], pos: &mut usize) {
    while *pos < chars.len() {
        if chars[*pos] == ';' {
            while *pos < chars.len() && chars[*pos] != '\n' {
                *pos += 1;
            }
        } else if chars[*pos].is_whitespace() {
            *pos += 1;
        } else {
            break;
        }
    }
}

#[derive(Debug, Clone)]
pub enum Tree {
    Leaf(String),
    Question { feat: String, op: Op, val: String, yes: Box<Tree>, no: Box<Tree> },
}

#[derive(Debug, Clone, Copy)]
pub enum Op {
    Is,
    Less,
    Greater,
}

fn atom(s: &Sexp) -> Option<&str> {
    match s {
        Sexp::Atom(a) => Some(a),
        _ => None,
    }
}

fn build(s: &Sexp) -> Option<Tree> {
    let Sexp::List(items) = s else { return None };
    match items.len() {
        1 => {
            // ((class prob) ... class)
            let Sexp::List(dist) = &items[0] else { return None };
            Some(Tree::Leaf(atom(dist.last()?)?.to_string()))
        }
        3 => {
            let Sexp::List(q) = &items[0] else { return None };
            if q.len() != 3 {
                return None;
            }
            let op = match atom(&q[1])? {
                "is" => Op::Is,
                "<" => Op::Less,
                ">" => Op::Greater,
                _ => return None,
            };
            Some(Tree::Question {
                feat: atom(&q[0])?.to_string(),
                op,
                val: atom(&q[2])?.to_string(),
                yes: Box::new(build(&items[1])?),
                no: Box::new(build(&items[2])?),
            })
        }
        _ => None,
    }
}

impl Tree {
    /// Parse a file of the form `(set! name '( TREE ))`, or a bare tree.
    pub fn parse(src: &str) -> Option<Tree> {
        let start = src.find('\'').map(|i| i + 1).unwrap_or(0);
        let chars: Vec<char> = src[start..].chars().collect();
        let mut pos = 0;
        let s = parse_sexp(&chars, &mut pos)?;
        build(&s)
    }

    pub fn predict(&self, feats: &HashMap<&str, String>) -> &str {
        match self {
            Tree::Leaf(c) => c,
            Tree::Question { feat, op, val, yes, no } => {
                let v = feats.get(feat.as_str()).map(|s| s.as_str()).unwrap_or("0");
                let ans = match op {
                    Op::Is => v == val,
                    Op::Less | Op::Greater => {
                        let a: f64 = v.parse().unwrap_or(0.0);
                        let b: f64 = val.parse().unwrap_or(0.0);
                        if matches!(op, Op::Less) { a < b } else { a > b }
                    }
                };
                if ans { yes.predict(feats) } else { no.predict(feats) }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_predict() {
        let t = Tree::parse(
            "(set! t '\n((sylpos < 2)\n (((0 0) (1 1) 1))\n ((name is o)\n  (((0 1) (1 0) 0))\n  (((0 0.2) (1 0.8) 1)))))",
        )
        .unwrap();
        let mut f = HashMap::new();
        f.insert("sylpos", "1".to_string());
        assert_eq!(t.predict(&f), "1");
        f.insert("sylpos", "3".to_string());
        f.insert("name", "o".to_string());
        assert_eq!(t.predict(&f), "0");
    }
}
