//! Imported part declarations: discovery, creation, stories and package validation.
use crate::error::{invalid, unique, unsupported, Result};
use crate::package::{Package, PackageData, Part, Relationship};
use crate::schema::{analyze_tree, arr, available, check_target, expanded, namespace, prefix_of, rank, reference_parts, s, schema, Report};
use crate::text;
use crate::xml::{Document, Element, Xml};
use pyo3::prelude::*;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::OnceLock;

fn part(name: Option<&str>) -> &'static Value { &schema()["parts"][name.unwrap_or("")] }
type PartRules = BTreeMap<&'static str, (&'static Value, &'static Value)>;
type RootName = (&'static str, &'static str);
#[derive(Default)]
struct PartIndex {
    roots: HashMap<&'static str, Option<RootName>>, rules: HashMap<&'static str, PartRules>,
    by_types: HashMap<(&'static str, &'static str), Option<&'static str>>, known_kinds: HashMap<&'static str, u8>, empty: PartRules
}
fn part_index() -> &'static PartIndex {
    static INDEX: OnceLock<PartIndex> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut index = PartIndex::default();
        let mut roots: HashMap<&str, HashSet<_>> = HashMap::new();
        for t in schema()["types"].as_object().unwrap().values() {
            let name = expanded(s(&t["qname"]));
            roots.entry(name.1).or_default().insert(name);
        }
        for (name, info) in schema()["parts"].as_object().unwrap() {
            let local = s(&info["RootElement"]);
            let root = if let Some(root) = info["Root"].as_str() { Some((expanded(root).0, local)) }
            else { roots.get(local).filter(|names| names.len() == 1).and_then(|names| names.iter().next().copied()) };
            index.roots.insert(name, root);
            index.by_types.entry((s(&info["RelationshipType"]), s(&info["ContentType"]))).and_modify(|slot| *slot = None).or_insert(Some(name));
            if let Some(version) = rank(s(&info["Version"])) {
                index.known_kinds.entry(s(&info["RelationshipType"])).and_modify(|v| *v = (*v).min(version)).or_insert(version);
            }
            index.rules.insert(name, arr(&info["Children"]).iter().filter_map(|rule| {
                let info = part(rule["Name"].as_str());
                info["RelationshipType"].as_str().map(|kind| (kind, (rule, info)))
            }).collect());
        }
        index
    })
}
fn rules(name: Option<&str>) -> &'static PartRules { part_index().rules.get(name.unwrap_or("")).unwrap_or(&part_index().empty) }
pub fn part_root(name: &str) -> Result<RootName> {
    if name == "CoreFilePropertiesPart" { return Ok((namespace("cp"), "coreProperties")); }
    part_index().roots.get(name).copied().flatten().ok_or_else(|| unsupported(format!("No unambiguous XML root descriptor for {name}")))
}

/// The one part that `source` relates to as the declared part `name`, with its checked XML. `create` adds a missing part.
fn related_part(package: &mut PackageData, source: &str, name: &str, root: Result<RootName>, create: bool) -> Result<Option<(String, Xml)>> {
    let info = part(Some(name));
    let relation = unique(
        package.relationships(source)?.into_iter().filter(|r| r.canonical_kind() == s(&info["RelationshipType"])), format!("Ambiguous {name} relationship"))?;
    if relation.is_none() && !create { return Ok(None); }
    let root = root?;
    let uri = match relation {
        Some(relation) if relation.mode != "Internal" => return Err(invalid(format!("{name} must be an internal part"))),
        Some(relation) => package.relationship_target(source, &relation.target)?, None => create_part(package, source, info, root)?
    };
    let xml = package.load_xml(&uri)?;
    let expected = { let doc = xml.read()?; doc.element(doc.root)?.name.expanded() == root };
    if !expected || package.content_type(&uri)? != s(&info["ContentType"]) { return Err(invalid(format!("Unexpected {name} part structure"))); }
    Ok(Some((uri, xml)))
}
/// One part of this declared kind related from `source` (defaulting to the main document part).
fn declared_from(package: &mut PackageData, source: Option<&str>, name: &str, create: bool) -> Result<Option<(String, Xml)>> {
    if part(Some(name)).is_null() { return Err(invalid(format!("Unknown declared part {name}"))); }
    let owner = match source { Some(source) => source.to_string(), None => package.main_part().to_string() };
    related_part(package, &owner, name, part_root(name), create)
}
/// The main document's one part of this declared kind.
pub fn declared(package: &mut PackageData, name: &str, create: bool) -> Result<Option<(String, Xml)>> { declared_from(package, None, name, create) }

