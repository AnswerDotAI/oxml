//! Selected subtree import with per-operation dependency and identifier maps.
use crate::{
    error::{invalid, unique, unsupported, Result}, package::{Package, PackageData, Relationship}, package_schema::{declared, story_parts},
    schema::{insertion_position, MC}, text::{self, children, unique_child, HYPERLINK, R, W, W14}, xml::{Attribute, Document, Element, Xml}
};
use pyo3::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

const WP: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const PIC: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";
const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const O: &str = "urn:schemas-microsoft-com:office:office";
const STYLES: &str = "StyleDefinitionsPart";
const NUMBERING: &str = "NumberingDefinitionsPart";
fn set_word_attribute(doc: &mut Document, id: usize, local: &str, value: &str) -> Result<()> {
    if doc.attribute(id, W, local) != Some(value) { doc.set_attribute_ns(id, W, local, value, "w")?; }
    Ok(())
}
fn find_id(doc: &Document, root: usize, local: &str, attr: &str, value: i64) -> Result<Option<usize>> {
    let mut found = None;
    for id in children(doc, root, local)? {
        let n: i64 =
            doc.attribute(id, W, attr).ok_or_else(|| invalid(format!("Missing {attr}")))?.trim().parse().map_err(|_| invalid(format!("Invalid {attr}")))?;
        if n == value && found.replace(id).is_some() { return Err(invalid(format!("Multiple {local} IDs"))); }
    }
    Ok(found)
}
fn integer(value: Option<&str>, radix: u32) -> Result<i64> {
    i64::from_str_radix(value.ok_or_else(|| invalid("Missing imported identifier"))?, radix).map_err(|_| invalid("Invalid imported identifier"))
}

fn fresh(value: &str, used: &mut HashSet<String>, limit: usize) -> String {
    let candidate = |index| {
        let suffix = if index == 0 { String::new() } else { format!("_imported{index}") };
        value.chars().take(limit.saturating_sub(suffix.len())).collect::<String>() + &suffix
    };
    let name = (0..).map(candidate).find(|name| !used.contains(name)).unwrap();
    used.insert(name.clone());
    name
}

/// A detached copy that declares the namespaces its ancestors let readers ignore.
fn detach(source: &Document, id: usize) -> Result<Document> {
    let mut copy = source.subtree(id)?;
    let mut namespaces = BTreeSet::new();
    let mut ancestor = source.node(id)?.parent;
    while let Some(id) = ancestor {
        let node = source.node(id)?;
        if let Some(e) = node.element() {
            for attr in e.attributes.iter().filter(|a| a.name.uri == MC) {
                if attr.name.local != "Ignorable" { return Err(unsupported("Inherited MC directives other than Ignorable are unsupported")); }
                for prefix in attr.value.split_whitespace() {
                    namespaces.insert(e.namespace(prefix).ok_or_else(|| invalid("Unbound inherited Ignorable prefix"))?.to_string());
                }
            }
        }
        ancestor = node.parent;
    }
    if namespaces.is_empty() { return Ok(copy); }
    let mut prefixes = copy.attribute(copy.root, MC, "Ignorable").unwrap_or("").split_whitespace().map(str::to_string).collect::<Vec<_>>();
    for uri in namespaces {
        let prefix = copy.ensure_namespace(copy.root, &uri, "imported")?;
        if !prefixes.contains(&prefix) { prefixes.push(prefix); }
    }
    copy.set_attribute_ns(copy.root, MC, "Ignorable", &prefixes.join(" "), "mc")?;
    Ok(copy)
}

