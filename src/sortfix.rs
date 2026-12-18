//! Repair for one cvc5 proof-printing habit (cvc5 issue #13214): some arithmetic steps mix Int
//! terms into Real arithmetic (`(* 10/9 x)` with `x: Int`), which strict Carcara rejects as a
//! sort error. Each such Int operand is rewritten as Real, with `to_real` pushed down to its
//! atoms so linear arithmetic still sees the same sum.
//!
//! Untrusted: the result is checked by strict Carcara against the exact problem like any other
//! proof, so a wrong rewrite can only cost a proof, never make one.

use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, PartialEq)]
enum S {
    A(String),
    L(Vec<S>),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Sort {
    Int,
    Real,
    Bool,
}

fn parse(text: &str) -> Option<Vec<S>> {
    let mut stack: Vec<Vec<S>> = vec![vec![]];
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'(' => {
                stack.push(vec![]);
                i += 1;
            }
            b')' => {
                let e = stack.pop()?;
                stack.last_mut()?.push(S::L(e));
                i += 1;
            }
            c if c.is_ascii_whitespace() => i += 1,
            q @ (b'|' | b'"') => {
                let end = i + 1 + text[i + 1..].find(q as char)?;
                stack.last_mut()?.push(S::A(text[i..=end].into()));
                i = end + 1;
            }
            _ => {
                let s = i;
                while i < b.len() && !b[i].is_ascii_whitespace() && !b"()|\"".contains(&b[i]) {
                    i += 1;
                }
                stack.last_mut()?.push(S::A(text[s..i].into()));
            }
        }
    }
    (stack.len() == 1).then(|| stack.pop().unwrap())
}

/// Print `e`, defining each name exactly once, at its first use in the output: a later
/// `(! t :named n)` prints as `n`, and a use of `n` before any definition prints the definition.
/// Rewriting moves terms around (an Int term's Real form replaces it), so the original places
/// can't be trusted to define names before their uses.
fn show(e: &S, defs: &HashMap<String, S>, done: &mut HashSet<String>, out: &mut String) {
    match e {
        S::A(a) if defs.contains_key(a) && done.insert(a.clone()) => {
            out.push_str("(! ");
            show(&defs[a], defs, done, out);
            out.push_str(" :named ");
            out.push_str(a);
            out.push(')');
        }
        S::A(a) => out.push_str(a),
        S::L(l) => {
            if let (Some(S::A(h)), Some(n)) = (l.first(), named(l))
                && h == "!"
                && !done.insert(n.clone())
            {
                out.push_str(&n);
                return;
            }
            out.push('(');
            for (i, x) in l.iter().enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                show(x, defs, done, out);
            }
            out.push(')');
        }
    }
}

fn is_int(a: &str) -> bool {
    let d = a.strip_prefix('-').unwrap_or(a);
    !d.is_empty() && d.bytes().all(|c| c.is_ascii_digit())
}

fn is_real(a: &str) -> bool {
    let d = a.strip_prefix('-').unwrap_or(a);
    let Some((n, m)) = d.split_once('/').or_else(|| d.split_once('.')) else {
        return false;
    };
    is_int(n) && !m.is_empty() && m.bytes().all(|c| c.is_ascii_digit())
}

struct Fix {
    sorts: HashMap<String, Sort>,
    /// Each name's (already rewritten) term, including the Real forms' names.
    defs: HashMap<String, S>,
    /// The name given to each Int name's Real form.
    real_names: HashMap<String, String>,
    prefix: String,
    changed: bool,
    /// A name defined twice with different terms (scoped names): printing each name once
    /// would be wrong, so the repair gives up.
    clash: bool,
}

const ARITH: [&str; 3] = ["+", "-", "*"];
const CMP: [&str; 5] = ["<", "<=", ">", ">=", "="];
const BOOL: [&str; 7] = ["not", "and", "or", "=>", "xor", "cl", "distinct"];