/// `uri` is the internal target, unless `unresolved` says why it has none.
struct RelatedPart { relationship: Relationship, uri: Option<String>, unresolved: Option<String>, name: Option<&'static str> }
impl RelatedPart {
    fn value(&self) -> Value {
        let r = &self.relationship;
        json!({"id":r.id,"type":r.kind,"target":r.target,"target_mode":r.mode,"part_uri":self.uri,"part_name":self.name})
    }
}
/// A reachable part, with why its relationships are `unreadable` if they are.
struct Entry { uri: String, name: Option<&'static str>, relationships: Vec<RelatedPart>, unreadable: Option<String> }

/// The declared part a relationship points to when its rules don't say: the only one with this relationship and content type.
fn guess_part(kind: &str, content_type: &str) -> Option<&'static str> { part_index().by_types.get(&(kind, content_type)).copied().flatten() }
fn related_parts(package: &mut PackageData) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    let mut visited: HashMap<String, usize> = HashMap::new();
    let mut pending = VecDeque::from([("/".to_string(), Some("WordprocessingDocument"))]);
    while let Some((uri, name)) = pending.pop_front() {
        let slot = visited.get(&uri).copied();
        if slot.is_some_and(|i| entries[i].name.is_some() || name.is_none()) { continue; }
        let mut entry = Entry { uri, name, relationships: Vec::new(), unreadable: None };
        let relationships = package.relationships(&entry.uri).unwrap_or_else(|error| {
            entry.unreadable = Some(error.to_string());
            Vec::new()
        });
        for mut relationship in relationships {
            relationship.kind = relationship.canonical_kind().into_owned();
            let mut name = rules(name).get(relationship.kind.as_str()).and_then(|(_, info)| info["Name"].as_str());
            let (mut uri, mut unresolved) = (None, None);
            if relationship.mode != "External" {
                match package.relationship_target(&entry.uri, &relationship.target) {
                    Ok(target) => {
                        if target == package.main_part() { name = Some("MainDocumentPart"); }
                        if name.is_none() { if let Ok(content_type) = package.content_type(&target) { name = guess_part(&relationship.kind, &content_type); } }
                        pending.push_back((target.clone(), name));
                        uri = Some(target);
                    }
                    Err(error) => unresolved = Some(error.to_string()),
                }
            }
            entry.relationships.push(RelatedPart { relationship, uri, unresolved, name });
        }
        if let Some(i) = slot { entries[i] = entry; } else {
            visited.insert(entry.uri.clone(), entries.len());
            entries.push(entry);
        }
    }
    entries
}

fn story_container(name: Option<&str>) -> Option<Option<&'static str>> {
    match name? {
        "MainDocumentPart" | "HeaderPart" | "FooterPart" => Some(None), "FootnotesPart" => Some(Some("footnote")), "EndnotesPart" => Some(Some("endnote")),
        "WordprocessingCommentsPart" => Some(Some("comment")), _ => None
    }
}

fn story_entries(package: &mut PackageData) -> Result<Vec<(String, Option<&'static str>, Xml)>> {
    let mut parts = Vec::new();
    for entry in related_parts(package) {
        if entry.unreadable.is_some() { return Err(invalid(format!("Cannot read relationships from {}", entry.uri))); }
        if let Some(rel) = entry.relationships.iter().find(|r| story_container(r.name).is_some() && r.uri.is_none()) {
            return Err(invalid(format!("Cannot read story target {} from {}", rel.relationship.target, entry.uri)));
        }
        let Some(container) = story_container(entry.name) else { continue; };
        let xml = package.load_xml(&entry.uri)?;
        parts.push((entry.uri, container, xml));
    }
    Ok(parts)
}

pub(crate) fn story_parts(package: &mut PackageData) -> Result<Vec<Xml>> { Ok(story_entries(package)?.into_iter().map(|(_, _, xml)| xml).collect()) }

pub fn story_nodes(package: &mut PackageData) -> Result<Vec<(String, usize)>> {
    let mut stories = Vec::new();
    for (uri, container, xml) in story_entries(package)? {
        let doc = xml.read()?;
        if let Some(local) = container { stories.extend(text::children(&doc, doc.root, local)?.map(|id| (uri.clone(), id))); }
        else { stories.push((uri, doc.root)); }
    }
    Ok(stories)
}