/// An attribute holding an integer that must be unique among the document's identifiers of its kind.
struct Identifier { kind: &'static str, uri: &'static str, local: &'static str, radix: u32 }
const PARAGRAPH: Identifier = Identifier { kind: "paragraph", uri: W14, local: "paraId", radix: 16 };
const DURABLE: Identifier = Identifier { kind: "durable", uri: W, local: "durableId", radix: 10 };
fn identifiers(e: &Element) -> impl Iterator<Item = (&'static Identifier, &str)> {
    let own: &'static [Identifier] = match e.name.expanded() {
        (W, "bookmarkStart" | "bookmarkEnd") => &[Identifier { kind: "bookmark", uri: W, local: "id", radix: 10 }],
        (WP, "docPr") | (PIC, "cNvPr") => &[Identifier { kind: "drawing", uri: "", local: "id", radix: 10 }],
        (W, "abstractNum") => &[Identifier { kind: "abstract", uri: W, local: "abstractNumId", radix: 10 }, DURABLE],
        (W, "num") => &[Identifier { kind: "num", uri: W, local: "numId", radix: 10 }, DURABLE],
        (W, "nsid") => &[Identifier { kind: "nsid", uri: W, local: "val", radix: 16 }], _ => &[]
    };
    own.iter().chain(&[PARAGRAPH]).filter_map(|i| Some((i, e.attribute(i.uri, i.local)?)))
}
/// Names and identifiers already taken in the destination.
#[derive(Default)]
struct Used {
    style_ids: HashSet<String>, style_names: HashSet<String>, bookmark_names: HashSet<String>, ids: HashMap<&'static str, HashSet<i64>>, min_drawing: i64
}
impl Used {
    fn new(destination: &mut PackageData) -> Result<Self> {
        let mut used = Self { min_drawing: i64::from(destination.next_drawing_id).max(1), ..Default::default() };
        if let Some((_, xml)) = declared(destination, STYLES, false)? {
            let doc = xml.read()?;
            for id in children(&doc, doc.root, "style")? {
                used.style_ids.extend(doc.attribute(id, W, "styleId").map(str::to_owned));
                used.style_names.extend(unique_child(&doc, id, "name")?.and_then(|id| doc.attribute(id, W, "val")).map(str::to_owned));
            }
        }
        let mut parts = story_parts(destination)?;
        if let Some((_, xml)) = declared(destination, NUMBERING, false)? { parts.push(xml); }
        for xml in parts {
            let doc = xml.read()?;
            for id in doc.element_ids() {
                let e = doc.element(id)?;
                for (i, value) in identifiers(e) { used.ids.entry(i.kind).or_default().insert(integer(Some(value), i.radix)?); }
                if e.name.expanded() == (W, "bookmarkStart") { used.bookmark_names.extend(e.attribute(W, "name").map(str::to_owned)); }
            }
        }
        Ok(used)
    }
    fn allocate(&mut self, kind: &'static str, radix: u32) -> String {
        let used = self.ids.entry(kind).or_default();
        // Zero is a valid abstract definition, but means "no numbering" in an instance.
        let start = match kind { "abstract" => 0, "drawing" => self.min_drawing, _ => 1 };
        let id = (start..).find(|id| !used.contains(id)).unwrap();
        used.insert(id);
        if kind == "drawing" { self.min_drawing = id + 1; }
        if radix == 16 { format!("{id:08X}") } else { id.to_string() }
    }
}

#[derive(Clone, Copy, Hash, Eq, Ord, PartialEq, PartialOrd)]
enum Kind { Content, Styles, Numbering }
#[derive(Default)]
struct Bookmark { id: String, name: Option<(String, String)>, starts: usize, ends: usize }
/// A relationship ID as content uses it: the source part, the destination it moves to, and the ID.
type RelationshipKey = (String, Kind, String);
struct Import<'a> {
    source: &'a mut PackageData, destination: &'a mut PackageData, used: Used, entries: BTreeMap<Kind, Vec<(String, Document)>>,
    styles: HashMap<String, String>, nums: HashMap<(&'static str, i64), String>, bookmarks: HashMap<(String, i64), Bookmark>,
    // Ordered, so the same import always writes the same relationship IDs and part order.
    relationships: BTreeMap<RelationshipKey, (Relationship, String)>, images: BTreeMap<String, (String, Vec<u8>)>, definitions: HashMap<Kind, (String, Xml)>,
}
fn is_relationship(attr: &Attribute) -> bool { attr.name.uri == R || attr.name.expanded() == (O, "relid") }

