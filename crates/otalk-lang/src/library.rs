//! Standard library metadata (functions, UI elements, built-in kinds, and events) shared by the
//! compiler, runtime, and guide.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use crate::ast::{Expr, Sort, TypeExpr, TypeKind};
use crate::parse::{parse, parse_params, parse_type};
use crate::types::{Enum, Field, Record, Type, Types};

pub const PRELUDE: &str = include_str!("prelude.otalk");
const LIBRARY: &str = include_str!("library.txt");
const ELEMENTS: &str = include_str!("elements.txt");

pub struct Param {
    pub name: Arc<str>,
    pub ty: Type,
    pub default: Option<Expr>,
}

pub struct Entry {
    /// Runtime dispatch key (such as `"List.map"` or `"check screen.has"`).
    pub key: String,
    /// Earliest host API that accepts this signature.
    pub since: u32,
    /// Declared capability checked before calling the host.
    pub permission: Option<&'static str>,
    pub sort: Sort,
    /// True if this method mutates its receiver in place.
    pub changes: bool,
    /// Receiver type for methods, or `None` for free functions.
    pub on: Option<Type>,
    pub module: Option<Arc<str>>,
    pub name: Arc<str>,
    /// True for zero-argument properties accessed without parentheses (such as `list.count`).
    pub property: bool,
    pub params: Vec<Param>,
    pub result: Type,
    pub topic: usize,
    pub signature: &'static str,
    pub doc: &'static str,
}

/// A task launched by an action starts asynchronously. Direct calls use
/// the contexts below. The checker and the operation browser share them.
pub fn contexts(sort: Sort) -> &'static [Sort] {
    match sort {
        Sort::Fn => &[Sort::Fn, Sort::View, Sort::Action, Sort::Task, Sort::Check],
        Sort::Action => &[Sort::Action, Sort::Task],
        Sort::Task => &[Sort::Task],
        Sort::View => &[Sort::View],
        Sort::Check => &[Sort::Check],
    }
}

pub struct ElementArg {
    pub name: Arc<str>,
    pub ty: Type,
    pub doc: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Children {
    None,
    View,
}

pub struct Element {
    pub name: Arc<str>,
    /// Element-specific arguments first (in positional order), followed by common layout arguments.
    pub args: Vec<ElementArg>,
    pub own: usize,
    pub children: Children,
    pub signature: &'static str,
    pub doc: &'static str,
}

impl Element {
    pub fn required(&self) -> &'static [&'static str] {
        match &*self.name {
            "Text" | "Span" => &["content"],
            "Icon" => &["icon"],
            "Title" => &["text"],
            "Check" | "Switch" => &["on"],
            "Choices" => &["options", "chosen", "change"],
            "Field" | "Editor" => &["text"],
            "Slider" => &["value"],
            "Rows" => &["count", "height", "row"],
            "Table" => &["rows", "columns", "cell"],
            "Bar" => &["share"],
            _ => &[],
        }
    }
    pub fn arg(&self, name: &str) -> Option<usize> {
        self.args.iter().position(|a| &*a.name == name)
    }
}

pub struct EventInfo {
    pub reads_kind: bool,
    pub name: &'static str,
    pub params: Vec<Type>,
    pub signature: &'static str,
    pub doc: &'static str,
}

/// A shared-kind query has the same parameters for every provider.
/// Replace `Kind` with the declared kind name in the author guide.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Query {
    All,
    Where,
    Find,
    Count,
    Get,
    Whole,
    Between,
}

pub struct ProviderMethod {
    pub name: &'static str,
    pub query: Query,
    pub doc: &'static str,
}

impl ProviderMethod {
    pub fn available(&self, timed: bool) -> bool {
        timed || !matches!(self.query, Query::Between | Query::Whole)
    }
    /// Each argument has a name, concrete type and optional flag.
    pub fn arguments(&self, kind: u16) -> Vec<(&'static str, Type, bool)> {
        let test = Type::Fn([Type::Record(kind)].into(), Arc::new(Type::Bool));
        match self.query {
            Query::All => vec![],
            Query::Where | Query::Find => vec![("test", test, false)],
            Query::Count => vec![("test", test, true)],
            Query::Get | Query::Whole => vec![("id", Type::Id(kind), false)],
            Query::Between => vec![("from", Type::Time, false), ("to", Type::Time, false), ("where", test, true)],
        }
    }
    pub fn result(&self, kind: u16) -> Type {
        match self.query {
            Query::All | Query::Where | Query::Between => Type::list(Type::Record(kind)),
            Query::Find | Query::Get | Query::Whole => Type::option(Type::Record(kind)),
            Query::Count => Type::Int,
        }
    }
}

