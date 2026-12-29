use std::ops::Range;

use super::Scanner;
use crate::sql::Name;

/// A name from `with a (b) as (…)`.
pub(super) struct MadeHere {
    name: String,
    /// The token that names it.
    pub defined_at: usize,
    /// The tokens among which the name stands for this. Before them it is something else.
    scope: Range<usize>,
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
            let end = *end.get_or_insert_with(|| self.end_of_statement(at));
            self.made_here.push(MadeHere {
                name: name.name.to_lowercase(),
                defined_at,
                scope: at + 1..end,
            });
            at = self.after_parentheses(at + 1);
            if !self.is_symbol(at, ',') {
                return;
            }
        }
    }

    fn end_of_statement(&self, start: usize) -> usize {
        let end = (start..self.tokens.len()).find(|at| self.is_symbol(*at, ';'));
        end.unwrap_or(self.tokens.len())
    }

    pub(super) fn is_made_here(&self, at: usize, name: &Name) -> bool {
        let lower = name.name.to_lowercase();
        let mut made = self.made_here.iter();
        name.schema.is_none() && made.any(|made| made.scope.contains(&at) && made.name == lower)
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
