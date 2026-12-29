use super::{Finding, Frame, Scanner};
use crate::{
    label::{
        words::{ONLY_READ, SYSTEM_ONLY_READ, TYPES_WITH_FUNCTIONS, is_in},
        world::is_system,
    },
    sql::{Kind, Name},
};

impl Scanner<'_> {
    pub(super) fn call(&mut self, at: usize, name: Name) {
        if at > 0 && self.is_symbol(at - 1, ':') {
            if !self.is_function_of_a_type(at) {
                self.scan.findings.insert(Finding::UnknownFunction);
            }
            return;
        }
        if self.is_method(at) {
            self.scan.findings.insert(Finding::Method);
            return;
        }
        if is_system(&name) {
            if !is_in(SYSTEM_ONLY_READ, &name.name) {
                self.scan.findings.insert(Finding::UnknownFunction);
            }
            return;
        }
        if !name.is_plain() {
            self.scan.functions.insert(name);
            return;
        }
        if self.is_alias_with_columns(at) {
            self.name_of_a_query(at, name);
            return;
        }
        let is_defined = self.made_here.iter().any(|made| made.defined_at == at);
        let is_word = self.tokens[at].kind == Kind::Word;
        if is_word && name.name.eq_ignore_ascii_case("changetable") {
            // `changetable(changes orders, 0)`
            let table = self.name_at(at + 3);
            self.scan.sources.extend(table.map(|(table, _)| table));
        }
        if !is_defined && !(is_word && is_in(ONLY_READ, &name.name)) {
            self.scan.functions.insert(name);
        }
    }

    /// `geography::Point(…)`, but not the same with a schema, which is someone's own type.
    fn is_function_of_a_type(&self, at: usize) -> bool {
        let Some(place) = at.checked_sub(3) else {
            return false;
        };
        let has_schema = place > 0 && self.is_symbol(place - 1, '.');
        !has_schema && is_in(TYPES_WITH_FUNCTIONS, self.text(place))
    }

    /// `(select …).value(…)`, or a method of what a method gave. `select .dbo.tax(1)` is none.
    fn is_method(&self, at: usize) -> bool {
        let Some(value) = at.checked_sub(2).filter(|_| self.is_symbol(at - 1, '.')) else {
            return false;
        };
        self.is_symbol(value, ')') || self.tokens[value].kind == Kind::Variable
    }

    /// `from (values (1)) a (id)`. Elsewhere, a function can follow a `)`, as in `top (1) f(1)`.
    fn is_alias_with_columns(&self, at: usize) -> bool {
        let follows = self.word_before(at, &["as"]) || (at > 0 && self.is_symbol(at - 1, ')'));
        follows && self.frames.last() == Some(&Frame::Tables)
    }
}