const QUERIES: &[ProviderMethod] = &[
    ProviderMethod { name: "all", query: Query::All, doc: "Read all visible records." },
    ProviderMethod { name: "where", query: Query::Where, doc: "Keep records that satisfy the predicate." },
    ProviderMethod { name: "filter", query: Query::Where, doc: "Alias of `where`." },
    ProviderMethod { name: "find", query: Query::Find, doc: "Read the first match, or `none`." },
    ProviderMethod { name: "first", query: Query::Find, doc: "Alias of `find`." },
    ProviderMethod { name: "count", query: Query::Count, doc: "Count visible records, optionally filtered." },
    ProviderMethod { name: "get", query: Query::Get, doc: "Read a record by ID, or return `none`." },
    ProviderMethod { name: "whole", query: Query::Whole, doc: "Read the original series for an occurrence. Requires a start time." },
    ProviderMethod { name: "between", query: Query::Between, doc: "Read records overlapping the interval. Requires a start time." },
];

pub struct Library {
    pub queries: &'static [ProviderMethod],
    pub types: Types,
    /// Default field expressions for built-in records.
    pub defaults: Vec<(u16, u16, Expr)>,
    pub topics: Vec<&'static str>,
    pub entries: Vec<Entry>,
    pub free: HashMap<Arc<str>, Vec<usize>>,
    pub modules: HashMap<Arc<str>, HashMap<Arc<str>, Vec<usize>>>,
    pub methods: HashMap<Arc<str>, Vec<usize>>,
    pub elements: Vec<Element>,
    pub every: Vec<(&'static str, &'static str, &'static str)>,
    pub stack: Vec<(&'static str, &'static str, &'static str)>,
    pub events: Vec<EventInfo>,
}

const EVENTS: &[(&str, &str, &str)] = &[
    ("open", "", "The app was just opened, or was opened again while it had no window"),
    ("close", "", "The app is about to be closed"),
    ("updated", "", "A new version of the app replaced the running one, for example after a value in its spec was picked"),
    ("frame", "Num", "Before every frame, with the seconds since the last one. Add `when …` so it stops while nothing moves"),
    ("every", "", "At a regular interval, as in `on every 5s { … }`"),
    ("key", "Key", "A key was pressed and no element handled it"),
    ("key_up", "Key", "A key was released"),
    ("copy", "", "The user copied, with Ctrl+C or from a menu, and no field has a selection. Respond with `clipboard.put(…)`"),
    ("cut", "", "The same for Ctrl+X. Remove what you put on the clipboard"),
    ("paste", "Clip", "The user pasted, and no field has the focus. Provides the clipboard contents"),
    ("undo", "", "The user chose undo, with Ctrl+Z or from a menu, and no field has anything to undo"),
    ("redo", "", "The user chose redo, with Ctrl+Shift+Z, Ctrl+Y or from a menu"),
    ("focus", "", "The window became active"),
    ("blur", "", "Another window became active, or this one was turned over"),
    ("changed", "Thing", "Another app or the user added or changed an item of this kind, as in `on changed Event(e)`"),
    ("deleted", "Thing", "Another app or the user deleted an item of this kind, as in `on deleted Event(e)`"),
    ("drop", "List<File>", "The user dropped files on the window, or chose them"),
    (
        "open_file",
        "File",
        "A file of a type listed in `opens` should be opened, as in `opens \"txt\"`. The app may read it \
         and save changes to it",
    ),
];

/// Canonical key names recognized by `on key` and checks.
pub const KEYS: &[&str] = &[
    "Left",
    "Right",
    "Up",
    "Down",
    "Space",
    "Enter",
    "Escape",
    "Tab",
    "Backspace",
    "Delete",
    "Home",
    "End",
    "PageUp",
    "PageDown",
    "Insert",
    "Shift",
    "Ctrl",
    "Alt",
    "F1",
    "F2",
    "F3",
    "F4",
    "F5",
    "F6",
    "F7",
    "F8",
    "F9",
    "F10",
    "F11",
    "F12",
    "Print",
    "VolumeUp",
    "VolumeDown",
    "VolumeMute",
    "BrightnessUp",
    "BrightnessDown",
    "Play",
    "Next",
    "Previous",
];

pub fn key_name(name: &str) -> Option<&'static str> {
    KEYS.iter().find(|k| **k == name).copied()
}

/// Maps common key-name aliases from other platforms to canonical Olo key names.
pub fn meant_key(name: &str) -> Option<&'static str> {
    Some(match name {
        "ArrowLeft" | "left" => "Left",
        "ArrowRight" | "right" => "Right",
        "ArrowUp" | "up" => "Up",
        "ArrowDown" | "down" => "Down",
        " " | "space" | "Spacebar" => "Space",
        "Return" | "enter" => "Enter",
        "Esc" | "escape" | "esc" => "Escape",
        _ => return None,
    })
}

