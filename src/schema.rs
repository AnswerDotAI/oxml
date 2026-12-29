//! SDK descriptor interpreter. Unsupported mechanisms are reported, never treated as successful checks.
use crate::error::{invalid, Error, Result};
use crate::xml::{self, Document, Element, Node, Xml, XML_NS};
use pyo3::prelude::*;
use regex::Regex;
use serde_json::{json, Value};
use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::OnceLock;

const DATA: &str = include_str!("../schema/metadata.json");
include!(concat!(env!("OUT_DIR"), "/namespaces.rs"));
pub(crate) const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
const VERSIONS: [&str; 7] = ["Office2007", "Office2010", "Office2013", "Office2016", "Office2019", "Office2021", "Microsoft365"];
static SCHEMA: OnceLock<Value> = OnceLock::new();
pub(crate) fn schema() -> &'static Value { SCHEMA.get_or_init(|| serde_json::from_str(DATA).expect("generated schema JSON")) }
pub(crate) fn s(v: &Value) -> &str { v.as_str().unwrap_or("") }
pub(crate) fn arr(v: &Value) -> &[Value] { v.as_array().map(Vec::as_slice).unwrap_or(&[]) }
pub(crate) fn rank(v: &str) -> Option<u8> { if v.is_empty() { Some(0) } else { VERSIONS.iter().position(|version| *version == v).map(|i| i as u8) } }
pub(crate) fn available(v: &str, target: &str) -> bool { matches!((rank(v), rank(target)), (Some(a), Some(b)) if a <= b) }
pub fn check_target(target: &str) -> Result<()> { if VERSIONS.contains(&target) { Ok(()) } else { Err(invalid("unknown validation target")) } }
pub(crate) fn namespace(prefix: &str) -> &'static str { NAMESPACES.binary_search_by_key(&prefix, |&(p, _, _)| p).map_or("", |i| NAMESPACES[i].1) }
pub(crate) fn expanded(q: &str) -> (&'static str, &str) { let (prefix, local) = q.split_once(':').unwrap_or(("", q)); (namespace(prefix), local) }
fn qname(id: &str) -> &str { id.rsplit('/').next().unwrap_or("") }
fn attribute<'a>(n: &'a Node, q: &str) -> Option<&'a str> { let (uri, local) = expanded(q); n.element()?.attribute(uri, local) }
fn ancestors(doc: &Document, id: usize) -> impl Iterator<Item = &Node> {
    std::iter::successors(Some(id), |id| doc.node(*id).ok()?.parent).map(|id| doc.node(id).expect("live ancestor"))
}
fn children(doc: &Document, id: usize) -> Vec<usize> { doc.element_children(id).expect("live parent").collect() }
fn issue(rule: &str, category: &str, node: usize, expected: impl Into<Value>, actual: impl Into<Value>, provenance: &Value) -> Value {
    json!({"rule_id":rule,"category":category,"severity":"error","node":node,"expected":expected.into(),"actual":actual.into(),
        "rule_provenance":provenance})
}
/// What validation found and how much it checked.
#[derive(Default)]
pub struct Report { pub issues: Vec<Value>, pub nodes: usize, pub semantic_checks: usize, pub skipped: Vec<Value>, pub gaps: BTreeSet<String> }
impl Report {
    /// Add the report of the package part `uri`, naming the part in its issues and skipped regions.
    pub(crate) fn add_part(&mut self, uri: &str, target: &str, mut part: Report) {
        for issue in &mut part.issues { issue["target"] = target.into(); }
        for value in part.issues.iter_mut().chain(&mut part.skipped) { value["part_uri"] = uri.into(); }
        self.issues.extend(part.issues);
        self.skipped.extend(part.skipped);
        self.gaps.extend(part.gaps);
        self.nodes += part.nodes;
        self.semantic_checks += part.semantic_checks;
    }
    pub fn json(self, target: &str) -> Value {
        json!({"issues":self.issues,"target":target,"source":schema()["source"],"coverage":{"schema_nodes_checked":self.nodes,
            "semantic_checks":self.semantic_checks,"gaps":self.gaps,"skipped_regions":self.skipped,"complete":false}})
    }
}

#[pyfunction]
pub fn namespace_bindings() -> HashMap<&'static str, &'static str> { NAMESPACES.iter().map(|&(p, u, _)| (p, u)).collect() }
pub(crate) fn prefix_of(uri: &str) -> &'static str { NAMESPACES.iter().find(|&&(_, u, _)| u == uri).map_or("", |&(p, _, _)| p) }

type FacadeEnum = (&'static str, Vec<(&'static str, &'static str)>);
type FacadeType = (&'static str, bool, Vec<(&'static str, &'static str)>);

#[derive(Default)]
struct FacadeIndex { by_name: HashMap<(&'static str, &'static str), (bool, &'static str)>, enums: HashMap<&'static str, &'static Value> }

fn facade_index() -> &'static FacadeIndex {
    static INDEX: OnceLock<FacadeIndex> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut index = FacadeIndex::default();
        for e in schema()["enums"].as_object().unwrap().values() {
            let full = s(&e["full_name"]);
            index.enums.insert(full, e);
            index.by_name.insert((s(&e["Type"]).split(':').next().unwrap_or(""), s(&e["Name"])), (false, full));
        }
        for (id, t) in schema()["types"].as_object().unwrap() {
            if !t["is_abstract"].as_bool().unwrap_or(false) {
                index.by_name.insert((qname(id).split(':').next().unwrap_or(""), s(&t["class_name"])), (true, id.as_str()));
            }
        }
        index
    })
}

#[pyfunction]
pub fn facade_enum(full_name: &str) -> Option<FacadeEnum> {
    let e = *facade_index().enums.get(full_name)?;
    let members = arr(&e["Facets"]).iter().map(|f| (f["Name"].as_str().filter(|n| !n.is_empty()).unwrap_or(s(&f["Value"])), s(&f["Value"]))).collect();
    Some((s(&e["Name"]), members))
}

#[pyfunction]
pub fn facade_type(type_id: &str) -> Option<FacadeType> {
    let t = schema()["types"].as_object().unwrap().get(type_id).filter(|t| !t["is_abstract"].as_bool().unwrap_or(false))?;
    let attrs = arr(&t["attributes"]).iter().map(|a| (s(&a["PropertyName"]), s(&a["Type"]))).collect();
    Some((s(&t["class_name"]), t["is_text"].as_bool().unwrap_or(false), attrs))
}

#[pyfunction]
pub fn facade_lookup(prefix: &str, name: &str) -> Option<(bool, &'static str)> { facade_index().by_name.get(&(prefix, name)).copied() }

#[pyfunction]
pub fn facade_names(prefix: &str) -> Vec<&'static str> {
    let mut names: Vec<_> = facade_index().by_name.keys().filter(|(p, _)| *p == prefix).map(|&(_, n)| n).collect();
    names.sort_unstable();
    names
}

type QName = (&'static str, &'static str);

#[derive(Default)]
struct SchemaIndex {
    roots: HashMap<QName, Option<&'static str>>, root_candidates: HashMap<QName, Vec<&'static str>>,
    children: HashMap<&'static str, HashMap<QName, Option<&'static str>>>, semantics: HashMap<QName, Vec<Rule>>,
    // Matches Open XML SDK element-level `IsInVersion` skipping (e.g. `OpenXmlUnknownElement` `<w16se:sym>`).
    element_versions: HashMap<QName, u8>, particles: HashMap<&'static str, Particle>, child_order: HashMap<&'static str, HashMap<QName, usize>>,
}

fn schema_index() -> &'static SchemaIndex {
    static INDEX: OnceLock<SchemaIndex> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut index = SchemaIndex::default();
        for (id, t) in schema()["types"].as_object().unwrap() {
            let name = expanded(qname(id));
            let version = rank(s(&t["version"])).unwrap_or(u8::MAX);
            index.element_versions.entry(name).and_modify(|v| *v = (*v).min(version)).or_insert(version);
            if !t["is_abstract"].as_bool().unwrap_or(false) { index.root_candidates.entry(name).or_default().push(id); }
            let children = index.children.entry(id).or_default();
            for child in arr(&t["children"]).iter().map(s) { children.entry(expanded(qname(child))).and_modify(|v| *v = None).or_insert(Some(child)); }
            if !t["particle"].is_null() {
                let particle = Particle::compile(&t["particle"]);
                index.child_order.insert(id, particle.child_order());
                index.particles.insert(id, particle);
            }
        }
        for (name, ids) in &index.root_candidates {
            let modelled: Vec<&'static str> = ids.iter().copied().filter(|id| index.child_order.contains_key(id)).collect();
            let choices = if modelled.len() == 1 { &modelled } else { ids };
            index.roots.insert(*name, (choices.len() == 1).then(|| choices[0]));
        }
        for (number, source) in arr(&schema()["semantics"]).iter().enumerate() {
            index.semantics.entry(expanded(s(&source["Context"]))).or_default().push(Rule { number, source, check: Check::compile(s(&source["Test"])) });
        }
        index
    })
}