fn add_image(destination: &mut PackageData, source: &str, content_type: &str, data: &[u8]) -> Result<String> {
    let base = source.rsplit('/').next().unwrap();
    let (stem, ext) = base.rfind('.').map_or((base, ""), |i| base.split_at(i));
    let dir = destination.main_part().rsplit_once('/').map_or("", |(d, _)| d);
    let uri = destination.unused_uri(|n| if n == 0 { format!("{dir}/media/{stem}{ext}") } else { format!("{dir}/media/{stem}_{n}{ext}") });
    destination.add_part(&uri, content_type, data)?;
    Ok(uri)
}

fn rewrite_rels(batch: &mut [(String, Document)], by_uri: Option<&HashMap<String, HashMap<String, String>>>) -> Result<()> {
    let Some(by_uri) = by_uri else { return Ok(()) };
    for (uri, doc) in batch {
        let Some(map) = by_uri.get(uri) else { continue };
        for id in doc.element_ids() {
            let updates: Vec<_> = doc.element(id)?.attributes.iter().filter(|a| is_relationship(a))
                .map(|a| (a.name.uri.clone(), a.name.local.clone(), map[&a.value].as_str())).collect();
            for (u, l, v) in updates { doc.set_attribute(id, &u, &l, v, None)?; }
        }
    }
    Ok(())
}

impl<'a> Import<'a> {
    fn new(source: &'a mut PackageData, destination: &'a mut PackageData) -> Result<Self> {
        let used = Used::new(destination)?;
        Ok(Self { source, destination, used, entries: BTreeMap::new(), styles: HashMap::new(), nums: HashMap::new(), bookmarks: HashMap::new(),
            relationships: BTreeMap::new(), images: BTreeMap::new(), definitions: HashMap::new() })
    }

    fn definition(&mut self, kind: Kind, part: &'static str) -> Result<(String, Xml)> {
        if !self.definitions.contains_key(&kind) {
            let found = declared(self.source, part, false)?.ok_or_else(|| invalid(format!("Missing {part} part")))?;
            self.definitions.insert(kind, found);
        }
        Ok(self.definitions[&kind].clone())
    }

    fn style(&mut self, ident: &str) -> Result<String> {
        if let Some(mapped) = self.styles.get(ident) { return Ok(mapped.clone()); }
        let (uri, xml) = self.definition(Kind::Styles, STYLES)?;
        let mut copy = {
            let doc = xml.read()?;
            let id =
                unique(children(&doc, doc.root, "style")?.filter(|&id| doc.attribute(id, W, "styleId") == Some(ident)), format!("Ambiguous style {ident}"))?
                    .ok_or_else(|| invalid(format!("Missing style {ident}")))?;
            detach(&doc, id)?
        };
        let mapped = fresh(ident, &mut self.used.style_ids, usize::MAX);
        self.styles.insert(ident.to_string(), mapped.clone());
        let root = copy.root;
        set_word_attribute(&mut copy, root, "styleId", &mapped)?;
        copy.remove_attribute(root, W, "default")?;
        if let Some(name) = unique_child(&copy, root, "name")? {
            let value = copy.attribute(name, W, "val").ok_or_else(|| invalid("Style name has no value"))?;
            let value = fresh(value, &mut self.used.style_names, usize::MAX);
            set_word_attribute(&mut copy, name, "val", &value)?;
        }
        self.add(copy, &uri, Kind::Styles)?;
        Ok(mapped)
    }