pub fn library() -> &'static Library {
    static LIB: OnceLock<Library> = OnceLock::new();
    LIB.get_or_init(build)
}

/// Resolves a parsed `TypeExpr` into a concrete `Type`.
pub fn resolve(types: &Types, t: &TypeExpr) -> Result<Type, String> {
    match &t.kind {
        TypeKind::Option(t) => Ok(Type::option(resolve(types, t)?)),
        TypeKind::Pair(all) => {
            let all: Vec<Type> = all.iter().map(|t| resolve(types, t)).collect::<Result<_, _>>()?;
            let name = types.pair_name(&all);
            types.record(&name).map(Type::Record).ok_or_else(|| format!("There is no type {name} here."))
        }
        TypeKind::Fn(p, r) => {
            let p: Result<Vec<_>, _> = p.iter().map(|t| resolve(types, t)).collect();
            Ok(Type::Fn(p?.into(), Arc::new(resolve(types, r)?)))
        }
        TypeKind::Named(n, args) => {
            let count = |want: usize| {
                if args.len() == want {
                    Ok(())
                } else {
                    Err(match want {
                        0 => format!("`{}` takes no type in `<…>`.", &**n),
                        1 => format!("Say what `{0}` holds, as in `{0}<Text>`.", &**n),
                        _ => "A map needs two types, as in `Map<Text, Int>`.".to_string(),
                    })
                }
            };
            let plain = |t: Type| count(0).map(|()| t);
            match &**n {
                "Int" => plain(Type::Int),
                "Num" => plain(Type::Num),
                "Text" => plain(Type::Text),
                "Bool" => plain(Type::Bool),
                "Time" => plain(Type::Time),
                "Date" => plain(Type::Date),
                "Duration" => plain(Type::Duration),
                "Color" => plain(Type::Color),
                "Picture" => plain(Type::Picture),
                "File" => plain(Type::File),
                "Json" => plain(Type::Json),
                "Nothing" => plain(Type::Nothing),
                "View" => plain(Type::View),
                "List" => {
                    count(1)?;
                    Ok(Type::list(resolve(types, &args[0])?))
                }
                "Option" => {
                    count(1)?;
                    Ok(Type::option(resolve(types, &args[0])?))
                }
                "Map" => {
                    count(2)?;
                    Ok(Type::Map(Arc::new(resolve(types, &args[0])?), Arc::new(resolve(types, &args[1])?)))
                }
                "Id" => {
                    count(1)?;
                    match resolve(types, &args[0])? {
                        Type::Record(i) if types.records[i as usize].shared => Ok(Type::Id(i)),
                        _ => Err("`Id<…>` is for a kind in your data, such as `Id<Event>`.".into()),
                    }
                }
                name => {
                    if let Some(i) = types.record(name) {
                        return plain(Type::Record(i));
                    }
                    if let Some(i) = types.enumeration(name) {
                        return plain(Type::Enum(i));
                    }
                    let mut c = name.chars();
                    match (c.next(), c.next()) {
                        (Some(v @ ('T' | 'U' | 'K' | 'V' | 'N')), None) => Ok(Type::Var(v)),
                        _ => Err(format!("There is no type called `{name}`.")),
                    }
                }
            }
        }
    }
}

pub const TYPE_NAMES: &[&str] = &["Int", "Num", "Text", "Bool", "Time", "Date", "Duration", "Color", "Picture", "File", "Json", "List", "Map", "Id"];