impl Fix {
    /// An Int term as Real: `to_real` pushed down through `+ - *` to the atoms, literals as
    /// `n/1`. A name's Real form gets a name of its own, shared by every use.
    fn realify(&mut self, e: &S) -> S {
        match e {
            S::A(a) if is_int(a) => S::A(format!("{a}/1")),
            S::A(a) if self.defs.contains_key(a) => {
                if let Some(r) = self.real_names.get(a) {
                    return S::A(r.clone());
                }
                // The name is reserved before its body is built, so a malformed definition
                // that refers to itself ends (Carcara then rejects it) instead of looping.
                let def = self.defs[a].clone();
                let r = format!("{}{}", self.prefix, self.real_names.len());
                self.real_names.insert(a.clone(), r.clone());
                let body = self.realify(&def);
                self.defs.insert(r.clone(), body);
                S::A(r)
            }
            S::L(l) if matches!(l.first(), Some(S::A(h)) if h == "!") => match named(l) {
                Some(n) => self.realify(&S::A(n)),
                None => self.realify(&l[1]),
            },
            S::L(l) if matches!(l.first(), Some(S::A(h)) if ARITH.contains(&h.as_str())) => {
                let mut out = vec![l[0].clone()];
                out.extend(l[1..].iter().map(|x| self.realify(x)));
                S::L(out)
            }
            _ => S::L(vec![S::A("to_real".into()), e.clone()]),
        }
    }

    fn term(&mut self, e: &S) -> (S, Option<Sort>) {
        let l = match e {
            S::A(a) if is_int(a) => return (e.clone(), Some(Sort::Int)),
            S::A(a) if is_real(a) => return (e.clone(), Some(Sort::Real)),
            S::A(a) => return (e.clone(), self.sorts.get(a).copied()),
            S::L(l) => l,
        };
        let Some(S::A(h)) = l.first() else {
            let out = l.iter().map(|x| self.term(x).0).collect();
            return (S::L(out), None);
        };
        if h == "!" && l.len() >= 2 {
            let (t, s) = self.term(&l[1]);
            if let Some(n) = named(l) {
                if let Some(s) = s {
                    self.sorts.insert(n.clone(), s);
                }
                if self.defs.get(&n).is_some_and(|d| *d != t) {
                    self.clash = true;
                }
                self.defs.insert(n, t.clone());
            }
            let mut out = vec![l[0].clone(), t];
            out.extend(l[2..].iter().cloned());
            return (S::L(out), s);
        }
        let mut args: Vec<(S, Option<Sort>)> = l[1..].iter().map(|x| self.term(x)).collect();
        let arith = ARITH.contains(&h.as_str()) || h == "/";
        let has = |args: &[(S, Option<Sort>)], s| args.iter().any(|a| a.1 == Some(s));
        if (arith || CMP.contains(&h.as_str())) && has(&args, Sort::Real) && has(&args, Sort::Int) {
            self.changed = true;
            for a in &mut args {
                if a.1 == Some(Sort::Int) {
                    *a = (self.realify(&a.0), Some(Sort::Real));
                }
            }
        }
        let sort = if arith {
            if h == "/" || has(&args, Sort::Real) {
                Some(Sort::Real)
            } else {
                args.first().and_then(|a| a.1)
            }
        } else if CMP.contains(&h.as_str()) || BOOL.contains(&h.as_str()) {
            Some(Sort::Bool)
        } else if h == "to_real" {
            Some(Sort::Real)
        } else if ["to_int", "div", "mod", "abs"].contains(&h.as_str()) {
            Some(Sort::Int)
        } else if h == "ite" {
            args.get(1).and_then(|a| a.1)
        } else {
            self.sorts.get(h).copied()
        };
        let mut out = vec![l[0].clone()];
        out.extend(args.into_iter().map(|a| a.0));
        (S::L(out), sort)
    }

    /// A proof command: only its clause (and an `assume`'s term) is rewritten; `:args`, such as
    /// `la_generic`'s coefficients, are kept.
    fn command(&mut self, e: &S) -> S {
        let S::L(l) = e else { return e.clone() };
        let head = match l.first() {
            Some(S::A(h)) => h.as_str(),
            _ => return e.clone(),
        };
        let out = l
            .iter()
            .enumerate()
            .map(|(i, x)| match x {
                S::L(c) if matches!(c.first(), Some(S::A(h)) if h == "cl") => self.term(x).0,
                _ if head == "assume" && i == 2 => self.term(x).0,
                _ => x.clone(),
            })
            .collect();
        S::L(out)
    }
}

