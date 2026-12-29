use std::collections::BTreeSet;

use super::words::{
    AFTER_TABLES, CHANGING, LOCKS, NOT_AN_ALIAS, NOT_IN_A_READ, ONLY_READ, REACH_OUTSIDE,
    TYPES_WITH_FUNCTIONS, XML_METHODS, is_in,
};
use crate::sql::{Kind, Name, NameReader, Token};

/// What the text of a statement says, before anyone asks the server what its names stand for.
#[derive(Debug, Default)]
pub(super) struct Scan {
    /// Tables and views, without the names that the statement makes itself.
    pub sources: BTreeSet<Name>,
    /// Functions that are not built in.
    pub functions: BTreeSet<Name>,
    pub aliases: Vec<(String, Name)>,
    /// Keywords that a query does not have, in lower case and in order.
    pub other_words: Vec<String>,
    pub findings: BTreeSet<Finding>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Finding {
    /// Something in it may mean anything.
    Unknown,
    ReachesOutside,
    /// A function that is neither built in nor in a schema, so that nobody can look it up.
    UnknownFunction,
    /// A method of a value looks like this, and so does a function in a schema.
    MayBeMethod,
    ReadsFiles,
    Locks,
    TakesFromSequence,
    /// Gives another answer each time.
    Changing,
}

pub(super) const EXECUTE_AS: &str = "execute as";

/// What is known about the tokens between two parentheses.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Frame {
    /// Such as the arguments of a function.
    #[default]
    Values,
    Query,
    /// In a list of tables, after one of them.
    Tables,
    /// The next name is one of a table.
    TableNext,
}

impl Frame {
    /// A keyword or a variable is there instead.
    fn without_table(self) -> Self {
        match self {
            Self::TableNext => Self::Tables,
            Self::Values | Self::Query | Self::Tables => self,
        }
    }
}

pub(super) struct Scanner<'a> {
    source: &'a str,
    tokens: &'a [Token],
    frames: Vec<Frame>,
    /// Names from `with a as (…)`.
    made_here: BTreeSet<String>,
    scan: Scan,
}

impl<'a> Scanner<'a> {
    pub(super) fn scan((source, tokens): (&'a str, &'a [Token])) -> Scan {
        let mut scanner = Self {
            source,
            tokens,
            frames: vec![Frame::default()],
            made_here: BTreeSet::new(),
            scan: Scan::default(),
        };
        scanner.find_names_made_here();
        let mut at = 0;
        while at < tokens.len() {
            at += scanner.take(at).max(1);
        }
        let made_here = scanner.made_here;
        let is_made_here =
            |name: &Name| name.schema.is_none() && made_here.contains(&name.name.to_lowercase());
        scanner.scan.sources.retain(|name| !is_made_here(name));
        scanner.scan
    }

    fn is(&self, at: usize, word: &str) -> bool {
        let token = self.tokens.get(at);
        token.is_some_and(|token| token.is(self.source, word))
    }

    fn is_symbol(&self, at: usize, symbol: char) -> bool {
        let token = self.tokens.get(at);
        token.is_some_and(|token| token.is_symbol(symbol))
    }

