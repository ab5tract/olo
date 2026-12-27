//! Persist the checked field types with the records. Inspection and validation
//! still work after the package that supplied the schema has been removed.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use otalk_lang::{
    Program,
    types::{self, Type, Types},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{
    Find, Space, Store,
    data::{one, select},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Shape {
    Int,
    Num,
    Text,
    Bool,
    Date,
    Time,
    Duration,
    Color,
    Picture,
    Json,
    Id(String),
    List(Box<Shape>),
    Map(Box<Shape>, Box<Shape>),
    Option(Box<Shape>),
    Record(String),
    Enum(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Field {
    pub name: String,
    pub shape: Shape,
    pub defaulted: bool,
    pub about: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Schema {
    fields: Vec<Field>,
    records: BTreeMap<String, Vec<Field>>,
    enums: BTreeMap<String, BTreeMap<String, Vec<Field>>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kind {
    pub name: String,
    pub owner: Option<i64>,
    pub private: bool,
    pub fields: Vec<Field>,
    pub rules: Vec<String>,
    pub readers: Vec<i64>,
    pub writers: Vec<i64>,
    pub count: usize,
}

struct Builder<'a> {
    types: &'a Types,
    aliases: &'a BTreeMap<String, String>,
    schema: Schema,
}

impl Builder<'_> {
    fn fields(&mut self, fields: &[types::Field]) -> Result<Vec<Field>> {
        fields.iter().map(|f| Ok(Field { name: f.name.to_string(), shape: self.shape(&f.ty)?, defaulted: f.default.is_some(), about: f.about.as_deref().unwrap_or("").to_owned() })).collect()
    }

    fn shape(&mut self, ty: &Type) -> Result<Shape> {
        Ok(match ty {
            Type::Text => Shape::Text,
            Type::Bool => Shape::Bool,
            Type::Int => Shape::Int,
            Type::Num => Shape::Num,
            Type::Date => Shape::Date,
            Type::Time => Shape::Time,
            Type::Duration => Shape::Duration,
            Type::Color => Shape::Color,
            Type::Json => Shape::Json,
            Type::Picture => Shape::Picture,
            Type::List(t) => Shape::List(Box::new(self.shape(t)?)),
            Type::Option(t) => Shape::Option(Box::new(self.shape(t)?)),
            Type::Map(k, v) => Shape::Map(Box::new(self.shape(k)?), Box::new(self.shape(v)?)),
            Type::Id(i) => {
                let k = &self.types.records[*i as usize].name;
                Shape::Id(self.aliases.get(&**k).cloned().unwrap_or_else(|| k.to_string()))
            }
            Type::Record(i) => {
                let r = &self.types.records[*i as usize];
                if !self.schema.records.contains_key(&*r.name) {
                    self.schema.records.insert(r.name.to_string(), vec![]);
                    let fields = self.fields(&r.fields[..r.declared()])?;
                    self.schema.records.insert(r.name.to_string(), fields);
                }
                Shape::Record(r.name.to_string())
            }
            Type::Enum(i) => {
                let e = &self.types.enums[*i as usize];
                if !self.schema.enums.contains_key(&*e.name) {
                    self.schema.enums.insert(e.name.to_string(), BTreeMap::new());
                    let mut cases = BTreeMap::new();
                    for (case, fields) in &e.cases {
                        cases.insert(case.to_string(), self.fields(fields)?);
                    }
                    self.schema.enums.insert(e.name.to_string(), cases);
                }
                Shape::Enum(e.name.to_string())
            }
            _ => bail!("This field type cannot be stored in shared records."),
        })
    }
}

impl Schema {
    fn new(types: &Types, i: u16, aliases: &BTreeMap<String, String>) -> Result<Self> {
        let mut builder = Builder { types, aliases, schema: Self::default() };
        let r = &types.records[i as usize];
        builder.schema.fields = builder.fields(&r.fields[..r.declared()])?;
        Ok(builder.schema)
    }

    fn occurrence_links(&self, body: &Value) -> BTreeSet<(String, String)> {
        let mut links = BTreeSet::new();
        for (_, fields) in crate::repeat::overrides(body) {
            self.links_in(&self.fields, fields, &mut links);
        }
        links
    }

    // A different day or field can already contain the same missing ID.
    // Only the original field on its own date can retain that link.
    fn changed_occurrence_links(&self, before: &Value, after: &Value) -> BTreeSet<(String, String)> {
        let previous: BTreeMap<_, _> = crate::repeat::overrides(before).collect();
        let mut links = BTreeSet::new();
        for (day, fields) in crate::repeat::overrides(after) {
            let prior = previous.get(day);
            for field in &self.fields {
                if let Some(value) = fields.get(&field.name)
                    && prior.and_then(|old| old.get(&field.name)) != Some(value)
                {
                    self.links(&field.shape, value, &mut links);
                }
            }
        }
        links
    }

    // Older stores can contain malformed overrides. Collect each declared
    // ID, even if another field or list item needs repair.
    fn links_in(&self, fields: &[Field], body: &Value, out: &mut BTreeSet<(String, String)>) {
        for field in fields {
            if let Some(v) = body.get(&field.name) {
                self.links(&field.shape, v, out)
            }
        }
    }

    fn links(&self, shape: &Shape, v: &Value, out: &mut BTreeSet<(String, String)>) {
        match shape {
            Shape::Id(kind) => {
                if let Some(id) = v.as_str() {
                    out.insert((kind.clone(), id.to_string()));
                }
            }
            Shape::Option(inner) if !v.is_null() => self.links(inner, v, out),
            Shape::List(inner) => {
                for item in v.as_array().into_iter().flatten() {
                    self.links(inner, item, out);
                }
            }
            Shape::Map(key, value) if matches!(&**key, Shape::Text | Shape::Id(_)) => {
                for (k, item) in v.as_object().into_iter().flatten() {
                    if let Shape::Id(kind) = &**key {
                        out.insert((kind.clone(), k.clone()));
                    }
                    self.links(value, item, out);
                }
            }
            Shape::Map(key, value) => {
                for pair in v.as_array().into_iter().flatten() {
                    self.links(key, &pair[0], out);
                    self.links(value, &pair[1], out);
                }
            }
            Shape::Record(name) => {
                if let Some(fields) = self.records.get(name) {
                    self.links_in(fields, v, out);
                }
            }
            Shape::Enum(name) => {
                if let Some(fields) = v["case"].as_str().and_then(|case| self.enums.get(name)?.get(case)) {
                    self.links_in(fields, v, out);
                }
            }
            _ => {}
        }
    }

    fn can_reference(&self, target: &str) -> bool {
        fn points_to(shape: &Shape, target: &str) -> bool {
            match shape {
                Shape::Id(kind) => kind == target,
                Shape::Option(shape) | Shape::List(shape) => points_to(shape, target),
                Shape::Map(key, value) => points_to(key, target) || points_to(value, target),
                _ => false,
            }
        }
        // The schema lists nested records and enum cases once, even for recursive types.
        let nested = self.records.values().flatten();
        let cases = self.enums.values().flat_map(|cases| cases.values().flatten());
        self.fields.iter().chain(nested).chain(cases).any(|field| points_to(&field.shape, target))
    }

    fn check(&self, fields: &[Field], body: &Value, refs: &mut BTreeSet<(String, String)>) -> Result<()> {
        ensure!(body.is_object(), "Expected a record.");
        for f in fields {
            match body.get(&f.name) {
                None if f.defaulted || matches!(f.shape, Shape::Option(_)) => (),
                None => bail!("The record needs a value for `{}`.", f.name),
                Some(v) => ensure!(self.accepts(&f.shape, v, refs)?, "Check the type of `{}`.", f.name),
            }
        }
        Ok(())
    }

    fn accepts(&self, shape: &Shape, v: &Value, refs: &mut BTreeSet<(String, String)>) -> Result<bool> {
        Ok(match shape {
            Shape::Int | Shape::Duration => v.is_i64(),
            Shape::Time => v.as_i64().is_some_and(|v| jiff::Timestamp::from_millisecond(v).is_ok()),
            Shape::Date => v.as_str().is_some_and(|s| s.parse::<jiff::civil::Date>().is_ok()),
            Shape::Bool => v.is_boolean(),
            Shape::Num => v.is_number(),
            Shape::Text => v.is_string(),
            Shape::Color => v.as_str().is_some_and(|s| s.strip_prefix('#').is_some_and(|s| matches!(s.len(), 6 | 8) && s.bytes().all(|b| b.is_ascii_hexdigit()))),
            Shape::Picture => v.get("picture").is_some_and(Value::is_string),
            Shape::Json => true,
            Shape::Option(inner) => v.is_null() || self.accepts(inner, v, refs)?,
            Shape::List(inner) => {
                let Some(items) = v.as_array() else { return Ok(false) };
                for item in items {
                    if !self.accepts(inner, item, refs)? {
                        return Ok(false);
                    }
                }
                true
            }
            Shape::Map(key, value) => {
                if matches!(&**key, Shape::Text | Shape::Id(_)) {
                    let Some(map) = v.as_object() else { return Ok(false) };
                    for (k, item) in map {
                        if !self.accepts(key, &Value::String(k.clone()), refs)? || !self.accepts(value, item, refs)? {
                            return Ok(false);
                        }
                    }
                } else {
                    let Some(items) = v.as_array() else { return Ok(false) };
                    for item in items {
                        if item.as_array().map(Vec::len) != Some(2) || !self.accepts(key, &item[0], refs)? || !self.accepts(value, &item[1], refs)? {
                            return Ok(false);
                        }
                    }
                }
                true
            }
            Shape::Id(kind) => {
                let Some(id) = v.as_str() else { return Ok(false) };
                refs.insert((kind.clone(), id.to_string()));
                true
            }
            Shape::Record(name) => {
                self.check(&self.records[name], v, refs)?;
                true
            }
            Shape::Enum(name) => {
                let case = v.as_str().or_else(|| v["case"].as_str());
                let Some(fields) = case.and_then(|case| self.enums[name].get(case)) else { return Ok(false) };
                if !fields.is_empty() {
                    self.check(fields, v, refs)?
                }
                true
            }
        })
    }
}

fn load(c: &Connection, kind: &str) -> Result<Option<Schema>> {
    let saved: Option<String> = c.prepare_cached("select schema from fields where kind=?")?.query_row([kind], |r| r.get(0)).optional()?;
    if let Some(schema) = saved {
        return Ok(Some(serde_json::from_str(&schema)?));
    }
    let types = &otalk_lang::library::library().types;
    if let Some(i) = types.record(kind)
        && types.records[i as usize].shared
    {
        return Ok(Some(Schema::new(types, i, &BTreeMap::new())?));
    }
    Ok(None)
}

// An older writer can replace an edited series and rebuild only its base
// references. Revisit rows written since the last open. An app change can
// replace a schema without writing a record, so it needs a full pass.
pub(crate) fn refresh_occurrence_index(c: &mut Connection) -> Result<()> {
    const KEY: &str = "otalk.occurrence_refs.v1";
    let tx = c.transaction()?;
    let saved: Option<String> = tx.query_row("select value from meta where name=?", [KEY], |r| r.get(0)).optional()?;
    let last = saved.and_then(|v| serde_json::from_str::<(i64, i64)>(&v).ok());
    let apps: i64 = tx.query_row("select coalesce((select seq from sqlite_sequence where name='changes'),0)", [], |r| r.get(0))?;
    let current = (crate::batch::cursor(&tx)?, apps);
    if last == Some(current) {
        tx.commit()?;
        return Ok(());
    }
    let from = last.filter(|&(seq, at)| at == apps && (0..=current.0).contains(&seq)).map_or(0, |(seq, _)| seq);
    {
        // The partial index excludes old versions on the first pass. Later
        // passes start at the saved sequence in the primary key.
        let table = if from == 0 { "things indexed by things_far" } else { "things" };
        let sql = format!(r#"select kind,id,body from {table} where next is null and far=1 and seq>? and kind not like 'keep %' and json_type(body,'$."@moved"')='object'"#);
        let mut rows = tx.prepare(&sql)?;
        let mut add = tx.prepare("insert or ignore into refs values(?,?,?,?)")?;
        let mut schemas = BTreeMap::new();
        let mut rows = rows.query([from])?;
        while let Some(row) = rows.next()? {
            let kind = row.get_ref(0)?.as_str()?;
            if !schemas.contains_key(kind) {
                schemas.insert(kind.to_string(), load(&tx, kind)?);
            }
            if let Some(schema) = &schemas[kind] {
                let id = row.get_ref(1)?.as_str()?;
                let body = serde_json::from_str(row.get_ref(2)?.as_str()?)?;
                for (target, item) in schema.occurrence_links(&body) {
                    add.execute(params![kind, id, target, item])?;
                }
            }
        }
    }
    tx.execute("insert or replace into meta values(?,?)", params![KEY, serde_json::to_string(&current)?])?;
    tx.commit()?;
    Ok(())
}

pub(crate) fn local_fingerprint(c: &Connection, kind: &str) -> Result<Option<String>> {
    load(c, kind)?.as_ref().map(crate::batch::digest).transpose()
}

pub(crate) fn declared_fingerprint(types: &Types, index: u16) -> Result<String> {
    crate::batch::digest(&Schema::new(types, index, &BTreeMap::new())?)
}

pub(crate) fn register(c: &Connection, p: &Program, names: &BTreeMap<String, String>, app: i64, space: Space) -> Result<()> {
    for i in &p.brings {
        let r = &p.types.records[*i as usize];
        if p.lenses.iter().any(|l| l.name == r.name) {
            continue;
        }
        let kind = names.get(&*r.name).map_or(&*r.name, String::as_str);
        let old: Option<(String, i64)> = c.query_row("select schema,app from fields where kind=?", [kind], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
        let mut schema = Schema::new(&p.types, *i, names)?;
        if let Some((old, owner)) = &old {
            let prev: Schema = serde_json::from_str(old)?;
            if schema == prev {
                continue;
            }
            if *owner != app {
                let mut merged = prev.clone();
                for f in &schema.fields {
                    if prev.fields.iter().any(|o| o.name == f.name) {
                        continue;
                    }
                    ensure!(f.defaulted || matches!(f.shape, Shape::Option(_)), "An extension needs a default for `{}`.", f.name);
                    merged.fields.push(f.clone());
                }
                merged.records.extend(schema.records);
                merged.enums.extend(schema.enums);
                if merged == prev {
                    continue;
                }
                schema = merged;
            }
        }
        c.execute("insert into fields(kind,schema,app) values(?,?,?) on conflict(kind) do update set schema=excluded.schema", params![kind, serde_json::to_string(&schema)?, app])?;
        for row in select(c, space, &Find { kind: kind.into(), ..Default::default() })? {
            validate(c, space, kind, &row.id, Some(&row.body))?;
        }
    }
    Ok(())
}

pub(crate) fn validate(c: &Connection, space: Space, kind: &str, id: &str, body: Option<&Value>) -> Result<()> {
    validate_group(c, space, kind, id, body, None)
}

type RecordIds = BTreeSet<(std::sync::Arc<str>, std::sync::Arc<str>)>;
pub(crate) fn validate_group(c: &Connection, space: Space, kind: &str, id: &str, body: Option<&Value>, pending: Option<&RecordIds>) -> Result<()> {
    validate_write(c, space, kind, id, body, pending, None)
}

pub(crate) fn validate_edit(c: &Connection, space: Space, kind: &str, id: &str, body: Option<&Value>, overrides: Option<&Map<String, Value>>) -> Result<()> {
    validate_write(c, space, kind, id, body, None, overrides)
}

fn validate_write(c: &Connection, space: Space, kind: &str, id: &str, body: Option<&Value>, pending: Option<&RecordIds>, overrides: Option<&Map<String, Value>>) -> Result<()> {
    ensure!(!id.is_empty() && id.len() <= 512 && !kind.is_empty(), "Invalid record identity.");
    let mut refs = BTreeSet::new();
    if let Some(body) = body {
        ensure!(body.is_object(), "Expected a record.");
        if let Some(schema) = load(c, kind)? {
            schema.check(&schema.fields, body, &mut refs)?;
            // Older stores can contain invalid overrides. Check only the submitted
            // fields so the owner can repair one field without fixing every meeting.
            let mut submitted = BTreeSet::new();
            if let Some(overrides) = overrides {
                for field in &schema.fields {
                    if let Some(value) = overrides.get(&field.name) {
                        ensure!(schema.accepts(&field.shape, value, &mut submitted)?, "Check the type of `{}`.", field.name);
                    }
                }
            }
            let days = schema.occurrence_links(body);
            let mut changed = None;
            for link @ (k, item) in refs.union(&days) {
                if (k == kind && item == id) || pending.is_some_and(|ids| ids.contains(&(k.as_str().into(), item.as_str().into()))) || one(c, space, k, item)?.flatten().is_some() {
                    continue;
                }
                // A missing link from an earlier release must not prevent
                // unrelated edits. Reject any new link to a missing record.
                if !refs.contains(link) && !submitted.contains(link) {
                    if changed.is_none() {
                        let before = one(c, space, kind, id)?.flatten().unwrap_or(Value::Null);
                        changed = Some(schema.changed_occurrence_links(&before, body));
                    }
                    if changed.as_ref().is_some_and(|added| !added.contains(link)) {
                        continue;
                    }
                }
                bail!("The referenced {k} record does not exist.");
            }
            refs.extend(days);
        }
    } else if space.is_live() {
        let referenced = c.prepare_cached("select 1 from refs where target=?1 and item=?2 and (kind!=?1 or id!=?2)")?.exists(params![kind, id])?;
        ensure!(!referenced, "Another record refers to this one.");
    } else {
        let check = |k: &str, schema: Schema| -> Result<()> {
            if !schema.can_reference(kind) {
                return Ok(());
            }
            for row in select(c, space, &Find { kind: k.into(), ..Default::default() })? {
                if kind == k && id == &*row.id {
                    continue;
                }
                let mut links = BTreeSet::new();
                schema.check(&schema.fields, &row.body, &mut links)?;
                links.extend(schema.occurrence_links(&row.body));
                ensure!(!links.contains(&(kind.to_string(), id.to_string())), "Another record refers to this one.");
            }
            Ok(())
        };
        let mut kinds = c.prepare_cached("select kind,schema from fields")?;
        let rows = kinds.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut registered = BTreeSet::new();
        for row in rows {
            let (name, schema) = row?;
            check(&name, serde_json::from_str(&schema)?)?;
            registered.insert(name);
        }
        // A built-in kind has no stored schema until an app extends it.
        let types = &otalk_lang::library::library().types;
        for (index, record) in types.records.iter().enumerate() {
            if record.shared && !registered.contains(&*record.name) {
                check(&record.name, Schema::new(types, index as u16, &BTreeMap::new())?)?;
            }
        }
    }
    if space.is_live() {
        c.prepare_cached("delete from refs where kind=? and id=?")?.execute(params![kind, id])?;
        for (k, item) in refs {
            c.prepare_cached("insert into refs values(?,?,?,?)")?.execute(params![kind, id, k, item])?;
        }
    }
    Ok(())
}

impl Store {
    /// Check one stored kind without listing other collections or counting
    /// their records. A missing owner cannot authorize a selected preview.
    pub fn owns_public_kind(&self, app: i64, kind: &str) -> Result<bool> {
        if kind.starts_with("keep ") {
            return Ok(false);
        }
        self.read(|c| {
            Ok(c.prepare_cached(
                "select 1 from fields f join apps a on a.id=f.app
                 where a.id=? and f.kind=? and a.private=0 and a.removed is null and a.version>0",
            )?
            .exists(params![app, kind])?)
        })
    }

    /// Resolve a display type without counting all collections.
    pub fn fields_for(&self, kind: &str) -> Result<Vec<Field>> {
        self.read(|c| Ok(load(c, kind)?.unwrap_or_default().fields))
    }

    /// Only the profile owner can inspect unprojected schemas and app-private counts.
    pub fn inspect(&self, now: i64) -> Result<Vec<Kind>> {
        let names = self.read(|c| {
            let mut q = c.prepare_cached("select kind,app from fields union all select distinct kind,null from things where kind not in (select kind from fields) order by kind")?;
            Ok(q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        names
            .into_iter()
            .map(|(name, owner)| {
                let private = name.starts_with("keep ");
                let owner = owner.or_else(|| name.strip_prefix("keep ")?.parse().ok());
                let fields = self.fields_for(&name)?;
                let rules = self.rules(&name)?.into_iter().map(|(r, _)| r.code.to_string()).collect();
                let (readers, writers) = self.readers_and_writers(&name, now)?;
                let count = self.how_many(&name)?;
                Ok(Kind { name, owner, private, fields, rules, readers, writers, count })
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Column {
    pub name: String,
    pub shape: String,
    pub reads: Vec<Arc<str>>,
    pub writes: Vec<Arc<str>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mapping {
    /// Stable across package changes and reinstalls under the same ID.
    pub id: String,
    pub source_schema: String,
    pub target_schema: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Description {
    pub provider: String,
    pub collection: String,
    pub kind: String,
    pub version: i64,
    pub mapping: Option<Mapping>,
    pub fields: Vec<Column>,
    pub insert: bool,
    pub delete: bool,
}

impl crate::Door {
    /// Describe only the source fields this grant permits the app to read.
    pub fn describe(&self, kind: String, now: i64) -> Result<Description> {
        use crate::May;
        use otalk_lang::access::Access;
        let generation = self.store.gate_count();
        let alias: Arc<str> = kind.as_str().into();
        ensure!(self.may_now(&Access::Read(alias.clone()), now)? == May::Yes, "This app cannot read that kind.");
        let ready = &self.ready;
        let via = ready.vias.get(&alias).context("Unknown collection.")?;
        let writable = Access::Change(alias.clone());
        let allowed = self.may_now(&writable, now)? == May::Yes;
        let only = ready.program.needs.iter().find(|n| n.access == writable).and_then(|n| n.fields.as_ref());
        let mut fields = vec![];
        for name in ready.fields(&alias) {
            if self.check_fields(&kind, [&*name]).is_err() {
                continue;
            }
            let shape = crate::apps::field_type(&ready.program.types, &kind, &name);
            let reads = ready.yours(&alias, vec![name.clone()]);
            let writes = if allowed && only.is_none_or(|only| only.contains(&name)) { ready.writes(&alias, &name) } else { vec![] };
            fields.push(Column { name: name.to_string(), shape: ready.program.types.shape(&shape), reads, writes });
        }
        let insert = self.may_now(&Access::Add(alias.clone()), now)? == May::Yes;
        let delete = self.may_now(&Access::Delete(alias), now)? == May::Yes;
        let mapping = if via.lenses.is_empty() {
            None
        } else {
            let types = &ready.program.types;
            let target_schema = declared_fingerprint(types, types.record(&kind).context("Unknown kind.")?)?;
            let (origin, source) = self.store.read(|c| {
                let origin = c.query_row("select origin from apps where id=?", [ready.app], |r| r.get::<_, String>(0))?;
                let source = local_fingerprint(c, &via.kind)?.context("The source schema is missing.")?;
                Ok((origin, source))
            })?;
            let id = format!("{origin}/{kind}");
            Some(Mapping { id, source_schema: source, target_schema })
        };
        ensure!(self.store.gate_count() == generation, "Access has changed. Open the record again.");
        Ok(Description { mapping, provider: "local".into(), collection: via.kind.to_string(), kind, version: ready.version.id, fields, insert, delete })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_records_require_a_known_active_public_owner() -> Result<()> {
        let dir = tempfile::tempdir_in("/var/tmp")?;
        let db = Store::open(dir.path())?;
        let source = r#"app Hours {
            needs Entry read because "Show logged entries"
            view { for e in Entry.all() { Text(e.note) } }
        }
        kind Entry { note: Text }"#;
        let ready = db.bind("hours", crate::Parts { title: "Hours".into(), code: source.into(), ..Default::default() }, 0)?;
        let app = ready.app;
        assert!(db.owns_public_kind(app, "Entry")?);
        assert!(!db.owns_public_kind(app + 1, "Entry")?);
        assert!(!db.owns_public_kind(app, "Unknown")?);
        db.step(|c| {
            c.execute("insert into fields(kind,schema,app) values(?, '{}', ?)", params![crate::keeps(app), app])?;
            Ok(())
        })?;
        assert!(!db.owns_public_kind(app, &crate::keeps(app))?);
        db.step(|c| Ok(c.execute("update apps set private=1 where id=?", [app])?))?;
        assert!(!db.owns_public_kind(app, "Entry")?);
        db.step(|c| Ok(c.execute("update apps set private=0, removed=1 where id=?", [app])?))?;
        assert!(!db.owns_public_kind(app, "Entry")?);
        Ok(())
    }
}