fn named(l: &[S]) -> Option<String> {
    l.windows(2).find_map(|w| match w {
        [S::A(k), S::A(n)] if k == ":named" => Some(n.clone()),
        _ => None,
    })
}

/// The proof with every mixed Int/Real arithmetic operand rewritten as Real, or `None` when
/// nothing needed it (or the text didn't parse).
pub fn repair(problem: &str, proof: &str) -> Option<String> {
    let mut sorts = HashMap::new();
    for l in problem.lines() {
        let Some(r) = l.trim().strip_prefix("(declare-const ") else {
            continue;
        };
        let mut w = r.split_whitespace();
        if let (Some(n), Some(s)) = (w.next(), w.next()) {
            let s = match s.trim_end_matches(')') {
                "Int" => Sort::Int,
                "Real" => Sort::Real,
                "Bool" => Sort::Bool,
                _ => continue,
            };
            sorts.insert(n.to_string(), s);
        }
    }
    sorts.insert("true".into(), Sort::Bool);
    sorts.insert("false".into(), Sort::Bool);
    // A prefix for the new names that nothing in the proof uses.
    let mut prefix = "@vr_".to_string();
    while proof.contains(&prefix) {
        prefix.push('x');
    }
    let mut f = Fix {
        sorts,
        defs: HashMap::new(),
        real_names: HashMap::new(),
        prefix,
        changed: false,
        clash: false,
    };
    let cmds: Vec<S> = parse(proof)?.iter().map(|c| f.command(c)).collect();
    if !f.changed || f.clash {
        return None;
    }
    let (mut out, mut done) = (String::new(), HashSet::new());
    for c in &cmds {
        show(c, &f.defs, &mut done, &mut out);
        out.push('\n');
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::repair;

    const P: &str = "(declare-const x Int)\n(declare-const y Int)\n(assert (< x y))\n";

    #[test]
    fn well_sorted_proofs_are_left_alone() {
        let proof = "(assume a0 (< x y))\n(step t1 (cl (< (* 2 x) 1)) :rule hole :args (1/2))\n";
        assert_eq!(repair(P, proof), None);
    }

    #[test]
    fn int_operands_of_real_arithmetic_become_real_down_to_atoms() {
        let proof = "(step t1 (cl (< (* 1/2 (+ x (* 3 y))) 1/1)) :rule la_generic :args (1 1/2))\n";
        assert_eq!(
            repair(P, proof).unwrap(),
            "(step t1 (cl (< (* 1/2 (+ (to_real x) (* 3/1 (to_real y)))) 1/1)) :rule la_generic :args (1 1/2))\n"
        );
    }

    #[test]
    fn names_are_defined_once_before_their_uses() {
        // @p_1 is an Int term used as Int (in t1) and then as Real (in t2): its Real form gets
        // a name of its own, defined at its first use; a repeated identical definition prints
        // as a reference.
        let proof = "(step t1 (cl (= (! (+ x 1) :named @p_1) y)) :rule hole)\n\
                     (step t2 (cl (< (* 1/2 @p_1) 1/1) (= (! (+ x 1) :named @p_1) y)) :rule hole)\n";
        assert_eq!(
            repair(P, proof).unwrap(),
            "(step t1 (cl (= (! (+ x 1) :named @p_1) y)) :rule hole)\n\
             (step t2 (cl (< (* 1/2 (! (+ (to_real x) 1/1) :named @vr_0)) 1/1) (= @p_1 y)) :rule hole)\n"
        );
    }

    #[test]
    fn self_referring_names_end() {
        let proof = "(step t1 (cl (< (* 1/2 (! (+ 1 @p_1) :named @p_1)) 1/1)) :rule hole)\n";
        assert!(repair(P, proof).is_some());
    }

    #[test]
    fn clashing_definitions_stop_the_repair() {
        let proof = "(step t1 (cl (= (! (+ x 1) :named @p_1) y)) :rule hole)\n\
                     (step t2 (cl (< (* 1/2 (! (+ y 1) :named @p_1)) 1/1)) :rule hole)\n";
        assert_eq!(repair(P, proof), None);
    }
}
