use std::collections::{BTreeSet, HashMap};

use datawicket_core::catalog::{ObjectKind, ObjectRef};

use super::scan::{EXECUTE_AS, Finding, Scan, Scanner};
use crate::sql::{Name, NameReader, tokens};

/// What names stand for, as the server says.
#[derive(Debug, Default)]
pub(crate) struct World {
    pub database: String,
    pub schema: String,
    /// Also the names that nothing was found for.
    pub known: HashMap<Name, Option<Found>>,
}

#[derive(Debug, Clone)]
pub(crate) struct Found {
    pub sort: Sort,
    pub path: Vec<String>,
    /// How it was made. `None` when this user may not see that.
    pub definition: Option<String>,
    /// Triggers that would run when its rows change.
    pub has_triggers: bool,
    /// Rows of other tables would change with its own.
    pub has_cascades: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Sort {
    Table,
    View,
    /// Written in T-SQL.
    Function,
    Synonym(String),
    /// Such as a function from an assembly.
    Other,
}

/// How sure it is that a name only reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Certainty {
    OnlyReads,
    /// Most likely, but nobody could look.
    Unclear,
    MayDoAnything,
}

impl World {
    pub(super) fn found(&self, name: &Name) -> Option<&Found> {
        self.known.get(name).and_then(Option::as_ref)
    }

    /// Follows a synonym to what it stands for.
    fn resolved(&self, name: &Name) -> Option<&Found> {
        let found = self.found(name)?;
        match &found.sort {
            Sort::Synonym(_) => self.found(&found.stands_for()?),
            Sort::Table | Sort::View | Sort::Function | Sort::Other => Some(found),
        }
    }

    /// Something that is not there is taken for a table.
    pub(super) fn object(&self, name: &Name) -> ObjectRef {
        let unresolved = || {
            let database = name.database.as_ref().unwrap_or(&self.database);
            let schema = name.schema.as_ref().unwrap_or(&self.schema);
            let server = name.server.iter().cloned();
            let path = [database, schema, &name.name].map(Clone::clone);
            (ObjectKind::Table, server.chain(path).collect())
        };
        let (kind, path) = self.resolved(name).map_or_else(unresolved, |found| {
            (found.sort.object_kind(), found.path.clone())
        });
        ObjectRef { kind, path }
    }

    pub(super) fn is_table_or_view(&self, name: &Name) -> bool {
        let found = self.resolved(name);
        found.is_some_and(|found| matches!(found.sort, Sort::Table | Sort::View))
    }

    /// Whether this verb changes something besides the table too.
    pub(super) fn has_side_effects(&self, name: &Name, verb: &str) -> bool {
        if name.is_temporary() {
            return false;
        }
        name.server.is_some()
            || self.resolved(name).is_none_or(|found| {
                found.sort != Sort::Table
                    || found.has_triggers
                    || (found.has_cascades && verb != "insert")
            })
    }

    /// Also looks inside the views and functions that a query uses.
    pub(super) fn certainty(&self, scan: &Scan) -> Certainty {
        self.certainty_of(scan, &mut BTreeSet::new())
    }

    fn certainty_of(&self, scan: &Scan, seen: &mut BTreeSet<Name>) -> Certainty {
        let from_text = scan.findings.iter().map(|finding| finding.certainty());
        let from_text = from_text.max().unwrap_or(Certainty::OnlyReads);
        let names = scan.sources.iter().chain(&scan.functions);
        names.fold(from_text, |certainty, name| {
            certainty.max(self.certainty_of_name(name, seen))
        })
    }