    fn text(&self, at: usize) -> &'a str {
        let token = self.tokens.get(at);
        token.map_or("", |token| token.text(self.source))
    }

    fn word_before(&self, at: usize, words: &[&str]) -> bool {
        let before = at.checked_sub(1).and_then(|at| self.tokens.get(at));
        before
            .is_some_and(|token| token.kind == Kind::Word && is_in(words, token.text(self.source)))
    }

    fn name_at(&self, at: usize) -> Option<(Name, usize)> {
        NameReader {
            source: self.source,
            tokens: self.tokens.get(at..)?,
        }
        .read()
    }

    /// `with a as (…), b (c) as (…)`
    fn find_names_made_here(&mut self) {
        if !self.is(0, "with") {
            return;
        }
        let mut at = 1;
        while let Some((name, used)) = self.name_at(at) {
            self.made_here.insert(name.name.to_lowercase());
            at += used;
            if self.is_symbol(at, '(') {
                at = self.after_parentheses(at);
            }
            if !self.is(at, "as") {
                return;
            }
            at = self.after_parentheses(at + 1);
            if !self.is_symbol(at, ',') {
                return;
            }
            at += 1;
        }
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

    /// How many tokens it took.
    fn take(&mut self, at: usize) -> usize {
        match self.tokens[at].kind {
            Kind::Unknown => {
                self.scan.findings.insert(Finding::Unknown);
                1
            }
            Kind::Symbol(symbol) => {
                self.symbol(symbol);
                1
            }
            Kind::Variable => {
                *self.top() = self.top().without_table();
                1
            }
            Kind::Word | Kind::Quoted => self.word(at),
            Kind::Text | Kind::Number => 1,
        }
    }

    fn top(&mut self) -> &mut Frame {
        if self.frames.is_empty() {
            self.frames.push(Frame::default());
        }
        let last = self.frames.len() - 1;
        &mut self.frames[last]
    }

    fn symbol(&mut self, symbol: char) {
        match symbol {
            '(' => {
                // `from (a join b on …)`, or a query, whose `select` ends the list.
                let inner = match self.top() {
                    Frame::TableNext => Frame::TableNext,
                    Frame::Values | Frame::Query | Frame::Tables => Frame::Values,
                };
                *self.top() = self.top().without_table();
                self.frames.push(inner);
            }
            ')' => {
                self.frames.pop();
            }
            ',' if *self.top() == Frame::Tables => *self.top() = Frame::TableNext,
            _ => {}
        }
    }

    fn word(&mut self, at: usize) -> usize {
        if self.tokens[at].kind == Kind::Word && self.keyword(at) {
            return 1;
        }
        let Some((name, used)) = self.name_at(at) else {
            self.scan.findings.insert(Finding::Unknown);
            return 1;
        };
        for part in at + 1..at + used {
            let word = self.text(part);
            if self.tokens[part].kind == Kind::Word && is_in(NOT_IN_A_READ, word) {
                self.scan.other_words.push(word.to_ascii_lowercase());
            }
        }
        let is_called = self.is_symbol(at + used, '(');
        let is_table = *self.top() == Frame::TableNext;
        *self.top() = self.top().without_table();
        if is_called {
            self.call(at, name);
            return used;
        }
        if !is_table {
            self.changing(&name);
            return used;
        }
        let alias = self.alias(at + used);
        if let Some((alias, _)) = &alias {
            self.scan.aliases.push((alias.clone(), name.clone()));
        }
        self.scan.sources.insert(name);
        used + alias.map_or(0, |(_, used)| used)
    }

    fn alias(&self, at: usize) -> Option<(String, usize)> {
        let skipped = usize::from(self.is(at, "as"));
        let token = self.tokens.get(at + skipped)?;
        let is_name = match token.kind {
            Kind::Quoted => true,
            Kind::Word => {
                let word = token.text(self.source);
                !is_in(AFTER_TABLES, word)
                    && !is_in(NOT_AN_ALIAS, word)
                    && !is_in(NOT_IN_A_READ, word)
            }
            Kind::Variable | Kind::Text | Kind::Number | Kind::Symbol(_) | Kind::Unknown => false,
        };
        let (name, used) = self.name_at(at + skipped).filter(|_| is_name)?;
        Some((name.name, skipped + used))
    }

    /// False for a name.
    fn keyword(&mut self, at: usize) -> bool {
        let word = self.text(at).to_ascii_lowercase();
        let is_table_next = match &*word {
            // Not `trim(a from b)`, nor `a is distinct from b`.
            "from" => {
                !self.word_before(at, &["distinct"])
                    && (self.frames.len() == 1 || *self.top() != Frame::Values)
            }
            "join" | "apply" | "using" => true,
            _ => false,
        };
        if is_table_next {
            *self.top() = Frame::TableNext;
            return true;
        }
        if is_in(AFTER_TABLES, &word) {
            *self.top() = Frame::Query;
        }
        self.finding(at, &word);
        if !is_reserved(&word) {
            return false;
        }
        *self.top() = self.top().without_table();
        if is_in(SEARCHES, &word)
            && let Some((table, _)) = self.name_at(at + 2)
        {
            self.scan.sources.insert(table);
        }
        if is_in(NOT_IN_A_READ, &word) {
            self.other_word(at, word);
        }
        true
    }

    fn finding(&mut self, at: usize, word: &str) {
        let finding = if is_in(REACH_OUTSIDE, word) {
            Finding::ReachesOutside
        } else if is_in(LOCKS, word) && self.is_hint(at) {
            Finding::Locks
        } else if word == "next" && self.is(at + 1, "value") && self.is(at + 2, "for") {
            Finding::TakesFromSequence
        } else if is_in(CHANGING, word) {
            Finding::Changing
        } else {
            return;
        };
        self.scan.findings.insert(finding);
    }

    /// `with (updlock, rowlock)`, or the old `from t (updlock)`.
    fn is_hint(&self, at: usize) -> bool {
        let is_between = |at: usize| {
            [',', ')', '(']
                .iter()
                .any(|symbol| self.is_symbol(at, *symbol))
                || self
                    .tokens
                    .get(at)
                    .is_some_and(|token| token.kind == Kind::Word)
        };
        at > 0 && is_between(at - 1) && is_between(at + 1)
    }

    fn other_word(&mut self, at: usize, word: String) {
        if self.belongs_in_a_read(at, &word) {
            return;
        }
        // How a module says whose rights it has.
        let is_as = matches!(&*word, "exec" | "execute") && self.is(at + 1, "as");
        let word = if is_as { EXECUTE_AS.to_owned() } else { word };
        self.scan.other_words.push(word);
    }

    fn belongs_in_a_read(&self, at: usize, word: &str) -> bool {
        match word {
            "merge" => self.is(at + 1, "join") || self.is(at + 1, "union"),
            // `offset 0 rows fetch next 5 rows only`
            "fetch" => self.word_before(at, &["row", "rows"]),
            // Into a variable, which ends with the batch.
            "insert" | "into" => {
                let next = if self.is(at + 1, "into") {
                    at + 2
                } else {
                    at + 1
                };
                let next = self.tokens.get(next);
                next.is_some_and(|token| token.kind == Kind::Variable)
            }
            "declare" | "set" => {
                let next = self.tokens.get(at + 1);
                next.is_some_and(|token| token.kind == Kind::Variable)
            }
            "print" => true,
            "bulk" => at > 1 && self.is(at - 2, "openrowset"),
            "use" => self.is(at + 1, "hint") || self.is(at + 1, "plan"),
            _ => false,
        }
    }

    fn changing(&mut self, name: &Name) {
        if name.schema.is_none() && is_in(CHANGING, &name.name) {
            self.scan.findings.insert(Finding::Changing);
        }
    }

    fn call(&mut self, at: usize, name: Name) {
        self.changing(&name);
        let is_word = self.tokens[at].kind == Kind::Word;
        let is_static = at > 1 && self.is_symbol(at - 1, ':');
        if is_static {
            // `::` follows a type.
            if !is_in(TYPES_WITH_FUNCTIONS, self.text(at.saturating_sub(3))) {
                self.scan.findings.insert(Finding::UnknownFunction);
            }
            return;
        }
        // `(select …).value(…)`, or a method of what a method gave.
        if at > 0 && self.is_symbol(at - 1, '.') {
            self.scan.findings.insert(Finding::MayBeMethod);
            return;
        }
        let Some(schema) = &name.schema else {
            let is_alias = self.word_before(at, &["as"]) || (at > 0 && self.is_symbol(at - 1, ')'));
            let is_made_here = self.made_here.contains(&name.name.to_lowercase());
            if !is_alias && !is_made_here && !(is_word && is_in(ONLY_READ, &name.name)) {
                self.scan.functions.insert(name);
            }
            return;
        };
        if schema.eq_ignore_ascii_case("sys") {
            if name.name.to_ascii_lowercase().contains("file") {
                self.scan.findings.insert(Finding::ReadsFiles);
            }
            return;
        }
        if XML_METHODS.contains(&&*name.name) {
            self.scan.findings.insert(Finding::MayBeMethod);
            return;
        }
        self.scan.functions.insert(name);
    }
}

