use std::{collections::BTreeSet, ops::Range};

use datawicket_core::operation::{Risk, Trait};

use super::{
    Parsed, Verdict,
    words::{CHANGING, NOT_AN_ALIAS, NOT_IN_A_READ, is_in, is_other_case},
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
        let Changed {
            mut tables,
            is_certain,
        } = self.changed((target, world));
        let mut traits = BTreeSet::new();
        let has_side_effects = |table| world.has_side_effects(table, verb);
        let mut filled = self.scan.filled.iter();
        if !is_certain
            || tables.iter().any(has_side_effects)
            || filled.any(|table| world.has_side_effects(table, "insert"))
        {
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
        let summary = tables.first().unwrap_or(target).shown();
        tables.extend(self.scan.filled.iter().cloned());
        self.with_effects((
            Verdict {
                summary: format!("{verb}{preposition} {summary}"),
                risk,
                traits,
                names: tables,
            },
            world,
        ))
    }

    /// Finds the table in `update o set … from orders o`.
    fn changed(&self, (target, world): (&Name, &World)) -> Changed {
        let aliases = || {
            let aliases = self.scan.aliases.iter();
            aliases.filter(|_| target.is_plain())
        };
        if let Some((_, table)) = aliases().find(|(alias, _)| *alias == target.name) {
            return self.table_or_query((table, world));
        }
        let mut similar = aliases().filter(|(alias, _)| is_other_case((alias, &target.name)));
        let Some((_, table)) = similar.next() else {
            return self.table_or_query((target, world));
        };
        let mut changed = self.table_or_query((table, world));
        // Only the server knows whether that is another name to this database.
        if world.found(target).is_some() {
            changed.tables.push(target.clone());
            changed.is_certain = false;
        }
        changed
    }

    fn table_or_query(&self, (name, world): (&Name, &World)) -> Changed {
        let queries = &self.scan.queries;
        let is_query = name.is_plain() && queries.contains(&name.name);
        let may_be_query = name.is_plain()
            && queries
                .iter()
                .any(|query| is_other_case((query, &name.name)));
        let is_table = !is_query && (!may_be_query || world.found(name).is_some());
        Changed {
            tables: is_table.then(|| name.clone()).into_iter().collect(),
            is_certain: !is_query && !may_be_query,
        }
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
        let mut others = (0..self.tokens.len()).filter(|at| {
            // `when not matched by source and o.id > 1 then`
            self.word(*at) == "by" && self.word(at + 1) == "source"
        });
        let is_filtered = |start: usize| {
            let end = (start..self.tokens.len()).find(|at| self.word(*at) == "then");
            self.names_a_column(start + 2..end.unwrap_or(start + 2))
        };
        filter.is_some_and(|filter| self.names_a_column(filter)) && others.all(is_filtered)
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

    /// Also a collation.
    fn is_type_or_unit(&self, at: usize) -> bool {
        let Some(before) = at.checked_sub(1) else {
            return false;
        };
        let is_first = self.tokens[before].is_symbol('(')
            && before
                .checked_sub(1)
                .is_some_and(|function| is_in(FIRST_IS_NO_VALUE, &self.word(function)));
        is_first || matches!(&*self.word(before), "as" | "collate")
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
                        && !self.is_type_or_unit(at)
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

/// What a statement changes.
struct Changed {
    /// Empty for a query that the statement makes itself, which leads to a table or several.
    tables: Vec<Name>,
    is_certain: bool,
}

/// Functions whose first argument is no value, as in `convert(int, a)` and `datepart(year, a)`.
const FIRST_IS_NO_VALUE: &[&str] = &[
    "convert",
    "date_bucket",
    "dateadd",
    "datediff",
    "datediff_big",
    "datename",
    "datepart",
    "datetrunc",
    "try_convert",
];

/// Keywords of a condition.
const NOT_COLUMNS: &[&str] = &[
    "all", "and", "any", "as", "between", "case", "collate", "distinct", "else", "end", "escape",
    "exists", "from", "in", "is", "like", "not", "null", "or", "select", "some", "then", "when",
    "where",
];