    fn certainty_of_name(&self, name: &Name, seen: &mut BTreeSet<Name>) -> Certainty {
        if name.is_temporary() || is_system(name) || !seen.insert(name.clone()) {
            return Certainty::OnlyReads;
        }
        if name.server.is_some() {
            return Certainty::Unclear;
        }
        let Some(known) = self.known.get(name) else {
            return Certainty::MayDoAnything;
        };
        let Some(found) = known else {
            // A query cannot use what is not there, except a method of a value.
            return match name.schema {
                Some(_) => Certainty::Unclear,
                None => Certainty::OnlyReads,
            };
        };
        match (&found.sort, &found.definition) {
            (Sort::Table, _) => Certainty::OnlyReads,
            (Sort::Synonym(_), _) => match found.stands_for() {
                Some(base) => self.certainty_of_name(&base, seen),
                None => Certainty::MayDoAnything,
            },
            (Sort::View, None) => Certainty::Unclear,
            (Sort::View | Sort::Function, Some(_)) => self.certainty_of_module(found, seen),
            (Sort::Function, None) | (Sort::Other, _) => Certainty::MayDoAnything,
        }
    }

    fn certainty_of_module(&self, found: &Found, seen: &mut BTreeSet<Name>) -> Certainty {
        let scan = found.scan();
        // The server lets a function change nothing but its own variables. It can only do more
        // through a procedure from outside the server, or on another server.
        let executes = scan
            .other_words
            .iter()
            .any(|word| word.starts_with("exec") && word != EXECUTE_AS);
        match executes {
            true => Certainty::MayDoAnything,
            false => self.certainty_of(&scan, seen),
        }
    }
}

impl Finding {
    fn certainty(self) -> Certainty {
        match self {
            Self::Unknown | Self::ReachesOutside | Self::UnknownFunction | Self::ReadsFiles => {
                Certainty::MayDoAnything
            }
            Self::MayBeMethod => Certainty::Unclear,
            Self::Locks | Self::TakesFromSequence | Self::Changing => Certainty::OnlyReads,
        }
    }
}

impl Found {
    fn stands_for(&self) -> Option<Name> {
        let Sort::Synonym(base) = &self.sort else {
            return None;
        };
        let (name, _) = NameReader {
            source: base,
            tokens: &tokens(base),
        }
        .read()?;
        self.seen_from_here(&name).into_iter().next()
    }

    fn scan(&self) -> Scan {
        let source = self.definition.as_deref().unwrap_or_default();
        let scan = Scanner::scan((source, &tokens(source)));
        let here = |names: &BTreeSet<Name>| {
            let names = names.iter().flat_map(|name| self.seen_from_here(name));
            names.collect()
        };
        Scan {
            sources: here(&scan.sources),
            functions: here(&scan.functions),
            ..scan
        }
    }

    /// Without a schema, the server looks in the one of the module and then in `dbo`.
    fn seen_from_here(&self, name: &Name) -> Vec<Name> {
        let [database, schema, _] = self.path.as_slice() else {
            return vec![];
        };
        if name.is_temporary() || name.server.is_some() {
            return vec![name.clone()];
        }
        let within = |schema: &str| Name {
            database: Some(name.database.as_ref().unwrap_or(database).clone()),
            schema: Some(schema.to_owned()),
            ..name.clone()
        };
        match &name.schema {
            Some(schema) => vec![within(schema)],
            None => vec![within(schema), within("dbo")],
        }
    }

    /// The names to look up next, to know what this does.
    pub(crate) fn uses(&self) -> BTreeSet<Name> {
        if let Some(base) = self.stands_for() {
            return BTreeSet::from([base]);
        }
        match self.sort {
            Sort::View | Sort::Function => {
                let scan = self.scan();
                scan.sources.into_iter().chain(scan.functions).collect()
            }
            Sort::Table | Sort::Synonym(_) | Sort::Other => BTreeSet::new(),
        }
    }
}

impl Sort {
    fn object_kind(&self) -> ObjectKind {
        match self {
            Self::View => ObjectKind::View,
            Self::Function | Self::Other => ObjectKind::Function,
            Self::Table | Self::Synonym(_) => ObjectKind::Table,
        }
    }
}

/// What comes with the server only reads. Functions that read files are found by their names.
pub(crate) fn is_system(name: &Name) -> bool {
    let schema = name.schema.as_deref().unwrap_or_default();
    ["sys", "information_schema"]
        .iter()
        .any(|system| schema.eq_ignore_ascii_case(system))
}