/// Whether it is no name without quotes.
pub(crate) fn is_reserved(word: &str) -> bool {
    [NOT_IN_A_READ, AFTER_TABLES, NOT_AN_ALIAS, OTHER_KEYWORDS]
        .iter()
        .any(|words| is_in(words, word))
}

/// Functions whose first argument is a table.
const SEARCHES: &[&str] = &[
    "containstable",
    "freetexttable",
    "semantickeyphrasetable",
    "semanticsimilaritydetailstable",
    "semanticsimilaritytable",
];

/// The other reserved words. None of them is a name without quotes.
const OTHER_KEYWORDS: &[&str] = &[
    "all",
    "and",
    "any",
    "as",
    "asc",
    "between",
    "browse",
    "by",
    "cascade",
    "case",
    "clustered",
    "coalesce",
    "collate",
    "column",
    "compute",
    "constraint",
    "contains",
    "containstable",
    "convert",
    "current",
    "current_date",
    "current_time",
    "current_timestamp",
    "current_user",
    "database",
    "desc",
    "distinct",
    "distributed",
    "double",
    "else",
    "end",
    "escape",
    "exists",
    "external",
    "file",
    "fillfactor",
    "foreign",
    "freetext",
    "freetexttable",
    "function",
    "holdlock",
    "identity",
    "identitycol",
    "in",
    "is",
    "key",
    "like",
    "national",
    "nonclustered",
    "not",
    "null",
    "nullif",
    "of",
    "off",
    "offsets",
    "opendatasource",
    "openquery",
    "openrowset",
    "openxml",
    "or",
    "over",
    "percent",
    "plan",
    "precision",
    "primary",
    "public",
    "read",
    "references",
    "restrict",
    "rowcount",
    "rowguidcol",
    "rule",
    "schema",
    "semantickeyphrasetable",
    "semanticsimilaritydetailstable",
    "semanticsimilaritytable",
    "session_user",
    "some",
    "system_user",
    "table",
    "then",
    "to",
    "top",
    "try_convert",
    "tsequal",
    "unique",
    "user",
    "varying",
    "view",
    "within",
];