    /// Copy a `num` or an `abstractNum` definition.
    fn numbering(&mut self, local: &'static str, ident: i64) -> Result<String> {
        if local == "num" && ident == 0 { return Ok("0".into()); }
        if let Some(mapped) = self.nums.get(&(local, ident)) { return Ok(mapped.clone()); }
        let (attr, kind) = if local == "num" { ("numId", "num") } else { ("abstractNumId", "abstract") };
        let (uri, xml) = self.definition(Kind::Numbering, NUMBERING)?;
        let mut copy = {
            let doc = xml.read()?;
            detach(&doc, find_id(&doc, doc.root, local, attr, ident)?.ok_or_else(|| invalid(format!("Missing {local} numbering definition")))?)?
        };
        let mapped = self.used.allocate(kind, 10);
        self.nums.insert((local, ident), mapped.clone());
        let root = copy.root;
        set_word_attribute(&mut copy, root, attr, &mapped)?;
        self.add(copy, &uri, Kind::Numbering)?;
        Ok(mapped)
    }

    fn relationship(&mut self, key: RelationshipKey) -> Result<()> {
        if self.relationships.contains_key(&key) { return Ok(()); }
        let (uri, _, ident) = &key;
        let mut relationship = self.source.relationship(uri, ident)?.ok_or_else(|| invalid(format!("Missing relationship {ident} in {uri}")))?;
        relationship.kind = relationship.canonical_kind().into_owned();
        let image = relationship.kind == format!("{R}/image");
        if !image && relationship.kind != HYPERLINK { return Err(unsupported(format!("Unsupported imported relationship: {}", relationship.kind))); }
        let target = if relationship.mode != "Internal" { relationship.target.clone() }
        else if image {
            let src = self.source.relationship_target(uri, &relationship.target)?;
            if !self.images.contains_key(&src) {
                if !self.source.relationships(&src)?.is_empty() { return Err(unsupported("Image has additional package dependencies")); }
                self.images.insert(src.clone(), (self.source.content_type(&src)?, self.source.data(&src)?));
            }
            src
        } else { return Err(unsupported("Internal hyperlink package targets are unsupported")); };
        self.relationships.insert(key, (relationship, target));
        Ok(())
    }

    /// Add a copy from the part `uri`, giving it unused identifiers and adding the definitions it refers to after it.
    fn add(&mut self, mut doc: Document, uri: &str, kind: Kind) -> Result<()> {
        let position = self.entries.get(&kind).map_or(0, Vec::len);
        for id in doc.element_ids() {
            let e = doc.element(id)?.clone();
            let name = e.name.expanded();
            if text::revision_name(&doc, id).is_some() || matches!(
                name, (
                    W, "commentRangeStart" | "commentRangeEnd" | "commentReference" | "annotationRef" | "footnoteReference" | "endnoteReference" | "sectPr"
                        | "altChunk" | "object" | "sdt" | "fldSimple" | "fldChar" | "instrText" | "dataBinding" | "lvlPicBulletId" | "permStart" | "permEnd"
                )
            ) { return Err(unsupported(format!("Unsupported imported structure: {}", name.1))); }
            if name == ("urn:schemas-microsoft-com:vml", "shape") { return Err(unsupported("VML shape identity/dependencies are unsupported")); }
            if matches!(name, (A, "stCxn" | "endCxn")) { return Err(unsupported("Drawing connector identities are unsupported")); }
            let word = |local| e.attribute(W, local);
            let mapped = match name {
                (W, "pStyle" | "rStyle" | "tblStyle" | "basedOn" | "next" | "link" | "styleLink" | "numStyleLink") => {
                    Some(self.style(word("val").ok_or_else(|| invalid("Style reference has no value"))?)?)
                }
                (W, "numId") => Some(self.numbering("num", integer(word("val"), 10)?)?),
                (W, "abstractNumId") => Some(self.numbering("abstractNum", integer(word("val"), 10)?)?),
                _ => None,
            };
            if let Some(value) = mapped { set_word_attribute(&mut doc, id, "val", &value)?; }
            // The definitions and bookmarks that other nodes refer to by ID are mapped where they are copied.
            for (i, _) in identifiers(&e).filter(|(i, _)| matches!(i.kind, "drawing" | "durable" | "nsid" | "paragraph")) {
                doc.set_attribute(id, i.uri, i.local, &self.used.allocate(i.kind, i.radix), None)?;
            }
            if matches!(name, (W, "bookmarkStart" | "bookmarkEnd")) {
                let key = (uri.to_string(), integer(word("id"), 10)?);
                let bookmark = self.bookmarks.entry(key).or_insert_with(|| Bookmark { id: self.used.allocate("bookmark", 10), ..Default::default() });
                set_word_attribute(&mut doc, id, "id", &bookmark.id)?;
                if name.1 == "bookmarkEnd" { bookmark.ends += 1; } else {
                    bookmark.starts += 1;
                    let old = word("name").filter(|n| !n.is_empty()).ok_or_else(|| invalid("Bookmark has no name"))?;
                    let new = fresh(old, &mut self.used.bookmark_names, 40);
                    set_word_attribute(&mut doc, id, "name", &new)?;
                    bookmark.name = Some((old.to_string(), new));
                }
            }
            for attr in e.attributes.iter().filter(|a| is_relationship(a)) { self.relationship((uri.to_string(), kind, attr.value.clone()))?; }
        }
        self.entries.entry(kind).or_default().insert(position, (uri.to_string(), doc));
        Ok(())
    }