fn base_types() -> (Types, Vec<(u16, u16, Expr)>) {
    let source = PRELUDE;
    let (file, problems) = parse(source);
    assert!(problems.is_empty(), "{}", crate::problem::show_all(&problems, source));
    let mut types = Types::default();
    for r in file.kinds.iter().chain(&file.records) {
        types.records.push(Record { name: r.name.text.clone(), own: true, ..Default::default() });
    }
    for (i, _) in file.kinds.iter().enumerate() {
        types.records[i].shared = true;
    }
    for e in &file.enums {
        types.enums.push(Enum { name: e.name.text.clone(), cases: Vec::new(), own: true });
    }
    let mut defaults = Vec::new();
    for (i, r) in file.kinds.iter().chain(&file.records).enumerate() {
        let mut fields = Vec::new();
        for (j, f) in r.fields.iter().enumerate() {
            let ty = resolve(&types, &f.ty).unwrap_or_else(|e| panic!("{}: {e}", &*r.name));
            if let Some(d) = &f.default {
                defaults.push((i as u16, j as u16, d.clone()));
            }
            fields.push(Field { name: f.name.text.clone(), ty, default: f.default.as_ref().map(|_| u32::MAX), about: f.about.clone(), extra: false });
        }
        if types.records[i].shared {
            fields.extend(hidden_fields(i as u16));
        }
        types.records[i].fields = fields;
    }
    for (i, e) in file.enums.iter().enumerate() {
        types.enums[i].cases = e.cases.iter().map(|(n, _)| (n.text.clone(), Vec::new())).collect();
    }
    for (i, r) in file.kinds.iter().enumerate() {
        let rules = r.rules.iter().map(|r| {
            let kind = &types.records[i];
            crate::rules::check(r, &types, kind, source).unwrap_or_else(|p| panic!("{}: {p:?}", &*kind.name))
        });
        types.records[i].rules = rules.collect();
    }
    (types, defaults)
}

pub fn hidden_fields(kind: u16) -> [Field; 2] {
    [
        Field { name: "id".into(), ty: Type::Id(kind), default: Some(u32::MAX), about: None, extra: false },
        Field { name: "waiting".into(), ty: Type::Bool, default: Some(u32::MAX), about: None, extra: false },
    ]
}

fn split_doc(line: &'static str) -> (&'static str, &'static str) {
    line.split_once(" | ").unwrap_or_else(|| panic!("no description: {line}"))
}

