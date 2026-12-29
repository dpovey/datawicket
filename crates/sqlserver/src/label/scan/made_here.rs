use std::ops::Range;

use super::{super::words::is_other_case, Scanner};
use crate::sql::{Name, end_of_statement};

/// A name from `with a (b) as (…)`.
pub(super) struct MadeHere {
    name: String,
    /// The token that names it.
    pub defined_at: usize,
    /// The tokens among which the name stands for this. Before them it is something else.
    scope: Range<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Spelling {
    Same,
    /// Whether that is the same name depends on the database.
    OtherCase,
}

impl Scanner<'_> {
    /// In a view or a function, a statement can start anywhere.
    pub(super) fn find_names_made_here(&mut self) {
        for at in 0..self.tokens.len() {
            if self.is(at, "with") {
                self.names_made_by(at);
            }
        }
    }

    /// `with a as (…), b (c) as (…)`
    fn names_made_by(&mut self, with: usize) {
        let mut end = None;
        let mut at = with;
        loop {
            let defined_at = at + 1;
            let Some((name, used)) = self.name_at(defined_at) else {
                return;
            };
            at = defined_at + used;
            if self.is_symbol(at, '(') {
                at = self.after_parentheses(at);
            }
            if !self.is(at, "as") || !self.is_symbol(at + 1, '(') {
                return;
            }
            // Not before there is such a name, because `with (nolock)` can be there many times.
            let end =
                *end.get_or_insert_with(|| end_of_statement((self.source, self.tokens), with));
            self.scan.queries.insert(name.name.clone());
            self.made_here.push(MadeHere {
                name: name.name,
                defined_at,
                scope: at + 1..end,
            });
            at = self.after_parentheses(at + 1);
            if !self.is_symbol(at, ',') {
                return;
            }
        }
    }

    pub(super) fn made_here(&self, at: usize, name: &Name) -> Option<Spelling> {
        let here = self.made_here.iter();
        let mut here = here.filter(|made| name.is_plain() && made.scope.contains(&at));
        if here.clone().any(|made| made.name == name.name) {
            return Some(Spelling::Same);
        }
        here.any(|made| is_other_case((&made.name, &name.name)))
            .then_some(Spelling::OtherCase)
    }

    fn after_parentheses(&self, start: usize) -> usize {
        let mut depth = 0_usize;
        for at in start..self.tokens.len() {
            if self.is_symbol(at, '(') {
                depth += 1;
            } else if self.is_symbol(at, ')') {
                depth = depth.saturating_sub(1);
            }
            if depth == 0 {
                return at + 1;
            }
        }
        self.tokens.len()
    }
}