    /// Point links to imported bookmarks at their new names.
    fn map_anchors(&mut self) -> Result<()> {
        let mut names = HashMap::new();
        for bookmark in self.bookmarks.values() {
            if bookmark.starts != 1 || bookmark.ends != 1 { return Err(unsupported("Import must include complete, unique bookmark ranges")); }
            let (old, new) = bookmark.name.as_ref().unwrap();
            if names.insert(old.as_str(), new).is_some() { return Err(invalid("Ambiguous imported bookmark name")); }
        }
        for (_, doc) in self.entries.values_mut().flatten() {
            for id in doc.element_ids() {
                if text::name(doc, id) != Some("hyperlink") || doc.attribute(id, R, "id").is_some() { continue; }
                let Some(anchor) = doc.attribute(id, W, "anchor") else { continue };
                let new = names.get(anchor).ok_or_else(|| unsupported("Internal hyperlink target is outside the imported content"))?;
                set_word_attribute(doc, id, "anchor", new)?;
            }
        }
        Ok(())
    }

    fn finish(mut self, target: (String, Xml, usize), index: usize) -> Result<Vec<usize>> {
        self.map_anchors()?;
        // Dependencies and unsupported structures were checked on selected-subtree copies, not live destination content.
        let mut targets = HashMap::from([(Kind::Content, target)]);
        for (kind, part) in [(Kind::Styles, STYLES), (Kind::Numbering, NUMBERING)] {
            if self.entries.contains_key(&kind) {
                let (uri, xml) = declared(self.destination, part, true)?.unwrap();
                let root = xml.root()?;
                targets.insert(kind, (uri, xml, root));
            }
        }
        let image_uris: HashMap<_, _> =
            self.images.into_iter().map(|(s, (ct, d))| Ok((s.clone(), add_image(self.destination, &s, &ct, &d)?))).collect::<Result<_>>()?;
        let mut idents: HashMap<Kind, HashMap<String, HashMap<String, String>>> = HashMap::new();
        for ((src, kind, id), (rel, target)) in self.relationships {
            let target = if rel.mode == "Internal" { &image_uris[&target] } else { &target };
            let ident = self.destination.add_relationship(&targets[&kind].0, &rel.kind, target, &rel.mode, None)?;
            idents.entry(kind).or_default().entry(src).or_default().insert(id, ident);
        }
        let mut result = Vec::new();
        for (kind, mut batch) in self.entries {
            rewrite_rels(&mut batch, idents.get(&kind))?;
            let (_, xml, parent) = &targets[&kind];
            let added = xml.edit(|doc| {
                batch.iter().enumerate().map(|(i, (_, item))| {
                    let pos = if kind == Kind::Content { index + i }
                    else { let (u, l) = item.element(item.root)?.name.expanded(); insertion_position(doc, *parent, u, l)? };
                    text::attach(doc, *parent, pos, item)
                }).collect::<Result<Vec<_>>>()
            })?;
            if kind == Kind::Content { result = added; }
        }
        if self.destination.next_drawing_id > 0 { self.destination.next_drawing_id = u32::try_from(self.used.min_drawing).unwrap_or(u32::MAX); }
        Ok(result)
    }
}