fn build() -> Library {
    let (types, defaults) = base_types();
    let mut lib = Library {
        queries: QUERIES,
        types,
        defaults,
        topics: Vec::new(),
        entries: Vec::new(),
        free: HashMap::new(),
        modules: HashMap::new(),
        methods: HashMap::new(),
        elements: Vec::new(),
        every: Vec::new(),
        stack: Vec::new(),
        events: Vec::new(),
    };
    for line in LIBRARY.lines().filter(|l| !l.is_empty()) {
        if let Some(t) = line.strip_prefix("# ") {
            lib.topics.push(t);
            continue;
        }
        let (signature, doc) = split_doc(line);
        let (mut sort, mut changes, mut rest) = (Sort::Fn, false, signature);
        if let Some((word, r)) = signature.split_once(' ') {
            let known = match word {
                "fn" => Some(Sort::Fn),
                "action" => Some(Sort::Action),
                "task" => Some(Sort::Task),
                "check" => Some(Sort::Check),
                "mut" => {
                    changes = true;
                    Some(Sort::Fn)
                }
                _ => None,
            };
            if let Some(s) = known {
                (sort, rest) = (s, r);
            }
        }
        let paren = rest.find('(');
        let head = &rest[..paren.unwrap_or(rest.len()).min(rest.find(" ->").unwrap_or(rest.len()))];
        let property = paren.is_none_or(|p| p > head.len());
        let tail = &rest[head.len()..];
        let (on, name) = match head.rsplit_once('.') {
            Some((a, b)) => (Some(a), b),
            None => (None, head),
        };
        let (params, result) = if property {
            let ty = parse_type(tail.trim_start_matches(" -> ")).unwrap_or_else(|p| panic!("{line}: {}", p.say));
            (Vec::new(), Some(ty))
        } else {
            parse_params(tail).unwrap_or_else(|p| panic!("{line}: {}", p.say))
        };
        let real = |t: &TypeExpr| resolve(&lib.types, t).unwrap_or_else(|e| panic!("{line}: {e}"));
        let result = result.as_ref().map_or(Type::Nothing, real);
        let params = params.iter().map(|p| Param { name: p.name.text.clone(), ty: real(&p.ty), default: p.default.clone() });
        let params: Vec<Param> = params.collect();
        let id = lib.entries.len();
        let name: Arc<str> = name.into();
        let (mut module, mut receiver, mut key) = (None, None, name.to_string());
        match on {
            Some(m) if m.starts_with(|c: char| c.is_lowercase()) => {
                let m: Arc<str> = m.into();
                lib.modules.entry(m.clone()).or_default().entry(name.clone()).or_default().push(id);
                key = format!("{m}.{name}");
                module = Some(m);
            }
            Some(t) => {
                let t = parse_type(t).unwrap_or_else(|p| panic!("{line}: {}", p.say));
                receiver = Some(real(&t));
                let TypeKind::Named(n, _) = &t.kind else { panic!("{line}") };
                key = format!("{}.{name}", &**n);
                lib.methods.entry(name.clone()).or_default().push(id);
            }
            None => lib.free.entry(name.clone()).or_default().push(id),
        }
        // Allow overloaded signatures with the same name on one type (such as `sorted` and
        // `sorted(by:)`).
        if sort == Sort::Check {
            key = format!("check {key}");
        }
        if lib.entries.iter().any(|e: &Entry| e.key == key) {
            key = format!("{key} {}", params.first().map_or("", |p| &p.name));
        }
        assert!(!lib.entries.iter().any(|e| e.key == key), "{key} is in the library twice");
        lib.entries.push(Entry {
            permission: match key.as_str() {
                "notify" => Some("notices"),
                "copy" | "clipboard.put" => Some("clipboard"),
                _ => None,
            },
            since: 1,
            key,
            sort,
            changes,
            on: receiver,
            module,
            name,
            property,
            params,
            result,
            topic: lib.topics.len() - 1,
            signature,
            doc,
        });
    }
    let mut part = "";
    for line in ELEMENTS.lines().filter(|l| !l.is_empty()) {
        if let Some(t) = line.strip_prefix("# ") {
            part = t;
            continue;
        }
        let (signature, doc) = split_doc(line);
        if part != "elements" {
            let (name, ty) = signature.split_once(": ").expect("name: type");
            if part == "every" { &mut lib.every } else { &mut lib.stack }.push((name, ty, doc));
            continue;
        }
        let (name, rest) = signature.split_once('(').expect("(");
        let (args, after) = rest.rsplit_once(')').expect(")");
        let children = match after.trim() {
            "" => Children::None,
            "{ }" => Children::View,
            _ => panic!("{line}"),
        };
        let mut list: Vec<ElementArg> = Vec::new();
        let mut put = |name: &str, ty: &str, doc: &'static str, own: bool| {
            let t = parse_type(ty).unwrap_or_else(|p| panic!("{line}: {}", p.say));
            let ty = resolve(&lib.types, &t).unwrap_or_else(|e| panic!("{line}: {e}"));
            // Element-specific argument definitions override shared common element arguments.
            if own || !list.iter().any(|a| &*a.name == name) {
                list.push(ElementArg { name: name.into(), ty, doc });
            }
        };
        let mut own = 0;
        let plain = args.replace("..stack", "");
        for a in split_args(&plain) {
            let (name, ty) = a.split_once(": ").expect("name: type");
            put(name, ty, "", true);
            own += 1;
        }
        if args.contains("..stack") {
            for (n, t, d) in &lib.stack {
                put(n, t, d, false);
            }
        }
        for (n, t, d) in &lib.every {
            put(n, t, d, false);
        }
        lib.elements.push(Element { name: name.into(), args: list, own, children, signature, doc });
    }
    for (name, params, doc) in EVENTS {
        let reads_kind = *params == "Thing";
        let params = match *params {
            "" | "Thing" => Vec::new(),
            t => vec![resolve(&lib.types, &parse_type(t).expect("a type")).expect("a type")],
        };
        lib.events.push(EventInfo { reads_kind, name, params, signature: name, doc });
    }
    lib
}

/// Splits a comma-separated signature list at top-level commas outside parentheses/brackets.
fn split_args(s: &str) -> Vec<&str> {
    let (mut out, mut depth, mut from) = (Vec::new(), 0, 0);
    for (i, c) in s.char_indices() {
        match c {
            '(' | '<' => depth += 1,
            ')' => depth -= 1,
            // Ignore `>` when part of a `->` return-type arrow.
            '>' if !s[..i].ends_with('-') => depth -= 1,
            ',' if depth == 0 => {
                out.push(s[from..i].trim());
                from = i + 1;
            }
            _ => {}
        }
    }
    out.push(s[from..].trim());
    out.retain(|a| !a.is_empty());
    out
}