fn dependency<'a>(entries: &'a [Entry], mut uri: &'a str, path: &str) -> Option<&'a str> {
    if path == ".." {
        return entries.iter().find(|e| e.uri != "/" && e.relationships.iter().any(|r| r.uri.as_deref() == Some(uri))).map(|e| e.uri.as_str());
    }
    if path.starts_with('/') { uri = "/"; }
    for name in path.trim_matches('/').split('/') {
        uri = entries.iter().find(|e| e.uri == uri)?.relationships.iter().find(|r| r.name == Some(name))?.uri.as_deref()?;
    }
    Some(uri)
}

struct Validation<'a> { target: &'a str, report: Report, incomplete: Vec<Value>, invalid_parts: HashSet<String> }
impl Validation<'_> {
    fn issue(&mut self, entry: &Entry, rule: &str, expected: impl Into<Value>, actual: impl Into<Value>) {
        self.report.issues.push(json!({"rule_id":rule,"category":"package","severity":"error","node":null,"part_uri":entry.uri,"target":self.target,
            "expected":expected.into(),"actual":actual.into(),"rule_provenance":{"path":format!("data/parts/{}.json", entry.name.unwrap_or("None"))}}));
    }
    fn gap(&mut self, entry: &Entry, kind: &str) { self.report.gaps.insert(format!("{kind}:{}", entry.uri)); }
    fn unread(&mut self, entry: &Entry, rule: &str, detail: Value) {
        self.incomplete.push(detail.clone());
        self.issue(entry, rule, "readable internal relationships", detail);
    }
    /// Check which parts `entry` relates to, how many of each kind, and their content types.
    fn check_relationships(&mut self, package: &mut PackageData, entry: &Entry) {
        if let Some(error) = &entry.unreadable { self.unread(entry, "relationship-xml", json!({"part_uri":entry.uri,"error":error})); }
        let rules = rules(entry.name);
        for rel in &entry.relationships {
            if let Some(error) = &rel.unresolved {
                self.unread(
                    entry, "relationship-target",
                    json!({"part_uri":entry.uri,"relationship_id":rel.relationship.id,"target":rel.relationship.target,"error":error}));
                continue;
            }
            let (kind, Some(uri)) = (rel.relationship.kind.as_str(), &rel.uri) else { continue };
            let actual = package.content_type(uri);
            let rule_info = rules.get(kind);
            if rule_info.is_none() {
                let known = part_index().known_kinds.get(kind).is_some_and(|&min| Some(min) <= rank(self.target));
                if let Some(name) = entry.name.filter(|_| known) {
                    self.issue(entry, "part-not-allowed", format!("a permitted {name} relationship"), rel.value());
                }
            }
            let expected = rule_info.and_then(|(_, info)| info["ContentType"].as_str());
            let bad = match actual {
                Ok(actual) => rule_info.is_some_and(|(rule, info)| {
                    available(s(&info["Version"]), self.target) && rule["HasFixedContent"] == true && expected != Some(actual.as_str())
                }).then(|| json!({"part_uri":uri,"content_type":actual})),
                Err(error) => Some(json!({"part_uri":uri,"error":error.to_string()})),
            };
            if let Some(actual) = bad {
                self.issue(entry, "part-content-type", expected.unwrap_or("a declared content type"), actual);
                self.invalid_parts.insert(uri.clone());
            }
        }
        for (kind, (rule, info)) in rules {
            if !available(s(&info["Version"]), self.target) { continue; }
            let count = entry.relationships.iter().filter(|r| r.uri.is_some() && r.relationship.kind == *kind).count();
            if count > 1 && rule["MaxOccursGreatThanOne"] != true { self.issue(entry, "part-cardinality", format!("at most one {kind}"), count); }
            if count == 0 && rule["MinOccursIsNonZero"] == true { self.issue(entry, "part-required", format!("at least one {kind}"), count); }
        }
    }
    /// The part's XML, or `None` when it has none to check.
    fn load(&mut self, package: &mut PackageData, entry: &Entry) -> Result<Option<Xml>> {
        let info = part(entry.name);
        if entry.uri == "/" { return Ok(None); }
        if !available(s(&info["Version"]), self.target) || self.invalid_parts.contains(&entry.uri) { self.gap(entry, "unchecked-part"); return Ok(None); }
        if info.is_null() { self.gap(entry, "opaque-part"); }
        if info["Root"].is_null() && info["RootElement"].is_null() { return Ok(None); }
        let xml = match package.load_xml(&entry.uri) {
            Ok(xml) => xml,
            Err(error) => {
                self.incomplete.push(json!({"part_uri":entry.uri,"error":error.to_string()}));
                self.issue(entry, "part-xml", "well-formed XML", error.to_string());
                return Ok(None);
            }
        };
        let doc = xml.read()?;
        let actual = doc.element(doc.root)?.name.expanded();
        match part_root(entry.name.unwrap()) {
            Ok(_) if actual.0.starts_with("http://purl.oclc.org/ooxml/") => self.gap(entry, "strict-part-root"),
            Ok(expected) if actual != expected => self.issue(entry, "part-root", json!(expected), json!(actual)), Ok(_) => (),
            Err(_) => self.gap(entry, "unknown-part-root")
        }
        drop(doc);
        Ok(Some(xml))
    }
}