pub fn import_blocks(
    source: &Package, elements: &[(Xml, usize)], destination: &Package, parent: &Xml, parent_id: usize, index: Option<usize>) -> Result<Vec<usize>> {
    if source.same_state(destination) { return Err(invalid("Use copy_to for copies within one document")); }
    if elements.is_empty() { return Ok(Vec::new()); }
    let target_uri = destination.owner(parent)?;
    let uris: Vec<String> = elements.iter().map(|(xml, _)| source.owner(xml)).collect::<Result<_>>()?;
    let mut selected = HashSet::with_capacity(elements.len());
    for (uri, (_, id)) in uris.iter().zip(elements) {
        if !selected.insert((uri.as_str(), *id)) { return Err(invalid("Import selection contains duplicate blocks")); }
    }
    let mut detached = Vec::with_capacity(elements.len());
    for ((xml, id), uri) in elements.iter().zip(&uris) {
        let doc = xml.read()?;
        if !matches!(text::name(&doc, *id), Some("p" | "tbl")) { return Err(invalid("Import accepts paragraph/table blocks")); }
        text::context(&doc, *id)?;
        let mut ancestor = doc.node(*id)?.parent;
        while let Some(anc) = ancestor {
            if selected.contains(&(uri.as_str(), anc)) { return Err(invalid("Import selection contains nested blocks")); }
            ancestor = doc.node(anc)?.parent;
        }
        detached.push((detach(&doc, *id)?, uri.as_str()));
    }
    let position = {
        let doc = parent.read()?;
        if !matches!(text::name(&doc, parent_id), Some("body" | "hdr" | "ftr" | "tc")) {
            return Err(invalid("Import destination must be a body, header, footer or table cell"));
        }
        text::context(&doc, parent_id)?;
        let children = &doc.node(parent_id)?.children;
        let position = index.unwrap_or_else(|| children.iter().position(|&id| text::name(&doc, id) == Some("sectPr")).unwrap_or(children.len()));
        if position > children.len() { return Err(invalid("Invalid import index")); }
        if text::name(&doc, parent_id) == Some("tc") && position == children.len() {
            let (last, _) = detached.last().unwrap();
            if text::name(last, last.root) != Some("p") { return Err(invalid("A table cell must end in a paragraph; insert before its final paragraph")); }
        }
        position
    };
    let mut source_data = source.lock()?;
    let mut destination_data = destination.lock()?;
    let mut operation = Import::new(&mut source_data, &mut destination_data)?;
    for (copy, uri) in detached { operation.add(copy, uri, Kind::Content)?; }
    operation.finish((target_uri, parent.clone(), parent_id), position)
}

#[pyfunction]
#[pyo3(signature=(source, elements, destination, parent, parent_id, index=None))]
pub fn import_content(
    py: Python<'_>, source: &Package, elements: Vec<(Xml, usize)>, destination: &Package, parent: &Xml, parent_id: usize, index: Option<usize>
) -> Result<Vec<usize>> { py.detach(|| import_blocks(source, &elements, destination, parent, parent_id, index)) }