/// Maps familiar method/function names from other languages to their Olo equivalents for fix
/// suggestions.
pub fn alias(name: &str) -> Option<&'static str> {
    Some(match name {
        "length" | "len" | "size" | "isize" => "count",
        "append" | "push" | "push_back" => "add",
        "extend" | "append_all" => "add_all",
        "isEmpty" | "empty" => "is_empty",
        "where" | "filtered" | "select" | "keep" => "filter",
        "first_where" | "firstWhere" => "find",
        "find_index" | "findIndex" | "first_index" | "firstIndex" => "position",
        "includes" | "has" | "contains_key" | "containsKey" | "has_key" => "contains",
        "indexOf" | "index" => "index_of",
        "sort" | "sort_by" | "sorted_by" | "sortBy" | "order_by" => "sorted",
        "reverse" | "rev" => "reversed",
        "joined" => "join",
        "flatMap" | "flatten" => "flat_map",
        "fold" | "foldl" | "inject" => "reduce",
        "group_by" | "groupBy" | "grouped" => "group",
        "distinct" | "deduplicated" | "uniq" => "unique",
        "toInt" | "to_int" | "as_int" | "parse_int" | "int_value" => "int",
        "toNum" | "to_num" | "to_float" | "toDouble" | "parse_float" => "num",
        "to_lower" | "lowercase" | "lowercased" | "toLowerCase" | "to_lowercase" => "lower",
        "to_upper" | "uppercase" | "uppercased" | "toUpperCase" | "to_uppercase" => "upper",
        "capitalize" | "title_case" => "capitalized",
        "trimmed" | "strip" => "trim",
        "startsWith" | "hasPrefix" | "has_prefix" => "starts_with",
        "endsWith" | "hasSuffix" | "has_suffix" => "ends_with",
        "substring" | "sub" | "substr" => "slice",
        "repeat" | "times" => "repeated",
        "pad_start" | "pad_left" | "padStart" => "pad",
        "format" | "formatted" | "strftime" | "toString" | "to_text" => "show",
        "toISOString" | "to_iso" | "isoformat" | "iso8601" => "iso",
        "to_fixed" | "toFixed" | "decimals" => "fixed",
        "remove_at" | "removeAt" | "delete_at" => "remove",
        "remove_where" | "removeAll" | "retain" => "remove_all",
        "remove_last" | "removeLast" | "pop_back" => "pop",
        "characters" | "chars_list" => "chars",
        "day_of_week" | "dayOfWeek" => "weekday",
        "add_days" | "adding" => "plus",
        "opacity" | "with_alpha" => "alpha",
        "lerp" => "mix",
        "max_by" | "maxBy" => "max",
        "min_by" | "minBy" => "min",
        "sum_by" | "sumBy" | "sum_of" => "sum",
        "prefix" | "limit" => "take",
        "suffix" | "skip" | "dropping" => "drop",
        "every" => "all",
        "some" | "exists" => "any",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writing_to_the_clipboard_requires_an_explicit_reason() {
        use crate::{Inputs, access::Access, compile};

        for write in [r#"copy("Entry")"#, r#"clipboard.put(Clip(text: "Entry"))"#] {
            let app = format!("app Hours {{ on copy {{ {write} }} view {{ Text(\"Entry\") }} }}");
            let failed = compile(Inputs { app: &app, ..Default::default() }).unwrap_err();
            assert!(failed.show().contains("needs clipboard because"));
            let app = app.replace("on copy", "needs clipboard because \"Copy the selected entry\"\non copy");
            let program = compile(Inputs { app: &app, ..Default::default() }).unwrap_or_else(|e| panic!("{}", e.show()));
            assert_eq!(program.needs.len(), 1);
            assert_eq!(program.needs[0].access, Access::Plain("clipboard".into()));
        }
    }

    #[test]
    fn tables_are_well_formed() {
        let lib = library();
        assert!(lib.entries.len() > 150);
        for element in &lib.elements {
            assert!(element.required().iter().all(|n| element.arg(n).is_some()));
        }
        let press = &lib.elements.iter().find(|e| &*e.name == "Button").unwrap();
        assert_eq!(&*press.args[0].name, "label");
        assert!(press.arg("press").is_some());
        assert!(lib.modules["screen"].contains_key("has"));
        assert!(press.arg("id").is_some());
        assert!(!lib.modules.contains_key("web"));
        assert_eq!(lib.types.records[0].fields.last().unwrap().name, "waiting".into());
        assert_eq!(split_args("a: (Int) -> Nothing, b: Map<Int, Text>"), ["a: (Int) -> Nothing", "b: Map<Int, Text>"]);
    }
}