fn has_facet(definition: &Value, value: &str) -> bool { arr(&definition["Facets"]).iter().any(|f| s(&f["Value"]) == value) }

fn resolve(n: &Node, parent: Option<&str>) -> Option<&'static str> {
    let index = schema_index();
    let choices = match parent { Some(parent) => index.children.get(parent)?, None => &index.roots };
    choices.get(&n.element()?.name.expanded()).copied().flatten()
}

pub fn document_type(doc: &Document, id: usize) -> Result<Option<&'static str>> {
    if doc.element(id)?.name.uri == MC { return Ok(None); }
    let path = ancestors(doc, id).filter(|n| n.element().unwrap().name.uri != MC).collect::<Vec<_>>();
    Ok(path.into_iter().rev().fold(None, |context, node| resolve(node, context)))
}

#[pyfunction]
pub fn element_type(xml: &Xml, id: usize) -> Result<Option<&'static str>> { document_type(&*xml.read()?, id) }

pub fn check_type(doc: &Document, id: usize, expected: Option<&str>) -> Result<()> {
    if document_type(doc, id)? != expected { return Err(Error::Stale("XML element type changed; reacquire its typed view".into())); }
    Ok(())
}

#[pyfunction]
pub fn check_element_type(xml: &Xml, id: usize, expected: Option<&str>) -> Result<()> { check_type(&*xml.read()?, id, expected) }

#[pyfunction]
pub fn child_of_type(xml: &Xml, parent: usize, type_id: Option<&str>) -> Result<Option<usize>> {
    let doc = xml.read()?;
    let mut found = None;
    for id in doc.element_children(parent)? {
        if type_id.is_some() && document_type(&doc, id)? != type_id { continue; }
        if found.replace(id).is_some() { return Err(invalid(format!("Multiple {} children", type_id.unwrap_or("Element")))); }
    }
    Ok(found)
}

fn setting_attribute(name: &str) -> Result<&'static Value> {
    let index = schema_index();
    let w = expanded("w:settings").0;
    let parent = index.roots.get(&(w, "settings")).copied().flatten().unwrap();
    let id = index.children[parent].get(&(w, name)).copied().flatten().ok_or_else(|| Error::Missing(format!("Unknown setting {name}")))?;
    let t = &schema()["types"][id];
    let attrs = arr(&t["attributes"]);
    if t["is_leaf"] == true && attrs.len() == 1 && s(&attrs[0]["QName"]) == "w:val" { return Ok(&attrs[0]); }
    Err(Error::Unsupported(format!("{name} is not a flat value setting; use settings.root")))
}

#[pyfunction]
#[pyo3(signature=(name, value=None, writing=false))]
pub fn check_setting(name: &str, value: Option<&str>, writing: bool) -> Result<&'static str> {
    let a = setting_attribute(name)?;
    if let Some(v) = value { checked_attribute(a, name, v, writing)?; }
    Ok(s(&a["Type"]))
}

/// Builder coercions come from enum values, not SDK type-name conventions.
#[pyfunction]
pub fn on_off_attributes() -> Vec<(&'static str, &'static str)> {
    schema()["types"].as_object().unwrap().values().flat_map(|t| {
        arr(&t["attributes"]).iter().filter_map(move |a| {
            let kind = s(&a["Type"]).strip_prefix("EnumValue<")?.strip_suffix('>')?;
            let e = facade_index().enums.get(kind)?;
            let facets = arr(&e["Facets"]);
            (facets.len() == 2 && facets.iter().any(|f| f["Value"] == "on") && facets.iter().any(|f| f["Value"] == "off"))
                .then(|| (s(&t["qname"]), s(&a["QName"])))
        })
    }).collect()
}

#[pyfunction]
#[pyo3(signature=(xml, type_id=None, root=None))]
pub fn elements_of_type(xml: &Xml, type_id: Option<&str>, root: Option<usize>) -> Result<Vec<usize>> {
    let doc = xml.read()?;
    let mut result = Vec::new();
    for id in doc.descendants(root.unwrap_or(doc.root))? {
        if root == Some(id) { continue; }
        if type_id.is_none() || document_type(&doc, id)? == type_id { result.push(id); }
    }
    Ok(result)
}

#[pyfunction]
#[pyo3(signature=(xml, type_id=None))]
pub fn count_elements(xml: &Xml, type_id: Option<&str>) -> Result<usize> {
    let doc = xml.read()?;
    let mut count = 0;
    for id in doc.descendants(doc.root)? { if type_id.is_none() || document_type(&doc, id)? == type_id { count += 1; } }
    Ok(count)
}

