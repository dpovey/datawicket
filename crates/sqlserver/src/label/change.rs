use std::{collections::BTreeSet, ops::Range};

use datawicket_core::operation::{Risk, Trait};

use super::{
    Parsed, Verdict,
    words::{CHANGING, NOT_AN_ALIAS, NOT_IN_A_READ, is_in},
    world::World,
};
use crate::sql::{Kind, Name, NameReader, Token};

/// The table that a statement changes, and the tokens that name it.
pub(super) fn target((source, tokens): (&str, &[Token])) -> Option<(Name, Range<usize>)> {
    let is = |at: usize, word: &str| {
        let token = tokens.get(at);
        token.is_some_and(|token| token.is(source, word))
    };
    let verb = verb((source, tokens))?;
    let mut at = verb + 1;
    if is(at, "top") {
        while !tokens.get(at)?.is_symbol(')') {
            at += 1;
        }
        at += 1;
        at += usize::from(is(at, "percent"));
    }
    if is(at, "into") || is(at, "from") {
        at += 1;
    }
    let first = tokens.get(at)?;
    if first.kind == Kind::Word && is_in(NOT_IN_A_READ, first.text(source)) {
        return None;
    }
    let (name, used) = NameReader {
        source,
        tokens: tokens.get(at..)?,
    }
    .read()?;
    let place = at..at + used;
    let is_called = tokens
        .get(place.end)
        .is_some_and(|token| token.is_symbol('('));
    // `update openquery(…)`. Only `insert` has names in parentheses here.
    let is_function = is_called && !is(verb, "insert") && !is_hint((source, tokens, place.end));
    let reaches_outside = is_in(super::words::REACH_OUTSIDE, &name.name);
    (!is_function && !reaches_outside).then_some((name, place))
}

/// `delete orders with (rowlock)` has `with`, so this is only the old way to write it.
fn is_hint((_, tokens, at): (&str, &[Token], usize)) -> bool {
    let is_word = tokens
        .get(at + 1)
        .is_some_and(|token| token.kind == Kind::Word);
    is_word && tokens.get(at + 2).is_some_and(|token| token.is_symbol(')'))
}

fn verb((source, tokens): (&str, &[Token])) -> Option<usize> {
    let changes = |token: &Token| {
        ["insert", "update", "delete", "merge"]
            .iter()
            .any(|verb| token.is(source, verb))
    };
    if !tokens.first()?.is(source, "with") {
        return changes(tokens.first()?).then_some(0);
    }
    let mut depth = 0_usize;
    for (at, token) in tokens.iter().enumerate() {
        if token.is_symbol('(') {
            depth += 1;
        } else if token.is_symbol(')') {
            depth = depth.saturating_sub(1);
        } else if depth == 0 && token.is(source, "select") {
            return None;
        } else if depth == 0 && changes(token) {
            return Some(at);
        }
    }
    None
}

impl Parsed<'_> {
    pub(super) fn change(&self, (verb, world): (&str, &World)) -> Verdict {
        let Some(target) = &self.target else {
            return self.not_a_table(verb);
        };
        if self.has_other_words(verb) {
            return self.script();
        }
        let mut traits = BTreeSet::new();
        if world.has_side_effects(target, verb) {
            traits.insert(Trait::HiddenEffects);
        }
        let mut risk = Risk::Change;
        if verb != "insert" && !self.has_filter(verb) {
            risk = Risk::High;
            traits.insert(Trait::NoFilter);
        }
        let preposition = match verb {
            "insert" | "merge" => " into",
            "delete" => " from",
            _ => "",
        };
        self.with_certainty((
            Verdict {
                summary: format!("{verb}{preposition} {}", target.shown()),
                risk,
                traits,
                names: vec![target.clone()],
            },
            world,
        ))
    }

    /// Such as `update statistics`, or a table on another server.
    fn not_a_table(&self, verb: &str) -> Verdict {
        match self.word(1).as_str() {
            "statistics" => Verdict::high("update statistics".to_owned(), &[]),
            _ => Verdict::high(
                format!("{verb} something that DataWicket cannot read"),
                &[Trait::NotUnderstood],
            ),
        }
    }

    /// Whether there is a keyword that this kind of change does not have.
    fn has_other_words(&self, verb: &str) -> bool {
        let expected: &[&str] = match verb {
            "insert" => &["insert", "into"],
            "update" => &["update", "set", "into"],
            "delete" => &["delete", "into"],
            _ => &["merge", "into", "insert", "update", "set", "delete"],
        };
        let mut words = self.scan.other_words.iter();
        words.any(|word| !expected.contains(&&**word))
    }

    fn has_filter(&self, verb: &str) -> bool {
        let filter = match verb {
            "merge" => self.clause(("on", "when")),
            _ => self.clause(("where", "option")),
        };
        let by_source = (0..self.tokens.len()).any(|at| {
            let words = ["by", "source", "then"];
            (0..3).all(|next| self.word(at + next) == words[next])
        });
        filter.is_some_and(|filter| self.names_a_column(filter)) && !by_source
    }

    /// From one keyword to another one, outside of parentheses.
    pub(crate) fn clause(&self, (start, end): (&str, &str)) -> Option<Range<usize>> {
        let mut depth = 0_usize;
        let mut from = None;
        for (at, token) in self.tokens.iter().enumerate() {
            if token.is_symbol('(') {
                depth += 1;
            } else if token.is_symbol(')') {
                depth = depth.saturating_sub(1);
            } else if depth == 0 && from.is_none() && token.is(self.source, start) {
                from = Some(at + 1);
            } else if depth == 0 && from.is_some() && token.is(self.source, end) {
                return Some(from?..at);
            }
        }
        Some(from?..self.tokens.len())
    }

    /// `where 1 = 1` leaves nothing out.
    fn names_a_column(&self, clause: Range<usize>) -> bool {
        clause.into_iter().any(|at| {
            let token = &self.tokens[at];
            let is_called = self
                .tokens
                .get(at + 1)
                .is_some_and(|next| next.is_symbol('('));
            match token.kind {
                Kind::Quoted => !is_called,
                Kind::Word => {
                    let word = token.text(self.source);
                    !is_called
                        && !is_in(NOT_COLUMNS, word)
                        && !is_in(NOT_AN_ALIAS, word)
                        && !is_in(CHANGING, word)
                }
                Kind::Variable | Kind::Text | Kind::Number | Kind::Symbol(_) | Kind::Unknown => {
                    false
                }
            }
        })
    }
}

/// Keywords of a condition.
const NOT_COLUMNS: &[&str] = &[
    "all", "and", "any", "as", "between", "case", "collate", "distinct", "else", "end", "escape",
    "exists", "from", "in", "is", "like", "not", "null", "or", "select", "some", "then", "when",
    "where",
];