pub fn validate(package: &mut PackageData, target: &str) -> Result<Value> {
    check_target(target)?;
    let entries = related_parts(package);
    let mut validation = Validation { target, report: Report::default(), incomplete: Vec::new(), invalid_parts: HashSet::new() };
    for entry in &entries { validation.check_relationships(package, entry); }
    let mut parts = Vec::new();
    for entry in &entries { if let Some(xml) = validation.load(package, entry)? { parts.push((entry, xml)); } }
    let Validation { mut report, mut incomplete, invalid_parts, .. } = validation;
    // XML loading already checks those payloads. Stream remaining archive entries without inflating them twice.
    for (uri, error) in package.archive_errors() {
        report.issues.push(json!({"rule_id":"archive-integrity","category":"package","severity":"error","node":null,"part_uri":uri,
            "target":target,"expected":"readable payload with matching CRC and size","actual":error,"rule_provenance":{"source":"ZIP"}}));
        incomplete.push(json!({"part_uri":uri,"error":error}));
    }
    for (entry, xml) in &parts {
        let tree = |path| dependency(&entries, &entry.uri, path).and_then(|uri| parts.iter().find(|(entry, _)| entry.uri == uri)).map(|(_, xml)| xml.clone());
        let dependencies = reference_parts().into_iter().filter_map(|path| Some((path.to_string(), tree(path)?))).collect();
        let relationships = entry.relationships.iter().map(|r| (r.relationship.id.clone(), r.relationship.kind.clone())).collect();
        report.add_part(&entry.uri, target, analyze_tree(xml, target, &dependencies, Some(&relationships), incomplete.is_empty() && invalid_parts.is_empty())?);
    }
    let mut report = report.json(target);
    report["scope"] = json!({"part_uris":parts.iter().map(|(entry, _)| &entry.uri).collect::<Vec<_>>()});
    report["coverage"]["incomplete_dependencies"] = incomplete.into();
    Ok(report)
}

#[pyfunction]
#[pyo3(signature=(package, name, create=false, source=None))]
pub fn declared_part(package: &Package, name: &str, create: bool, source: Option<&str>) -> Result<Option<Part>> {
    let found = declared_from(&mut *package.lock()?, source, name, create)?;
    found.map(|(uri, _)| package.part(&uri)).transpose()
}

#[pyfunction]
pub fn package_stories(package: &Package) -> Result<Vec<(Part, usize)>> {
    let nodes = story_nodes(&mut *package.lock()?)?;
    nodes.into_iter().map(|(uri, id)| Ok((package.part(&uri)?, id))).collect()
}

#[pyfunction]
#[pyo3(signature=(package, target="Microsoft365"))]
pub fn validate_package(py: Python<'_>, package: &Package, target: &str) -> Result<String> {
    py.detach(|| validate(&mut *package.lock()?, target).map(|report| report.to_string()))
}

fn create_part(package: &mut PackageData, source: &str, info: &Value, root: RootName) -> Result<String> {
    let directory = if source == "/" { format!("/{}", s(&info["Paths"]["General"])) } else { source.rsplit_once('/').unwrap().0.into() };
    let base = format!("{directory}/{}", s(&info["Target"]));
    let uri = package.unused_uri(|n| if n == 0 { format!("{base}.xml") } else { format!("{base}{n}.xml") });
    let element = Element::new(root.0, root.1, prefix_of(root.0));
    package.add_part(&uri, s(&info["ContentType"]), Document::from_element(element).serialize()?.as_bytes())?;
    package.add_relationship(source, s(&info["RelationshipType"]), &uri, "Internal", None)?;
    Ok(uri)
}

#[pyfunction]
pub fn add_declared_part(package: &Package, name: &str) -> Result<Part> {
    let info = part(Some(name));
    if info.is_null() { return Err(invalid(format!("Unknown declared part {name}"))); }
    let uri = {
        let mut guard = package.lock()?;
        let main = guard.main_part().to_string();
        create_part(&mut guard, &main, info, part_root(name)?)?
    };
    package.part(&uri)
}