fn qualified(uri: &str, local: &str) -> String { let prefix = prefix_of(uri); if prefix.is_empty() { local.into() } else { format!("{prefix}:{local}") } }
/// The parent's schema type with its child slots, or `None` without a type or a content model.
fn content_order(doc: &Document, parent: usize) -> Result<Option<(&'static str, &'static HashMap<QName, usize>)>> {
    Ok(document_type(doc, parent)?.and_then(|id| schema_index().child_order.get(id).map(|order| (id, order))))
}
/// `(id, rank)` per element child, or `None` when a child has no unambiguous slot in `order`.
fn child_ranks(doc: &Document, parent: usize, order: &HashMap<QName, usize>) -> Result<Option<Vec<(usize, usize)>>> {
    let mut ranks = Vec::new();
    for id in children(doc, parent) {
        let name = &doc.element(id)?.name;
        let Some(&rank) = order.get(&name.expanded()) else { return Ok(None) };
        ranks.push((id, rank));
    }
    Ok(Some(ranks))
}
/// Why `parent` cannot rank its children: the element without a type, the type without a model, or the child without a slot.
fn unranked(doc: &Document, parent: usize) -> Result<String> {
    let node = doc.node(parent)?;
    let element = node.element().unwrap();
    let name = element.name.lexical();
    let Some(type_id) = document_type(doc, parent)? else {
        if let Some(up) = node.parent {
            return Ok(match document_type(doc, up)? {
                Some(context) => format!("{name} has no unambiguous type inside {context}"),
                None => format!("{name} has no schema type because {} has none", doc.element(up)?.name.lexical()),
            });
        }
        return Ok(match schema_index().root_candidates.get(&element.name.expanded()) {
            Some(candidates) if candidates.len() > 1 => {
                format!("{name} has no schema type on its own: it could be {}; build it inside its parent or attach it to a live one", candidates.join(" or "))
            }
            _ => format!("{name} is not in the SDK schema"),
        });
    };
    let Some(order) = schema_index().child_order.get(type_id) else { return Ok(format!("{type_id} has no child content model")) };
    if order.is_empty() { return Ok(format!("{type_id} has no fixed child order")); }
    for id in children(doc, parent) {
        let child = &doc.element(id)?.name;
        if !order.contains_key(&child.expanded()) { return Ok(format!("{} has no unambiguous slot in {type_id}", child.lexical())); }
    }
    Ok(format!("{name} is in schema order"))
}
/// Sort ranked element children into slot order, stable within a slot; other nodes keep their positions.
fn sort_children(doc: &mut Document, parent: usize, mut ranks: Vec<(usize, usize)>) -> Result<Vec<(usize, usize)>> {
    if ranks.windows(2).any(|pair| pair[0].1 > pair[1].1) {
        ranks.sort_by_key(|&(_, rank)| rank);
        let mut sorted = ranks.iter().map(|&(id, _)| id);
        let sequence: Vec<usize> =
            doc.node(parent)?.children.iter().map(|&id| if doc.node(id).is_ok_and(|n| n.element().is_some()) { sorted.next().unwrap() } else { id }).collect();
        *doc.sequence_mut(Some(parent))? = sequence;
    }
    Ok(ranks)
}
fn ranked(doc: &Document, parent: usize) -> Result<Option<Vec<(usize, usize)>>> {
    Ok(match content_order(doc, parent)? { Some((_, order)) => child_ranks(doc, parent, order)?, None => None })
}
/// Sort `parent`'s children into schema order, plus every descendant's when `deep`; an unrankable `parent` is refused when `strict`, an unrankable descendant is left alone.
pub fn reorder(doc: &mut Document, parent: usize, deep: bool, strict: bool) -> Result<()> {
    let ids: Vec<usize> = if deep { doc.descendants(parent)?.collect() } else { vec![parent] };
    for id in ids {
        match ranked(doc, id)? {
            Some(ranks) => { sort_children(doc, id, ranks)?; } None if strict && id == parent => return Err(Error::Invalid(unranked(doc, parent)?)), None => ()
        }
    }
    Ok(())
}
pub fn insertion_position(doc: &mut Document, parent: usize, uri: &str, local: &str) -> Result<usize> {
    let Some((type_id, order)) = content_order(doc, parent)? else { return Err(invalid(format!("{}; supply index=", unranked(doc, parent)?))) };
    let Some(&rank) = order.get(&(uri, local)) else {
        return Err(invalid(format!("{} has no unambiguous slot in {type_id}; supply index=", qualified(uri, local))));
    };
    let Some(ranks) = child_ranks(doc, parent, order)? else { return Err(invalid(format!("{}; supply index=", unranked(doc, parent)?))) };
    let ranks = sort_children(doc, parent, ranks)?;
    let children = &doc.node(parent)?.children;
    Ok(ranks.iter().find(|&&(_, r)| r > rank).map_or(children.len(), |(id, _)| children.iter().position(|c| c == id).unwrap()))
}

#[pyfunction]
#[pyo3(signature=(xml, parent, deep=false, strict=true))]
pub fn reorder_children(xml: &Xml, parent: usize, deep: bool, strict: bool) -> Result<()> { xml.edit(|doc| reorder(doc, parent, deep, strict)) }

fn has_char_class_subtraction(pattern: &str) -> bool {
    let (mut depth, mut esc, mut prev) = (0usize, false, '\0');
    for c in pattern.chars() {
        if esc {
            esc = false;
            prev = '\0';
            continue;
        }
        match c { '\\' => esc = true, '[' if depth > 0 && prev == '-' => return true, '[' => depth += 1, ']' if depth > 0 => depth -= 1, _ => {} }
        prev = c;
    }
    false
}

fn pattern(pattern: &str, value: &str, gaps: &mut BTreeSet<String>) -> bool {
    static PATTERNS: OnceLock<std::sync::Mutex<HashMap<String, Option<Regex>>>> = OnceLock::new();
    let mut patterns = PATTERNS.get_or_init(Default::default).lock().unwrap();
    // SDK StringValidator anchors .NET regexes. Unsupported syntax is not a successful check.
    let regex = patterns.entry(pattern.into()).or_insert_with(|| {
        if has_char_class_subtraction(pattern) { return None; } // .NET character-class subtraction differs in Rust.
        Regex::new(&format!(r"\A(?:{pattern})\z")).ok()
    });
    match regex { Some(regex) => regex.is_match(value), None => { gaps.insert(format!("pattern:{pattern}")); true } }
}

fn base64(value: &str) -> Option<Vec<u8>> {
    use base64::{engine::general_purpose::{GeneralPurpose, PAD}, Engine};
    // Convert.FromBase64String accepts XML whitespace and nonzero unused trailing bits.
    let engine = GeneralPurpose::new(&base64::alphabet::STANDARD, PAD.with_decode_allow_trailing_bits(true));
    engine.decode(value.bytes().filter(|c| !matches!(c, b' ' | b'\t' | b'\r' | b'\n')).collect::<Vec<_>>()).ok()
}

fn float(value: &str, single: bool) -> Option<f64> {
    match value {
        "INF" => Some(f64::INFINITY),
        "-INF" => Some(f64::NEG_INFINITY),
        "NaN" => Some(f64::NAN),
        _ if value.bytes().all(|c| c.is_ascii_digit() || b"+-.eE".contains(&c)) => {
            if single { value.parse::<f32>().ok().map(f64::from) } else { value.parse::<f64>().ok() }
        }
        _ => None,
    }
}

fn decimal(value: &str, gaps: &mut BTreeSet<String>) -> bool {
    if !pattern(r"[+-]?([0-9]+(\.[0-9]*)?|\.[0-9]+)", value, gaps) { return false; }
    let unsigned = value.trim_start_matches(['+', '-']);
    let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
    let Some(integer) = (if whole.is_empty() { Some(0) } else { whole.parse::<u128>().ok() }) else { return false; };
    const MAX: u128 = (1u128 << 96) - 1; // System.Decimal's magnitude; precision rounding remains unchecked.
    if integer > MAX { return false; }
    let fraction = fraction.trim_end_matches('0');
    if fraction.len() > 28 || format!("{whole}{fraction}").parse::<u128>().map_or(true, |v| v > MAX) { gaps.insert("decimal:precision-rounding".into()); }
    true
}

fn datetime(value: &str, gaps: &mut BTreeSet<String>) -> bool {
    use chrono::{Datelike, Timelike};
    if !value.contains('T') && pattern(r"([0-9]{4}|[0-9:+.Z-]*[-:][0-9:+.Z-]*)", value, gaps) {
        // XmlConvert also accepts legacy XSD date/time fragments, not just full OOXML timestamps.
        gaps.insert("datetime:non-timestamp".into());
        return true;
    }
    if !pattern(r"[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(\.[0-9]+)?(Z|[+-][0-9]{2}:[0-9]{2})?", value, gaps) { return false; }
    let parsed =
        chrono::DateTime::parse_from_rfc3339(value).map(|t| t.naive_local()).or_else(|_| chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S%.f"));
    parsed.is_ok_and(|t| (1..=9999).contains(&t.year()) && t.nanosecond() < 1_000_000_000)
}

fn boolean(kind: &str, value: &str) -> Option<bool> {
    let value = match kind { "BooleanValue" => value.trim_matches(xml::space), "OnOffValue" => value, _ => return None };
    match value {
        "true" | "1" => Some(true), "false" | "0" => Some(false), "on" if kind == "OnOffValue" => Some(true), "off" if kind == "OnOffValue" => Some(false),
        _ => None
    }
}

fn check_enum(definition: &Value, value: &str, gaps: &mut BTreeSet<String>) -> bool {
    if arr(&definition["Facets"]).iter().any(|f| f.get("Version").is_some()) { gaps.insert(format!("enum-facet-version:{}", s(&definition["full_name"]))); }
    has_facet(definition, value)
}

fn lexical(kind: &str, value: &str, gaps: &mut BTreeSet<String>) -> bool {
    let number = value.trim_matches(xml::space);
    match kind {
        "StringValue" => true,
        "BooleanValue" | "OnOffValue" => boolean(kind, value).is_some(),
        "TrueFalseValue" => ["true", "false", "t", "f"].contains(&value),
        "TrueFalseBlankValue" => ["true", "false", "t", "f", ""].contains(&value),
        "Int16Value" => number.parse::<i16>().is_ok(),
        "Int32Value" => number.parse::<i32>().is_ok(),
        "Int64Value" | "IntegerValue" => number.parse::<i64>().is_ok(),
        "UInt16Value" => number.parse::<u16>().is_ok(),
        "UInt32Value" => number.parse::<u32>().is_ok(),
        "UInt64Value" => number.parse::<u64>().is_ok(),
        "ByteValue" => number.parse::<u8>().is_ok(),
        "SByteValue" => number.parse::<i8>().is_ok(),
        "DoubleValue" | "SingleValue" => float(number, kind == "SingleValue").is_some(),
        "DecimalValue" => decimal(number, gaps),
        "DateTimeValue" => datetime(number, gaps),
        "Base64BinaryValue" => base64(value).is_some(),
        "HexBinaryValue" => value.len() % 2 == 0 && value.bytes().all(|c| c.is_ascii_hexdigit()),
        _ if kind.starts_with("ListValue<") => {
            let item_kind = &kind[10..kind.len() - 1];
            !value.trim().is_empty() && value.split_whitespace().all(|v| lexical(item_kind, v, gaps))
        }
        _ if kind.starts_with("EnumValue<") => {
            let name = kind.trim_start_matches("EnumValue<").trim_end_matches('>');
            match facade_index().enums.get(name) { Some(e) => check_enum(e, value, gaps), None => { gaps.insert(format!("enum-source:{name}")); true } }
        }
        _ => { gaps.insert(format!("lexical:{kind}")); true }
    }
}

fn validator(v: &Value, value: &str, kind: &str, lexical_ok: bool, gaps: &mut BTreeSet<String>) -> bool {
    let name = s(&v["Name"]);
    let override_type = s(&v["Type"]);
    let kind = if override_type.is_empty() { kind }
    else if let Some(kind) = schema()["simple_types"][override_type].as_str() { kind } else {
        let definition = &schema()["enums"][override_type];
        if name == "EnumValidator" && !definition.is_null() { return check_enum(definition, value, gaps); }
        gaps.insert(format!("validator-type:{override_type}"));
        return true;
    };
    if v["IsList"] == true {
        if !arr(&v["Arguments"]).is_empty() { gaps.insert(format!("list-facets:{name}")); }
        return lexical(&format!("ListValue<{kind}>"), value, gaps);
    }
    if override_type.is_empty() { if !lexical_ok { return false; } }
    else if !lexical(kind, value, gaps) { return false; }
    let numeric = matches!(
        kind, "ByteValue" | "SByteValue" | "Int16Value" | "UInt16Value" | "Int32Value" | "UInt32Value" | "Int64Value" | "UInt64Value" | "IntegerValue"
            | "DoubleValue" | "SingleValue"
    );
    match name {
        "StringValidator" => (),
        // SDK TryGetValue applies bounds only to numeric primitives, not booleans, decimals or dates.
        "NumberValidator" if numeric => (),
        "NumberValidator" | "RequiredValidator" | "OfficeVersionValidator" => return true,
        _ => { gaps.insert(format!("validator:{name}")); return true; }
    }
    let number = value.trim_matches(xml::space);
    let length = || {
        (if kind == "HexBinaryValue" { value.len() / 2 }
        else if kind == "Base64BinaryValue" { base64(value).map_or(0, |b| b.len()) }
        else { value.encode_utf16().count() }) as i128
    };
    arr(&v["Arguments"]).iter().all(|a| {
        let key = s(&a["Name"]);
        let val = s(&a["Value"]);
        if key.starts_with("Is") && val.eq_ignore_ascii_case("false") { return true; }
        let bound = val.parse::<i128>().ok();
        // The schema's bounds are all far below 2^53, so f64 holds them exactly.
        let compare = |b: i128, holds: fn(Ordering) -> bool| float(number, kind == "SingleValue").and_then(|n| n.partial_cmp(&(b as f64))).is_some_and(holds);
        match (key, bound) {
            ("MinInclusive", Some(b)) => compare(b, Ordering::is_ge), ("MaxInclusive", Some(b)) => compare(b, Ordering::is_le),
            ("MinExclusive", Some(b)) => compare(b, Ordering::is_gt), ("MaxExclusive", Some(b)) => compare(b, Ordering::is_lt),
            ("IsPositive", _) => compare(0, Ordering::is_gt), ("IsNonNegative", _) => compare(0, Ordering::is_ge), ("MinLength", Some(b)) => length() >= b,
            ("MaxLength", Some(b)) => length() <= b, ("Length", Some(b)) => length() == b, ("Pattern", _) => pattern(val, value, gaps),
            ("IsId", _) => xml::is_local(value), ("IsNcName", _) => xml::is_local(value) && length() <= 255, ("IsQName", _) => xml::is_qname(value),
            ("IsToken", _) => !value.starts_with(' ') && !value.ends_with(' ') && !value.contains("  ") && !value.contains(['\t', '\n', '\r']),
            _ => { gaps.insert(format!("facet:{name}.{key}")); true }
        }
    })
}

fn applicable(v: &Value, target: &str) -> bool {
    let version = s(&v["Version"]);
    version.is_empty() || if v["IsInitialVersion"].as_bool().unwrap_or(false) { available(version, target) } else { version == target }
}

fn check_value(kind: &str, validators: &[Value], value: &str, target: &str, gaps: &mut BTreeSet<String>) -> Vec<String> {
    let mut errors = Vec::new();
    let lexical_ok = lexical(kind, value, gaps);
    if !lexical_ok { errors.push("lexical".into()); }
    let mut unions: HashMap<i64, Vec<(bool, BTreeSet<String>)>> = HashMap::new();
    for v in validators.iter().filter(|v| applicable(v, target)) {
        let mut local = BTreeSet::new();
        let valid = validator(v, value, kind, lexical_ok, &mut local);
        if let Some(id) = v["UnionId"].as_i64() { unions.entry(id).or_default().push((valid, local)); } else {
            gaps.extend(local);
            if !valid { errors.push(format!("facet:{}", s(&v["Name"]))); }
        }
    }
    for branches in unions.values() {
        if branches.iter().any(|(valid, gaps)| *valid && gaps.is_empty()) { continue; }
        if branches.iter().any(|(valid, _)| *valid) { for (_, local) in branches { gaps.extend(local.iter().cloned()); } } else { errors.push("union".into()); }
    }
    errors
}

fn check_attr(a: &Value, value: Option<&str>, target: &str, gaps: &mut BTreeSet<String>) -> Vec<String> {
    let (validators, present) = (arr(&a["Validators"]), available(s(&a["Version"]), target));
    let Some(value) = value else {
        let optional = |v: &Value| arr(&v["Arguments"]).iter().any(|arg| s(&arg["Name"]) == "IsRequired" && s(&arg["Value"]).eq_ignore_ascii_case("false"));
        let required = present && validators.iter().any(|v| applicable(v, target) && s(&v["Name"]) == "RequiredValidator" && !optional(v));
        return if required { vec!["required".into()] } else { Vec::new() };
    };
    let mut errors = if present { Vec::new() } else { vec!["version".into()] };
    errors.extend(check_value(s(&a["Type"]), validators, value, target, gaps));
    errors
}

fn typed_descriptor(type_id: &str, property: &str) -> Result<&'static Value> {
    let attrs = arr(&schema()["types"][type_id]["attributes"]);
    attrs.iter().find(|a| s(&a["PropertyName"]) == property).ok_or_else(|| Error::Invalid("unknown typed attribute".into()))
}

fn checked_attribute(a: &Value, property: &str, value: &str, writing: bool) -> Result<()> {
    let mut gaps = BTreeSet::new();
    let errors = check_attr(a, Some(value), "Microsoft365", &mut gaps);
    if !errors.is_empty() { return Err(invalid(format!("{property}: {value:?}: {}", errors.join(", ")))); }
    if writing && !gaps.is_empty() {
        return Err(Error::Unsupported(format!("Unchecked setter constraints: {}", gaps.into_iter().collect::<Vec<_>>().join(", "))));
    }
    Ok(())
}

#[pyfunction]
pub fn typed_attribute(xml: &Xml, id: usize, type_id: &str, property: &str) -> Result<Option<String>> {
    let doc = xml.read()?;
    check_type(&doc, id, Some(type_id))?;
    let a = typed_descriptor(type_id, property)?;
    let Some(value) = attribute(doc.node(id)?, s(&a["QName"])) else { return Ok(None); };
    checked_attribute(a, property, value, false)?;
    Ok(Some(match boolean(s(&a["Type"]), value) { Some(true) => "true", Some(false) => "false", None => value }.into()))
}

#[pyfunction]
pub fn set_typed_attribute(xml: &Xml, id: usize, type_id: &str, property: &str, value: &str) -> Result<()> {
    let a = typed_descriptor(type_id, property)?;
    checked_attribute(a, property, value, true)?;
    let (uri, local) = expanded(s(&a["QName"]));
    xml.edit(|doc| {
        check_type(doc, id, Some(type_id))?;
        if uri.is_empty() { return doc.set_attribute(id, uri, local, value, None); }
        doc.set_attribute_ns(id, uri, local, value, prefix_of(uri)).map(|_| ())
    })
}

fn particle_occurs(p: &Value, target: &str) -> Option<(usize, usize)> {
    let version = |o: &Value| if o["IncludeVersion"].as_bool().unwrap_or(false) { rank(s(&o["Version"])) } else { rank(s(&p["InitialVersion"])) };
    let occurs = arr(&p["Occurs"]);
    if occurs.is_empty() { return available(s(&p["InitialVersion"]), target).then_some((1, 1)); }
    let target_rank = rank(target)?;
    occurs.iter().filter(|o| version(o).is_some_and(|v| v <= target_rank)).max_by_key(|o| version(o))
        .map(|o| (o["Min"].as_u64().unwrap_or(0) as usize, o["Max"].as_u64().unwrap_or(0) as usize))
}

/// Every member of an `All` is an element that can appear once or not at all.
enum Term { Element(&'static str), Sequence(Vec<Particle>), Choice(Vec<Particle>), Any(&'static str), All(Vec<Particle>), Unsupported(&'static str) }

struct Particle { occurs: [Option<(usize, usize)>; 7], require_filter: bool, term: Term }

impl Particle {
    fn compile(p: &'static Value) -> Self {
        let items = || arr(&p["Items"]).iter().map(Self::compile).collect();
        let optional = |item: &Self| matches!(item.term, Term::Element(_)) && item.occurs.iter().flatten().all(|&occurs| occurs == (0, 1));
        let term = if let Some(name) = p["Name"].as_str() { Term::Element(name) } else {
            match (s(&p["Kind"]), s(&p["Namespace"])) {
                ("Sequence" | "Group", _) => Term::Sequence(items()),
                ("Choice", _) => Term::Choice(items()),
                ("All", _) => {
                    let members: Vec<_> = items();
                    if members.iter().all(optional) { Term::All(members) } else { Term::Unsupported("all-member") }
                }
                ("Any", namespace @ ("" | "##any" | "##local" | "##other" | "##targetNamespace")) => Term::Any(namespace),
                (other, _) => Term::Unsupported(other),
            }
        };
        Self { occurs: std::array::from_fn(|i| particle_occurs(p, VERSIONS[i])), require_filter: p["RequireFilter"].as_bool().unwrap_or(false), term }
    }

    /// Child names grouped by the slots they fill in order, names whose slot is ambiguous, and whether other children can appear.
    fn slots(&self) -> (Vec<HashSet<QName>>, HashSet<QName>, bool) {
        let (items, unordered) = match &self.term {
            Term::Element(name) => return (vec![HashSet::from([expanded(qname(name))])], HashSet::new(), false), Term::Sequence(items) => (items, false),
            Term::Choice(items) | Term::All(items) => (items, true), Term::Any(_) | Term::Unsupported(_) => return (Vec::new(), HashSet::new(), true)
        };
        let mut slots = Vec::new();
        let mut ambiguous = HashSet::new();
        let mut unknown = false;
        for item in items {
            let (groups, names, wildcard) = item.slots();
            ambiguous.extend(names);
            unknown |= wildcard;
            if unordered && groups.len() > 1 { ambiguous.extend(groups.iter().flatten().copied()); }
            slots.extend(groups);
        }
        let names: HashSet<_> = slots.iter().flatten().copied().collect();
        if unordered { slots = vec![names.clone()]; }
        if slots.len() > 1 && self.occurs.iter().flatten().any(|&(_, max)| max != 1) {
            ambiguous.extend(&names);
            slots = vec![names];
        }
        (slots, ambiguous, unknown)
    }

    fn child_order(&self) -> HashMap<QName, usize> {
        let (slots, mut ambiguous, unknown) = self.slots();
        let mut order = HashMap::new();
        if unknown { return order; }
        for (rank, names) in slots.into_iter().enumerate() { for name in names { if order.insert(name, rank).is_some() { ambiguous.insert(name); } } }
        order.retain(|name, _| !ambiguous.contains(name));
        order
    }

    fn has_any(&self) -> bool {
        match &self.term { Term::Any(_) => true, Term::Sequence(items) | Term::Choice(items) | Term::All(items) => items.iter().any(Self::has_any), _ => false }
    }
}

/// Positions between `children`, from 0 before the first to `children.len()` after the last.
type Positions = BTreeSet<usize>;

/// `furthest` is the last position any path reached, so the child there is the first that doesn't fit.
struct Matcher<'a> { children: &'a [(&'a str, &'a str)], parent_uri: &'a str, target: usize, gaps: BTreeSet<String>, furthest: usize }

impl Matcher<'_> {
    /// Every position where `particle` can finish when it begins at one of `starts`. Repeats continue only from newly reached positions, so each is visited once.
    fn ends(&mut self, particle: &Particle, starts: &Positions) -> Positions {
        let Some((min, max)) = particle.occurs[self.target] else { return starts.clone(); };
        if starts.is_empty() { return Positions::new(); }
        if particle.require_filter { self.gaps.insert("particle:RequireFilter".into()); }
        let mut reached = starts.clone();
        for _ in 0..min { reached = self.once(&particle.term, &reached); }
        let mut latest = reached.clone();
        let mut count = min;
        while !latest.is_empty() && (max == 0 || count < max) {
            latest = &self.once(&particle.term, &latest) - &reached;
            reached.extend(&latest);
            count += 1;
        }
        reached
    }

    /// The positions after a child whose type and namespace pass `fits`.
    fn step(&self, starts: &Positions, fits: impl Fn(&str, &str) -> bool) -> Positions {
        starts.iter().filter(|&&at| self.children.get(at).is_some_and(|(id, uri)| fits(id, uri))).map(|at| at + 1).collect()
    }
    fn once(&mut self, term: &Term, starts: &Positions) -> Positions {
        let (children, parent, target) = (self.children, self.parent_uri, self.target);
        let ends: Positions = match term {
            Term::Element(name) => self.step(starts, |id, _| id == *name),
            Term::Any(namespace) => self.step(starts, |_, uri| match *namespace {
                "##local" => uri.is_empty(), "##other" => uri.is_empty() || uri != parent, "##targetNamespace" => uri == parent, _ => true
            }),
            Term::Sequence(items) => items.iter().fold(starts.clone(), |at, item| self.ends(item, &at)),
            Term::Choice(items) => items.iter().flat_map(|item| self.ends(item, starts)).collect(),
            Term::All(members) => {
                let member = |id: &str| members.iter().any(|m| m.occurs[target].is_some() && matches!(m.term, Term::Element(name) if name == id));
                starts.iter().flat_map(|&at| {
                    let mut seen = HashSet::new();
                    at..=at + children[at..].iter().take_while(|(id, _)| member(id) && seen.insert(*id)).count()
                }).collect()
            }
            Term::Unsupported(kind) => { self.gaps.insert(format!("particle:{kind}")); Positions::new() }
        };
        self.furthest = self.furthest.max(ends.last().copied().unwrap_or(0));
        ends
    }
}

fn ignorable(doc: &Document, id: usize, uri: &str) -> bool {
    if uri.is_empty() { return false; }
    ancestors(doc, id).filter_map(Node::element)
        .any(|a| a.attribute(MC, "Ignorable").is_some_and(|v| v.split_whitespace().any(|prefix| a.namespace(prefix) == Some(uri))))
}
fn namespace_available(uri: &str, target: &str) -> bool { !uri.is_empty() && NAMESPACES.iter().any(|&(_, u, v)| u == uri && available(v, target)) }
fn process_content(doc: &Document, id: usize) -> bool {
    let name = &doc.element(id).unwrap().name;
    ancestors(doc, id).filter_map(Node::element).any(|a| {
        a.attribute(MC, "ProcessContent").is_some_and(|v| {
            v.split_whitespace().any(|q| {
                q.split_once(':').is_some_and(|(prefix, local)| {
                    !prefix.is_empty() && a.namespace(prefix) == Some(name.uri.as_str()) && (local == "*" || local == name.local)
                })
            })
        })
    })
}

fn mc_issue(issues: &mut Vec<Value>, id: usize, rule: &str, expected: &str, actual: impl Into<Value>) {
    let provenance = json!({"source":"SDK CompatibilityRuleAttributesValidator / AlternateContentValidator"});
    issues.push(issue(rule, "markup-compatibility", id, expected, actual, &provenance));
}

fn requires_prefixes(e: &Element, mut ok: impl FnMut(&str) -> bool) -> bool {
    let Some(v) = e.attribute("", "Requires") else { return false };
    let mut prefixes = v.split_whitespace().peekable();
    prefixes.peek().is_some() && prefixes.all(|p| e.namespace(p).filter(|u| !u.is_empty()).is_some_and(&mut ok))
}

// SDK CompatibilityRuleAttributesValidator and AlternateContentValidator. Validation never rewrites the stored XML.
fn mc_validate(doc: &Document, id: usize, issues: &mut Vec<Value>) {
    let e = doc.element(id).unwrap();
    if e.name.uri != MC && !e.attributes.iter().any(|a| a.name.uri == MC) { return; }
    let defined = |prefix: &str| e.namespace(prefix).filter(|uri| !prefix.is_empty() && !uri.is_empty());
    for name in ["Ignorable", "MustUnderstand"] {
        if let Some(value) = e.attribute(MC, name).filter(|v| v.split_whitespace().any(|prefix| defined(prefix).is_none())) {
            mc_issue(issues, id, &format!("mc-{name}"), "declared namespace prefixes", value);
        }
    }
    let local_ignorable: Vec<_> = e.attribute(MC, "Ignorable").unwrap_or("").split_whitespace().filter_map(defined).collect();
    let directive = |name| e.attribute(MC, name).filter(|v| !v.trim().is_empty());
    for name in ["PreserveElements", "PreserveAttributes", "ProcessContent"] {
        if let Some(value) = directive(name) {
            let valid = !local_ignorable.is_empty() && value.split_whitespace().all(|q| {
                q.split_once(':').is_some_and(|(prefix, local)| {
                    (local == "*" || xml::is_local(local)) && defined(prefix).is_some_and(|uri| local_ignorable.contains(&uri))
                })
            });
            if !valid { mc_issue(issues, id, &format!("mc-{name}"), "QNames in this element's Ignorable namespaces", value); }
        }
    }
    let wrapper = e.name.uri == MC && ["AlternateContent", "Choice", "Fallback"].contains(&e.name.local.as_str());
    let has_process_content = directive("ProcessContent").is_some();
    for a in &e.attributes {
        if a.name.uri == XML_NS && ["lang", "space"].contains(&a.name.local.as_str()) && (wrapper || has_process_content) {
            mc_issue(issues, id, "mc-xml-attribute", "no xml:lang/xml:space on MC or ProcessContent host", a.name.local.as_str());
        }
        if wrapper && a.name.uri.is_empty() && !(e.name.local == "Choice" && a.name.local == "Requires") {
            mc_issue(issues, id, "mc-unprefixed-attribute", "prefixed MC attributes", a.name.local.as_str());
        }
    }
    if e.name.uri != MC { return; }
    if e.name.local == "Choice" {
        if !requires_prefixes(e, |_| true) { mc_issue(issues, id, "mc-requires", "Requires with declared prefixes", json!(e.attribute("", "Requires"))); }
    } else if e.name.local == "AlternateContent" {
        let branches = children(doc, id);
        let (mut choices, mut fallback, mut valid) = (0, false, !branches.is_empty());
        for branch in branches {
            match doc.element(branch).unwrap().name.expanded() {
                (MC, "Choice") => {
                    valid &= !fallback;
                    choices += 1;
                    mc_validate(doc, branch, issues);
                }
                (MC, "Fallback") => {
                    valid &= choices > 0 && !fallback;
                    fallback = true;
                    mc_validate(doc, branch, issues);
                }
                _ => valid = false,
            }
        }
        if !valid || choices == 0 {
            mc_issue(issues, id, "mc-content", "one or more Choices followed by at most one Fallback", "invalid branch sequence");
        }
    }
}

fn effective(doc: &Document, id: usize, target: &str, mut report: Option<&mut Report>) -> Vec<usize> {
    let mut result = Vec::new();
    for child in children(doc, id) {
        let e = doc.element(child).unwrap();
        if e.name.expanded() == (MC, "AlternateContent") {
            if let Some(r) = &mut report { mc_validate(doc, child, &mut r.issues); }
            let branches = children(doc, child);
            let find = |fits: &dyn Fn(&Element) -> bool| branches.iter().copied().find(|&branch| fits(doc.element(branch).unwrap()));
            let supported = |b: &Element| requires_prefixes(b, |uri| namespace_available(uri, target));
            let selected = find(&|b| b.name.expanded() == (MC, "Choice") && supported(b)).or_else(|| find(&|b| b.name.expanded() == (MC, "Fallback")));
            if let Some(r) = &mut report {
                r.skipped.push(json!({"reason":"unselected-mc-branches","node":child,
                    "selected":selected.map(|branch| &doc.element(branch).unwrap().name.local)}));
            }
            if let Some(branch) = selected { result.extend(effective(doc, branch, target, report.as_deref_mut())); }
        } else if ignorable(doc, child, &e.name.uri)
            && !schema_index().element_versions.get(&e.name.expanded()).is_some_and(|version| Some(*version) <= rank(target)) {
                if process_content(doc, child) {
                    if let Some(r) = &mut report { mc_validate(doc, child, &mut r.issues); }
                    result.extend(effective(doc, child, target, report.as_deref_mut()));
                } else if let Some(r) = &mut report { r.skipped.push(json!({"reason":"ignorable-unknown","node":child})); }
            } else { result.push(child); }
    }
    result
}

/// The elements whose innermost ancestors, themselves included, match `path`.
fn path_nodes(doc: &Document, path: &[QName], target: &str) -> Vec<usize> {
    fn visit<'a>(doc: &'a Document, id: usize, path: &[QName], target: &str, lineage: &mut Vec<(&'a str, &'a str)>, result: &mut Vec<usize>) {
        lineage.push(doc.element(id).unwrap().name.expanded());
        if lineage.ends_with(path) { result.push(id); }
        for child in effective(doc, id, target, None) { visit(doc, child, path, target, lineage, result); }
        lineage.pop();
    }
    let mut result = Vec::new();
    visit(doc, doc.root, path, target, &mut Vec::new(), &mut result);
    result
}
/// An attribute's value, or `None` when it is absent or empty.
fn filled(e: &Element, (uri, local): QName) -> Option<&str> { e.attribute(uri, local).filter(|v| !v.is_empty()) }
fn path_values<'a>(doc: &'a Document, path: &[QName], attr: QName, target: &str) -> impl Iterator<Item = String> + use<'a> {
    path_nodes(doc, path, target).into_iter().filter_map(move |id| filled(doc.element(id).unwrap(), attr).map(str::to_owned))
}

struct Rule { number: usize, source: &'static Value, check: Option<Check> }
/// The forms of SDK Schematron test that we evaluate.
enum Check {
    /// The elements at `path` have distinct values of `attr`.
    Unique { path: Vec<QName>, attr: QName },
    /// `attr` holds the ID of a relationship of this type.
    Relationship { attr: QName, kind: &'static str },
    /// An element at `path` in `part` has the value of `attr` as its `key`.
    Reference { part: &'static str, path: Vec<QName>, key: QName, attr: QName },
}
impl Check {
    fn compile(test: &'static str) -> Option<Self> {
        let names = |path: &'static str| path.split('/').filter(|p| !p.is_empty()).map(expanded).collect();
        if let Some(rest) = test.strip_prefix("count(distinct-values(") {
            let (query, repeated) = rest.split_once(")) = count(")?;
            if repeated.strip_suffix(')') != Some(query) || !query.chars().all(|c| c.is_ascii_alphanumeric() || ":/_-@.".contains(c)) { return None; }
            let (path, attr) = query.rsplit_once("/@")?;
            return Some(Self::Unique { path: names(path), attr: expanded(attr) });
        }
        if let Some(rest) = test.strip_prefix("document(rels)//r:Relationship[@Id = current()/@") {
            let (attr, kind) = rest.split_once("]/@Type = '")?;
            return Some(Self::Relationship { attr: expanded(attr), kind: kind.strip_suffix('\'')? });
        }
        // The cross-part lookup grammar, not individual Word reference IDs.
        let (part, rest) = test.strip_prefix("Index-of(document('Part:")?.split_once("')//")?;
        let (path, rest) = rest.split_once("/@")?;
        let (key, attr) = rest.trim_end_matches(')').split_once(", @")?;
        Some(Self::Reference { part, path: names(path), key: expanded(key), attr: expanded(attr) })
    }
}
/// The parts that cross-part rules look in, as paths from the part being checked.
pub(crate) fn reference_parts() -> HashSet<&'static str> {
    schema_index().semantics.values().flatten().filter_map(|rule| if let Some(Check::Reference { part, .. }) = &rule.check { Some(*part) } else { None })
        .collect()
}

/// Validates one document. Each set of values that semantic rules compare is read once.
struct Analyzer<'a> {
    doc: &'a Document, target: &'a str, dependencies: &'a HashMap<String, &'a Document>, relationships: Option<&'a HashMap<String, String>>,
    complete_dependencies: bool, duplicates: HashMap<&'static str, HashSet<String>>, references: HashMap<&'static str, HashSet<String>>, report: Report
}
impl Analyzer<'_> {
    fn gap(&mut self, gap: String) { self.report.gaps.insert(gap); }
    fn issue(&mut self, rule: &str, node: usize, expected: impl Into<Value>, actual: impl Into<Value>, t: &Value) {
        self.report.issues.push(issue(rule, "schema", node, expected, actual, &t["source"]));
    }
    fn check_attributes(&mut self, id: usize, type_id: &str, t: &Value) -> Result<()> {
        let (doc, target) = (self.doc, self.target);
        let (e, declared) = (doc.element(id)?, arr(&t["attributes"]));
        for a in declared {
            let (uri, local) = expanded(s(&a["QName"]));
            if !available(s(&a["Version"]), target) && ignorable(doc, id, uri) { continue; }
            let value = e.attribute(uri, local);
            for error in check_attr(a, value, target, &mut self.report.gaps) { self.issue(&format!("attribute-{error}"), id, a.clone(), json!(value), t); }
        }
        for a in &e.attributes {
            let (uri, local) = a.name.expanded();
            if uri == MC {
                if !["Ignorable", "MustUnderstand", "PreserveElements", "PreserveAttributes", "ProcessContent"].contains(&local) {
                    self.gap(format!("mc:{local}"));
                }
            } else if uri != XML_NS && !ignorable(doc, id, uri) && !declared.iter().any(|v| expanded(s(&v["QName"])) == (uri, local)) {
                if t["unresolved_base"].is_null() { self.issue("undeclared-attribute", id, "declared attribute", json!([uri, local]), t); }
                else { self.gap(format!("undeclared-attribute:{type_id}:{{{uri}}}{local}")); }
            }
        }
        Ok(())
    }
    /// Check `children` against the type's content model. `types` are their types, `None` for a child the model doesn't know.
    fn check_children(&mut self, id: usize, type_id: &str, t: &Value, children: &[usize], types: &[Option<&str>]) -> Result<()> {
        let doc = self.doc;
        let name = |at: usize| json!(children.get(at).map(|&c| doc.live(c).element().unwrap().name.expanded()));
        if let Some(particle) = schema_index().particles.get(type_id) {
            let slots: Vec<_> = children.iter().zip(types).map(|(&c, t)| Ok((t.unwrap_or(""), doc.element(c)?.name.uri.as_str()))).collect::<Result<_>>()?;
            let parent_uri = &doc.element(id)?.name.uri;
            let mut matcher = Matcher { children: &slots, parent_uri, target: rank(self.target).unwrap() as usize, gaps: BTreeSet::new(), furthest: 0 };
            let accepted = matcher.ends(particle, &Positions::from([0])).contains(&children.len());
            if !accepted && matcher.gaps.is_empty() {
                let at = matcher.furthest;
                self.issue("child-particle", *children.get(at).unwrap_or(&id), t["particle"].clone(), name(at), t);
            }
            self.report.gaps.extend(matcher.gaps);
        } else if !children.is_empty() {
            if t["is_leaf"] == true && t["unresolved_base"].is_null() { self.issue("leaf-child", children[0], "no element children", name(0), t); }
            else { self.gap(format!("missing-content-model:{type_id}")); }
        }
        Ok(())
    }
    fn check_text(&mut self, id: usize, t: &Value) -> Result<()> {
        let text = self.doc.text(id)?;
        for error in check_value("StringValue", arr(&t["validators"]), &text, self.target, &mut self.report.gaps) {
            self.issue(&format!("element-{error}"), id, t["validators"].clone(), text.as_str(), t);
        }
        if t["is_text"] != true && !text.trim().is_empty() { self.issue("element-only-content", id, "no non-whitespace character data", text, t); }
        Ok(())
    }
    /// Whether `n` satisfies `rule`, or `None` when we cannot tell.
    fn satisfies(&mut self, rule: &Rule, n: &Node) -> Option<bool> {
        let test = s(&rule.source["Test"]);
        if !available(s(&rule.source["Version"]), self.target) { return Some(true); }
        let (doc, target, e) = (self.doc, self.target, n.element()?);
        match rule.check.as_ref()? {
            Check::Unique { path, attr } => {
                // Contextual element types and ancestor-scoped constraints need their own SDK interpretation.
                let global = if path.len() == 1 { resolve(n, None).is_some() } else { doc.element(doc.root).unwrap().name.expanded() == path[0] };
                if !global { return None; }
                let Some(value) = filled(e, *attr) else { return Some(true) };
                let duplicates = self.duplicates.entry(test).or_insert_with(|| {
                    let mut seen = HashSet::new();
                    path_values(doc, path, *attr, target).filter(|value| !seen.insert(value.clone())).collect()
                });
                Some(!duplicates.remove(value)) // Report once per repeated value, as the SDK does.
            }
            Check::Relationship { attr, kind } => {
                let Some(value) = filled(e, *attr) else { return Some(true) };
                let Some(relationships) = self.relationships else { self.gap("relationships".into()); return None; };
                Some(relationships.get(value).is_some_and(|actual| actual == kind))
            }
            Check::Reference { part, path, key, attr } => {
                let Some(value) = filled(e, *attr) else { return Some(true) };
                let Some(doc) = self.dependencies.get(*part) else {
                    if self.complete_dependencies { return Some(false); }
                    self.gap(format!("dependency:{part}"));
                    return None;
                };
                Some(self.references.entry(test).or_insert_with(|| path_values(doc, path, *key, target).collect()).contains(value))
            }
        }
    }
    fn run(mut self) -> Result<Report> {
        let (doc, target) = (self.doc, self.target);
        let mut active = vec![(doc.root, resolve(doc.node(doc.root)?, None))];
        while let Some((id, type_id)) = active.pop() {
            mc_validate(doc, id, &mut self.report.issues);
            let children = effective(doc, id, target, Some(&mut self.report));
            let types: Vec<_> = children.iter().map(|&c| resolve(doc.live(c), type_id)).collect();
            // A type with a wildcard accepts children it doesn't name, which then have their own root types.
            let wildcard = type_id.and_then(|id| schema_index().particles.get(id)).is_some_and(Particle::has_any);
            active.extend(children.iter().zip(&types).map(|(&c, &t)| (c, t.or_else(|| if wildcard { resolve(doc.live(c), None) } else { None }))));
            let name = doc.element(id)?.name.expanded();
            let Some(type_id) = type_id else { self.gap(format!("untyped:{{{}}}{}", name.0, name.1)); continue; };
            let t = &schema()["types"][type_id];
            self.report.nodes += 1;
            if !t["unresolved_base"].is_null() { self.gap(format!("source-base:{type_id}:{}", s(&t["unresolved_base"]))); }
            if !available(s(&t["version"]), target) { self.issue("element-version", id, s(&t["version"]), target, t); }
            self.check_attributes(id, type_id, t)?;
            self.check_children(id, type_id, t, &children, &types)?;
            self.check_text(id, t)?;
            for rule in schema_index().semantics.get(&name).into_iter().flatten() {
                let Some(valid) = self.satisfies(rule, doc.node(id)?) else { self.gap(format!("semantic:sdk-schematron-{}", rule.number)); continue; };
                self.report.semantic_checks += 1;
                if !valid {
                    let name = format!("sdk-schematron-{}", rule.number);
                    self.report.issues.push(issue(&name, "semantic", id, s(&rule.source["Test"]), "constraint not satisfied", rule.source));
                }
            }
        }
        Ok(self.report)
    }
}

pub fn analyze_document(
    doc: &Document, target: &str, dependencies: &HashMap<String, &Document>, relationships: Option<&HashMap<String, String>>, complete_dependencies: bool
) -> Result<Report> {
    check_target(target)?;
    Analyzer { doc, target, dependencies, relationships, complete_dependencies, duplicates: HashMap::new(), references: HashMap::new(),
        report: Report::default() }.run()
}

pub fn analyze_tree(
    xml: &Xml, target: &str, dependencies: &HashMap<String, Xml>, relationships: Option<&HashMap<String, String>>, complete_dependencies: bool
) -> Result<Report> {
    let doc = xml.read()?;
    let guards = dependencies.iter().map(|(name, xml)| Ok((name, xml.read()?))).collect::<Result<Vec<_>>>()?;
    let deps = guards.iter().map(|(name, doc)| ((*name).clone(), &**doc)).collect();
    analyze_document(&doc, target, &deps, relationships, complete_dependencies)
}

#[pyfunction]
#[pyo3(signature=(xml, target="Microsoft365", dependencies=None, relationships=None, complete_dependencies=false))]
pub fn analyze(
    py: Python<'_>, xml: &Xml, target: &str, dependencies: Option<HashMap<String, PyRef<'_, Xml>>>, relationships: Option<HashMap<String, String>>,
    complete_dependencies: bool) -> Result<String> {
    let deps = dependencies.unwrap_or_default().into_iter().map(|(name, xml)| (name, (*xml).clone())).collect();
    py.detach(|| analyze_tree(xml, target, &deps, relationships.as_ref(), complete_dependencies).map(|report| report.json(target).to_string()))
}
