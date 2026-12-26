//! General ordered XML storage, preflighted edits and deferred serialization. Schema knowledge lives elsewhere.
use crate::error::{invalid, Error, Result};
use crate::schema;
use pyo3::{prelude::*, types::PyBytes};
use quick_xml::{encoding::DecodingReader, events::{BytesDecl, BytesStart, Event}, Reader, XmlVersion};
use serde_json::{json, Value};
use std::{collections::{HashMap, HashSet}, fmt::Write, io::Read, ops::Deref, sync::{Arc, RwLock, RwLockReadGuard}};

pub(crate) const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
const XMLNS_NS: &str = "http://www.w3.org/2000/xmlns/";
const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_NODES: usize = 1_000_000;
const MAX_DEPTH: usize = 256;
const MAX_ATTRIBUTE: usize = 1024 * 1024;
const MAX_CONTEXT: usize = 64 * 1024 * 1024;

fn stale() -> Error { Error::Stale("XML node or document is no longer live".into()) }
pub(crate) fn space(c: char) -> bool { matches!(c, ' ' | '\t' | '\n' | '\r') }
fn normalize_eols(value: &str) -> String { value.replace("\r\n", "\n").replace('\r', "\n") }
pub(crate) fn xml_char(c: char) -> bool { matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..='\u{10ffff}') }
pub(crate) fn check_value(value: &str) -> Result<()> {
    if value.len() > MAX_BYTES { return Err(invalid("XML exceeds the 32 MiB limit")); }
    if !value.chars().all(xml_char) { return Err(invalid("Illegal XML character")); }
    Ok(())
}
fn name_start(c: char) -> bool {
    matches!(c, 'A'..='Z' | '_' | 'a'..='z' | '\u{c0}'..='\u{d6}' | '\u{d8}'..='\u{f6}' | '\u{f8}'..='\u{2ff}' |
        '\u{370}'..='\u{37d}' | '\u{37f}'..='\u{1fff}' | '\u{200c}'..='\u{200d}' | '\u{2070}'..='\u{218f}' |
        '\u{2c00}'..='\u{2fef}' | '\u{3001}'..='\u{d7ff}' | '\u{f900}'..='\u{fdcf}' | '\u{fdf0}'..='\u{fffd}' | '\u{10000}'..='\u{effff}')
}
pub(crate) fn is_local(value: &str) -> bool {
    let mut chars = value.chars();
    chars.next().is_some_and(name_start)
        && chars.all(|c| name_start(c) || matches!(c, '-' | '.' | '0'..='9' | '\u{b7}' | '\u{300}'..='\u{36f}' | '\u{203f}'..='\u{2040}'))
}
pub(crate) fn is_qname(value: &str) -> bool {
    if let Some((prefix, local)) = value.split_once(':') { is_local(prefix) && is_local(local) } else { is_local(value) }
}
pub(crate) fn check_local(value: &str) -> Result<()> { if !is_local(value) { return Err(invalid(format!("Invalid XML local name {value:?}"))); } Ok(()) }
/// Prefix bindings in scope. An element that declares none shares its parent's list.
pub type Namespaces = Arc<Vec<(String, String)>>;
fn base_namespaces() -> Namespaces { vec![("".into(), "".into()), ("xml".into(), XML_NS.into())].into() }
fn context_size(namespaces: &[(String, String)]) -> usize { namespaces.iter().map(|(prefix, uri)| prefix.len() + uri.len()).sum() }
fn binding<'a>(namespaces: &'a [(String, String)], prefix: &str) -> Option<&'a str> {
    namespaces.iter().find(|(p, _)| p == prefix).map(|(_, uri)| uri.as_str())
}
/// Bindings of `own` plus those only in `inherited`, sharing either list when it already holds them all.
fn merge_namespaces(own: &Namespaces, inherited: &Namespaces) -> Namespaces {
    if own.iter().all(|(prefix, uri)| binding(inherited, prefix) == Some(uri)) { return inherited.clone(); }
    let mut result = own.clone();
    for (prefix, uri) in inherited.iter() { if binding(own, prefix).is_none() { Arc::make_mut(&mut result).push((prefix.clone(), uri.clone())); } }
    result
}
fn check_binding(prefix: &str, uri: &str) -> Result<()> {
    if !prefix.is_empty() { check_local(prefix)?; }
    check_value(uri)?;
    if escaped(uri, true).len() > MAX_ATTRIBUTE { return Err(invalid("XML namespace attribute exceeds the 1 MiB limit")); }
    if prefix == "xmlns" || uri == XMLNS_NS || (prefix == "xml") != (uri == XML_NS) || !prefix.is_empty() && uri.is_empty() {
        return Err(invalid("Invalid reserved or empty namespace binding"));
    }
    Ok(())
}
fn bind(namespaces: &mut Namespaces, prefix: &str, uri: &str) -> Result<()> {
    if binding(namespaces, prefix) == Some(uri) { return Ok(()); }
    check_binding(prefix, uri)?;
    set_binding(namespaces, prefix, uri);
    Ok(())
}
fn set_binding(namespaces: &mut Namespaces, prefix: &str, uri: &str) {
    let namespaces = Arc::make_mut(namespaces);
    if let Some((_, old)) = namespaces.iter_mut().find(|(p, _)| p == prefix) { *old = uri.into(); } else { namespaces.push((prefix.into(), uri.into())); }
}
pub(crate) fn escaped(value: &str, attribute: bool) -> String {
    let mut result = String::new();
    for c in value.chars() {
        match c {
            '&' => result.push_str("&amp;"), '<' => result.push_str("&lt;"), '>' => result.push_str("&gt;"), '"' if attribute => result.push_str("&quot;"),
            '\r' => result.push_str("&#13;"), '\n' if attribute => result.push_str("&#10;"), '\t' if attribute => result.push_str("&#9;"), _ => result.push(c)
        }
    }
    result
}

#[derive(Clone, Debug)]
pub struct Name { pub uri: String, pub local: String, pub prefix: String }
impl Name {
    /// Namespace URI and local name, which identify an element or attribute whatever its prefix.
    pub fn expanded(&self) -> (&str, &str) { (&self.uri, &self.local) }
    pub(crate) fn lexical(&self) -> String { if self.prefix.is_empty() { self.local.clone() } else { format!("{}:{}", self.prefix, self.local) } }
    fn resolve(lexical: &str, namespaces: &[(String, String)], attribute: bool) -> Result<Self> {
        let (prefix, local) = lexical.split_once(':').unwrap_or(("", lexical));
        check_local(local)?;
        if !prefix.is_empty() { check_local(prefix)?; }
        if lexical.starts_with(':') || prefix == "xmlns" { return Err(invalid("Invalid XML qualified name")); }
        let uri =
            if attribute && prefix.is_empty() { "" } else { binding(namespaces, prefix).ok_or_else(|| invalid(format!("Unbound XML prefix {prefix:?}")))? };
        Ok(Self { uri: uri.into(), local: local.into(), prefix: prefix.into() })
    }
}
#[derive(Clone, Debug)]
pub struct Attribute { pub name: Name, pub value: String }
#[derive(Clone, Debug)]
pub struct Element {
    pub name: Name, pub attributes: Vec<Attribute>,
    /// Full context, not just prefixes found in names: opaque values may use any binding.
    pub namespaces: Namespaces,
}
impl Element {
    /// An element without attributes that declares its own prefix.
    pub fn new(uri: &str, local: &str, prefix: &str) -> Self {
        let mut namespaces = base_namespaces();
        set_binding(&mut namespaces, prefix, uri);
        Self { name: Name { uri: uri.into(), local: local.into(), prefix: prefix.into() }, attributes: Vec::new(), namespaces }
    }
    /// Read a start tag where `inherited` is in scope.
    fn parse(start: &BytesStart<'_>, inherited: &Namespaces) -> Result<Self> {
        let mut namespaces = inherited.clone();
        let (declared, attrs): (Vec<_>, Vec<_>) = attributes(start)?.into_iter().partition(|(key, _)| key == "xmlns" || key.starts_with("xmlns:"));
        for (key, uri) in &declared {
            let prefix = key.strip_prefix("xmlns:");
            if let Some(prefix) = prefix { check_local(prefix)?; }
            bind(&mut namespaces, prefix.unwrap_or(""), uri)?;
        }
        let mut element = Self { name: Name::resolve(start.name().as_ref(), &namespaces, false)?, attributes: Vec::new(), namespaces };
        for (key, value) in attrs {
            let name = Name::resolve(&key, &element.namespaces, true)?;
            if element.attribute(&name.uri, &name.local).is_some() { return Err(invalid("Duplicate expanded XML attribute")); }
            element.attributes.push(Attribute { name, value });
        }
        Ok(element)
    }
    pub fn attribute(&self, uri: &str, local: &str) -> Option<&str> {
        self.attributes.iter().find(|a| a.name.expanded() == (uri, local)).map(|a| a.value.as_str())
    }
    pub fn namespace(&self, prefix: &str) -> Option<&str> { binding(&self.namespaces, prefix) }
    /// The name an edit gives this element or its attribute, with a prefix that is already in scope or free to bind.
    fn edit_name(&self, uri: &str, local: &str, prefix: Option<&str>, attribute: bool) -> Result<Name> {
        check_local(local)?;
        if uri == XMLNS_NS || attribute && uri.is_empty() && local == "xmlns" { return Err(invalid("Use declare_namespace for namespace declarations")); }
        let prefix = match prefix {
            Some(prefix) => prefix, None if uri.is_empty() => "", None => self.namespaces.iter().find(|(p, u)| u == uri && (!attribute || !p.is_empty()))
                .map(|(p, _)| p.as_str()).ok_or_else(|| invalid("New namespace requires an explicit prefix"))?
        };
        if attribute && prefix.is_empty() && !uri.is_empty() { return Err(invalid("Namespaced attributes require a nonempty prefix")); }
        if !prefix.is_empty() && uri.is_empty() { return Err(invalid("An unqualified name cannot have a prefix")); }
        if !uri.is_empty() && self.namespace(prefix).is_some_and(|old| !old.is_empty() && old != uri) {
            return Err(invalid("Namespace binding already exists; use a fresh prefix or explicit declare_namespace"));
        }
        Ok(Name { uri: uri.into(), local: local.into(), prefix: prefix.into() })
    }
}
#[derive(Clone, Debug)]
pub enum NodeKind { Element(Element), Text(String), Comment(String), Pi { target: String, value: String } }
#[derive(Clone, Debug)]
pub struct Node { pub id: usize, pub parent: Option<usize>, pub kind: NodeKind, pub children: Vec<usize> }
impl Node {
    pub fn element(&self) -> Option<&Element> { if let NodeKind::Element(e) = &self.kind { Some(e) } else { None } }
    pub fn text(&self) -> Option<&str> { match &self.kind { NodeKind::Text(s) | NodeKind::Comment(s) => Some(s), _ => None } }
}
#[derive(Clone, Debug)]
struct Declaration { standalone: Option<String> }
#[derive(Clone, Debug)]
pub struct Document { pub nodes: Vec<Option<Node>>, pub root: usize, pub children: Vec<usize>, declaration: Option<Declaration>, mutation: u64 }
impl Document {
    pub fn from_element(element: Element) -> Self {
        let root = Node { id: 0, parent: None, kind: NodeKind::Element(element), children: Vec::new() };
        Self { nodes: vec![Some(root)], root: 0, children: vec![0], declaration: None, mutation: 0 }
    }
    pub fn set_text(&mut self, id: usize, value: &str) -> Result<()> {
        check_value(value)?;
        match &self.node(id)?.kind {
            NodeKind::Element(_) => {
                if !self.only_text(id)? { return Err(invalid("set_text requires text-only content; mixed content is not replaced")); }
                let children = self.node(id)?.children.clone();
                if value.is_empty() {
                    for child in children { self.drop_subtree(child); }
                    self.node_mut(id)?.children.clear();
                } else if let Some(first) = children.first().copied() {
                    self.node_mut(first)?.kind = NodeKind::Text(value.into());
                    for child in &children[1..] { self.drop_subtree(*child); }
                    self.node_mut(id)?.children.truncate(1);
                } else { self.add(Some(id), NodeKind::Text(value.into()))?; }
            }
            NodeKind::Text(_) => {
                if self.node(id)?.parent.is_none() && !value.chars().all(space) { return Err(invalid("Character data outside the document element")); }
                self.node_mut(id)?.kind = NodeKind::Text(value.into());
            }
            NodeKind::Comment(_) => {
                check_comment(value)?;
                self.node_mut(id)?.kind = NodeKind::Comment(normalize_eols(value));
            }
            NodeKind::Pi { .. } => return Err(invalid("Use replace_node to replace a processing instruction")),
        }
        Ok(())
    }
    pub fn set_attribute(&mut self, id: usize, uri: &str, local: &str, value: &str, prefix: Option<&str>) -> Result<()> {
        check_value(value)?;
        if escaped(value, true).len() > MAX_ATTRIBUTE { return Err(invalid("XML attribute exceeds the 1 MiB limit")); }
        let e = self.element(id)?;
        let found = e.attributes.iter().position(|a| a.name.expanded() == (uri, local));
        let name = match found { Some(i) if prefix.is_none() => e.attributes[i].name.clone(), _ => e.edit_name(uri, local, prefix, true)? };
        if found.is_some_and(|i| {
            e.attributes[i].name.prefix == name.prefix && e.attributes[i].value == value && (name.prefix.is_empty() || e.namespace(&name.prefix) == Some(uri))
        }) { return Ok(()); }
        if !name.prefix.is_empty() { self.bind(id, &name.prefix, uri)?; }
        let attributes = &mut self.element_mut(id)?.attributes;
        let attribute = Attribute { name, value: value.into() };
        match found { Some(i) => attributes[i] = attribute, None => attributes.push(attribute) }
        Ok(())
    }
    pub fn remove_attribute(&mut self, id: usize, uri: &str, local: &str) -> Result<()> {
        if self.element(id)?.attribute(uri, local).is_none() { return Ok(()); }
        self.element_mut(id)?.attributes.retain(|a| a.name.expanded() != (uri, local));
        Ok(())
    }
    pub fn ensure_namespace(&mut self, id: usize, uri: &str, preferred: &str) -> Result<String> {
        let e = self.element(id)?;
        if let Some((prefix, _)) = e.namespaces.iter().find(|(p, u)| !p.is_empty() && u == uri) { return Ok(prefix.clone()); }
        let preferred = if preferred.is_empty() { "ns" } else { preferred };
        let prefix = (0..).map(|n| if n == 0 { preferred.to_string() } else { format!("{preferred}{n}") }).find(|p| e.namespace(p).is_none()).unwrap();
        // A prefix unbound here is unbound along the whole path from the root, so one root declaration serves the document.
        self.declare_namespace(self.root, &prefix, uri)?;
        Ok(prefix)
    }
    pub fn set_attribute_ns(&mut self, id: usize, uri: &str, local: &str, value: &str, preferred: &str) -> Result<String> {
        check_local(local)?;
        check_value(value)?;
        let prefix = self.ensure_namespace(id, uri, preferred)?;
        self.set_attribute(id, uri, local, value, Some(&prefix))?;
        Ok(prefix)
    }
    pub fn rename(&mut self, id: usize, uri: &str, local: &str, prefix: Option<&str>) -> Result<()> {
        let name = self.element(id)?.edit_name(uri, local, prefix, false)?;
        self.bind(id, &name.prefix, uri)?;
        self.element_mut(id)?.name = name;
        Ok(())
    }
    pub fn declare_namespace(&mut self, id: usize, prefix: &str, uri: &str) -> Result<()> {
        let e = self.element(id)?;
        let mut names = std::iter::once(&e.name).chain(e.attributes.iter().map(|a| &a.name).filter(|n| !n.prefix.is_empty()));
        if names.any(|n| n.prefix == prefix && n.uri != uri) { return Err(invalid("Namespace binding conflicts with an existing name")); }
        self.bind(id, prefix, uri)
    }
    /// Bind `prefix` on an element. Descendants see a new prefix but keep their own meaning of an existing one.
    fn bind(&mut self, id: usize, prefix: &str, uri: &str) -> Result<()> {
        let old = &self.element(id)?.namespaces;
        if binding(old, prefix) == Some(uri) { return Ok(()); }
        let (mut namespaces, count) = (old.clone(), old.len());
        bind(&mut namespaces, prefix, uri)?;
        let added = namespaces.len() > count;
        self.element_mut(id)?.namespaces = namespaces;
        if added { self.inherit_namespaces(id); }
        Ok(())
    }
    /// Insert `source`'s root where the schema places it in `parent`, or at `index`, with its descendants in schema order.
    pub fn attach_document(&mut self, parent: usize, source: &Document, index: Option<usize>) -> Result<usize> {
        let (uri, local) = source.element(source.root)?.name.expanded();
        let index = match index { Some(i) => i, None => schema::insertion_position(self, parent, uri, local)? };
        let id = self.import_at(source, source.root, parent, index)?;
        schema::reorder(self, id, true, false)?;
        Ok(id)
    }
    /// Copies through a detached subtree, so the destination can be inside it.
    pub fn copy(&mut self, id: usize, parent: usize, index: usize) -> Result<usize> {
        let source = self.subtree(id)?;
        self.import_at(&source, source.root, parent, index)
    }
    pub fn subtree(&self, id: usize) -> Result<Document> {
        let mut result = Document { nodes: Vec::new(), root: 0, children: Vec::new(), declaration: None, mutation: 0 };
        result.root = result.import(self, id, None)?;
        Ok(result)
    }
    pub fn import_at(&mut self, source: &Document, id: usize, parent: usize, index: usize) -> Result<usize> {
        let new = self.import_all(source, &[id], Some(parent), index)?[0];
        self.inherit_namespaces(new);
        Ok(new)
    }
    /// Copy `ids` from `source` to consecutive positions from `index`, checking the size and depth limits first.
    fn import_all(&mut self, source: &Document, ids: &[usize], parent: Option<usize>, index: usize) -> Result<Vec<usize>> {
        self.check_index(parent, index)?;
        let depth = self.depth(parent)?;
        let size: usize = ids.iter().map(|&id| source.subtree_size(id, depth)).sum::<Result<_>>()?;
        if self.nodes.len() + size > MAX_NODES { return Err(invalid("XML exceeds the one-million allocated-node limit")); }
        let new = ids.iter().map(|&id| self.import(source, id, parent)).collect::<Result<Vec<_>>>()?;
        self.sequence_mut(parent)?[index..].rotate_right(new.len());
        Ok(new)
    }
    /// Parse `data` where `parent` is in scope and insert its nodes at `index`, in place of `replacing`.
    fn insert_fragment(&mut self, parent: Option<usize>, index: usize, data: &[u8], replacing: Option<usize>) -> Result<Vec<usize>> {
        let context = parent.map(|id| self.element(id).map(|e| e.namespaces.clone())).transpose()?;
        let source = parse_encoded(&decode(data, MAX_BYTES)?.0, "UTF-8", MAX_DEPTH, true, context)?;
        if parent.is_none() {
            // Only a replacement reaches the document level, where one element must remain.
            if source.elements(&source.children).count() != usize::from(replacing == Some(self.root)) {
                return Err(invalid("XML requires exactly one document element"));
            }
            source.check_outside()?;
        }
        let new = self.import_all(&source, &source.children, parent, index)?;
        if let Some(id) = replacing {
            self.sequence_mut(parent)?.remove(index + new.len());
            self.drop_subtree(id);
        }
        if parent.is_none() { self.set_root()?; }
        Ok(new)
    }
    pub fn move_node(&mut self, id: usize, parent: usize, index: usize) -> Result<()> {
        self.check_index(Some(parent), index)?;
        let mut ancestor = Some(parent);
        while let Some(p) = ancestor {
            if p == id { return Err(invalid("Cannot move a node into itself or its descendant")); }
            ancestor = self.node(p)?.parent;
        }
        self.subtree_size(id, self.depth(Some(parent))?)?;
        let (old_parent, old_index) = self.position(id)?;
        self.sequence_mut(old_parent)?.remove(old_index);
        let index = index - usize::from(old_parent == Some(parent) && old_index < index);
        self.sequence_mut(Some(parent))?.insert(index, id);
        self.node_mut(id)?.parent = Some(parent);
        self.inherit_namespaces(id);
        Ok(())
    }
    pub fn node(&self, id: usize) -> Result<&Node> { self.nodes.get(id).and_then(Option::as_ref).ok_or_else(stale) }
    pub(crate) fn node_mut(&mut self, id: usize) -> Result<&mut Node> {
        let node = self.nodes.get_mut(id).and_then(Option::as_mut).ok_or_else(stale)?;
        self.mutation = self.mutation.wrapping_add(1);
        Ok(node)
    }
    pub fn element(&self, id: usize) -> Result<&Element> { self.node(id)?.element().ok_or_else(|| invalid("Expected an XML element")) }
    /// An attribute's value, or `None` when `id` is not a live element that has it.
    pub fn attribute(&self, id: usize, uri: &str, local: &str) -> Option<&str> { self.node(id).ok()?.element()?.attribute(uri, local) }
    /// Text directly inside an element, without its descendants'.
    pub fn text(&self, id: usize) -> Result<String> {
        Ok(self.node(id)?.children.iter().filter_map(|&id| match &self.live(id).kind { NodeKind::Text(s) => Some(s.as_str()), _ => None }).collect())
    }
    pub(crate) fn only_text(&self, id: usize) -> Result<bool> { Ok(self.node(id)?.children.iter().all(|&id| matches!(self.live(id).kind, NodeKind::Text(_)))) }
    /// A node reached from a live one.
    pub(crate) fn live(&self, id: usize) -> &Node { self.nodes[id].as_ref().expect("live node") }
    pub(crate) fn element_mut(&mut self, id: usize) -> Result<&mut Element> {
        self.element(id)?;
        let NodeKind::Element(e) = &mut self.node_mut(id)?.kind else { unreachable!() };
        Ok(e)
    }
    pub fn element_children(&self, id: usize) -> Result<impl DoubleEndedIterator<Item = usize> + '_> { Ok(self.elements(&self.node(id)?.children)) }
    /// The only child with this name, if there is one.
    pub fn unique_child(&self, parent: usize, uri: &str, local: &str) -> Result<Option<usize>> {
        let mut found = self.element_children(parent)?.filter(|&id| self.live(id).element().is_some_and(|e| e.name.expanded() == (uri, local)));
        let child = found.next();
        if found.next().is_some() { return Err(invalid(format!("Multiple {local} elements"))); }
        Ok(child)
    }
    fn elements<'a>(&'a self, ids: &'a [usize]) -> impl DoubleEndedIterator<Item = usize> + 'a {
        ids.iter().copied().filter(|&id| self.live(id).element().is_some())
    }
    /// Elements in document order, including the supplied root when it is an element.
    pub fn descendants(&self, id: usize) -> Result<impl Iterator<Item = usize> + '_> {
        self.node(id)?;
        let mut stack = vec![id];
        Ok(std::iter::from_fn(move || {
            while let Some(id) = stack.pop() {
                let node = self.live(id);
                stack.extend(node.children.iter().rev().copied());
                if node.element().is_some() { return Some(id); }
            }
            None
        }))
    }
    pub fn element_ids(&self) -> Vec<usize> { self.descendants(self.root).expect("Document has a live root").collect() }
    pub(crate) fn sequence(&self, parent: Option<usize>) -> Result<&Vec<usize>> {
        match parent {
            Some(id) => {
                let n = self.node(id)?;
                if n.element().is_none() { return Err(invalid("Only elements have child content")); }
                Ok(&n.children)
            }
            None => Ok(&self.children),
        }
    }
    pub(crate) fn sequence_mut(&mut self, parent: Option<usize>) -> Result<&mut Vec<usize>> {
        self.mutation = self.mutation.wrapping_add(1);
        match parent { Some(id) => Ok(&mut self.node_mut(id)?.children), None => Ok(&mut self.children) }
    }
    pub(crate) fn add(&mut self, parent: Option<usize>, kind: NodeKind) -> Result<usize> {
        if self.nodes.len() >= MAX_NODES { return Err(invalid("XML exceeds the one-million allocated-node limit")); }
        let id = self.nodes.len();
        self.nodes.push(Some(Node { id, parent, kind, children: Vec::new() }));
        self.sequence_mut(parent)?.push(id);
        Ok(id)
    }
    fn append_text(&mut self, parent: Option<usize>, value: &str) -> Result<()> {
        if let Some(id) = self.sequence(parent)?.last().copied() {
            if let NodeKind::Text(old) = &mut self.node_mut(id)?.kind { old.push_str(value); return Ok(()); }
        }
        self.add(parent, NodeKind::Text(value.into()))?;
        Ok(())
    }
    pub(crate) fn drop_subtree(&mut self, id: usize) {
        let mut stack = vec![id];
        while let Some(id) = stack.pop() {
            if let Some(node) = self.nodes[id].take() {
                self.mutation = self.mutation.wrapping_add(1);
                stack.extend(node.children);
            }
        }
    }
    pub(crate) fn position(&self, id: usize) -> Result<(Option<usize>, usize)> {
        let parent = self.node(id)?.parent;
        Ok((parent, self.sequence(parent)?.iter().position(|i| *i == id).unwrap()))
    }
    pub(crate) fn remove(&mut self, id: usize) -> Result<()> {
        if id == self.root { return Err(invalid("Cannot delete the document element")); }
        let (parent, index) = self.position(id)?;
        self.sequence_mut(parent)?.remove(index);
        self.drop_subtree(id);
        Ok(())
    }
    fn check_index(&self, parent: Option<usize>, index: usize) -> Result<()> {
        if index > self.sequence(parent)?.len() { return Err(Error::Index("XML content index out of range".into())); }
        Ok(())
    }
    pub(crate) fn insert_kind(&mut self, parent: usize, index: usize, kind: NodeKind) -> Result<usize> {
        self.check_index(Some(parent), index)?;
        let id = self.add(Some(parent), kind)?;
        self.sequence_mut(Some(parent))?[index..].rotate_right(1);
        Ok(id)
    }
    pub(crate) fn import(&mut self, source: &Document, id: usize, parent: Option<usize>) -> Result<usize> {
        let node = source.node(id)?;
        let new = self.add(parent, node.kind.clone())?;
        for child in &node.children { self.import(source, *child, Some(new))?; }
        Ok(new)
    }
    pub(crate) fn depth(&self, mut parent: Option<usize>) -> Result<usize> {
        let mut depth = 0;
        while let Some(id) = parent {
            let node = self.node(id)?;
            depth += usize::from(node.element().is_some());
            parent = node.parent;
        }
        Ok(depth)
    }
    pub(crate) fn subtree_size(&self, id: usize, base_depth: usize) -> Result<usize> {
        let mut count = 0;
        let mut stack = vec![(id, base_depth)];
        while let Some((id, depth)) = stack.pop() {
            let node = self.node(id)?;
            let depth = depth + usize::from(node.element().is_some());
            if depth > MAX_DEPTH { return Err(invalid("XML exceeds the depth limit of 256")); }
            count += 1;
            stack.extend(node.children.iter().map(|id| (*id, depth)));
        }
        Ok(count)
    }
    // Existing contexts win: names and opaque QName values retain their meaning after moves.
    pub(crate) fn inherit_namespaces(&mut self, id: usize) {
        // Most elements share a list, so merge each pair of lists once. Keep the old list alive so that its address stays unique.
        let mut merged: HashMap<_, (Namespaces, Namespaces)> = HashMap::new();
        let mut stack = vec![id];
        while let Some(id) = stack.pop() {
            let inherited = self.live(id).parent.and_then(|p| self.live(p).element()).map(|e| e.namespaces.clone());
            let node = self.nodes[id].as_mut().unwrap();
            if let (Some(inherited), NodeKind::Element(e)) = (inherited, &mut node.kind) {
                let key = (Arc::as_ptr(&e.namespaces), Arc::as_ptr(&inherited));
                e.namespaces = merged.entry(key).or_insert_with(|| (merge_namespaces(&e.namespaces, &inherited), e.namespaces.clone())).0.clone();
            }
            stack.extend(node.children.iter().copied());
        }
    }
    fn check_outside(&self) -> Result<()> {
        if self.children.iter().any(|&id| matches!(&self.live(id).kind, NodeKind::Text(s) if !s.chars().all(space))) {
            return Err(invalid("Character data outside the document element"));
        }
        Ok(())
    }
    fn set_root(&mut self) -> Result<()> {
        self.check_outside()?;
        let roots = self.elements(&self.children).collect::<Vec<_>>();
        let [root] = roots[..] else { return Err(invalid("XML requires exactly one document element")) };
        self.root = root;
        Ok(())
    }
    fn write_node(&self, out: &mut String, id: usize, inherited: &Namespaces) -> Result<()> {
        let node = self.node(id)?;
        match &node.kind {
            NodeKind::Element(e) => {
                let name = e.name.lexical();
                write!(out, "<{name}").unwrap();
                if !Arc::ptr_eq(inherited, &e.namespaces) {
                    for (prefix, uri) in e.namespaces.iter().filter(|(prefix, uri)| binding(inherited, prefix) != Some(uri)) {
                        let colon = if prefix.is_empty() { "" } else { ":" };
                        write!(out, " xmlns{colon}{prefix}=\"{}\"", escaped(uri, true)).unwrap();
                    }
                }
                for a in &e.attributes { write!(out, " {}=\"{}\"", a.name.lexical(), escaped(&a.value, true)).unwrap(); }
                if node.children.is_empty() { out.push_str("/>"); } else {
                    out.push('>');
                    for child in &node.children { self.write_node(out, *child, &e.namespaces)?; }
                    write!(out, "</{name}>").unwrap();
                }
            }
            NodeKind::Text(s) => out.push_str(&escaped(s, false)),
            NodeKind::Comment(s) => write!(out, "<!--{s}-->").unwrap(),
            NodeKind::Pi { target, value } => write!(out, "<?{target}{}{value}?>", if value.is_empty() { "" } else { " " }).unwrap(),
        }
        if out.len() > MAX_BYTES { return Err(invalid("XML exceeds the 32 MiB serialized limit")); }
        Ok(())
    }
    pub(crate) fn serialize(&self) -> Result<String> {
        let mut seen = HashSet::new();
        let context_bytes: usize = self.nodes.iter().flatten().filter_map(Node::element).filter(|e| seen.insert(Arc::as_ptr(&e.namespaces)))
            .map(|e| context_size(&e.namespaces)).sum();
        if context_bytes > MAX_CONTEXT { return Err(invalid("XML exceeds the 64 MiB namespace-context limit")); }
        let mut out = String::new();
        if let Some(d) = &self.declaration {
            let standalone = d.standalone.as_ref().map_or(String::new(), |value| format!(" standalone=\"{value}\""));
            write!(out, "<?xml version=\"1.0\" encoding=\"UTF-8\"{standalone}?>").unwrap();
        }
        for id in &self.children { self.write_node(&mut out, *id, &base_namespaces())?; }
        Ok(out)
    }
    fn row(&self, id: usize) -> Result<Value> {
        let node = self.node(id)?;
        let kind = match node.kind {
            NodeKind::Element(_) => "element", NodeKind::Text(_) => "text", NodeKind::Comment(_) => "comment", NodeKind::Pi { .. } => "pi"
        };
        let mut row = json!({"id":node.id,"parent":node.parent,"kind":kind,"children":node.children});
        if let Some(e) = node.element() {
            let content = node.children.iter().map(|id| match &self.live(*id).kind {
                NodeKind::Element(_) => json!(["element", id]), NodeKind::Text(s) => json!(["text", s]), NodeKind::Comment(s) => json!(["comment", s]),
                NodeKind::Pi { target, value } => json!(["pi", [target, value]])
            }).collect::<Vec<_>>();
            row["qname"] = json!([e.name.uri, e.name.local]);
            row["prefix"] = json!(e.name.prefix);
            row["attributes"] = json!(e.attributes.iter().map(|a| [&a.name.uri, &a.name.local, &a.value]).collect::<Vec<_>>());
            row["attribute_prefixes"] = json!(e.attributes.iter().map(|a| &a.name.prefix).collect::<Vec<_>>());
            row["namespaces"] = json!(*e.namespaces);
            row["content"] = json!(content);
            row["text"] = json!(self.text(id)?);
        } else if let NodeKind::Pi { target, value } = &node.kind {
            row["target"] = json!(target);
            row["text"] = json!(value);
        } else { row["text"] = json!(node.text()); }
        Ok(row)
    }
}

// The event reader is deliberately supplemented: events are not a well-formedness guarantee.
fn attributes(start: &BytesStart<'_>) -> Result<Vec<(String, String)>> {
    let raw = start.attributes_raw();
    let mut quote = None;
    for (i, c) in raw.char_indices() {
        if let Some(q) = quote {
            if c == '<' { return Err(invalid("Literal '<' in XML attribute")); }
            if c == q {
                quote = None;
                if raw[i + 1..].chars().next().is_some_and(|c| !space(c)) { return Err(invalid("XML attributes require separating whitespace")); }
            }
        } else if matches!(c, '\'' | '"') { quote = Some(c); }
    }
    start.attributes().map(|a| {
        let a = a.map_err(invalid)?;
        if a.value.len() > MAX_ATTRIBUTE { return Err(invalid("XML attribute exceeds the 1 MiB limit")); }
        let value = a.normalized_value(XmlVersion::Implicit1_0).map_err(invalid)?.into_owned();
        check_value(&value)?;
        Ok((a.key.as_ref().into(), value))
    }).collect()
}
fn declaration(event: &BytesDecl<'_>, encoding: &str) -> Result<Declaration> {
    let start = BytesStart::from_content(event.as_ref(), 3);
    let attrs = attributes(&start)?;
    let names = attrs.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>();
    if !matches!(names.as_slice(), ["version"] | ["version", "encoding"] | ["version", "standalone"] | ["version", "encoding", "standalone"])
        || attrs[0].1 != "1.0" { return Err(invalid("Invalid or unsupported XML declaration")); }
    // Declaration pseudo-attributes are literal grammar, never entity references.
    if event.as_ref().contains('&') { return Err(invalid("Entity reference in XML declaration")); }
    let declared = attrs.iter().find(|(n, _)| n == "encoding").map(|(_, v)| v.to_ascii_uppercase());
    if declared.as_deref().is_some_and(|d| d != encoding && !(d == "UTF-16" && encoding.starts_with("UTF-16"))) {
        return Err(invalid("XML encoding declaration does not match supported UTF-8/UTF-16 input"));
    }
    let standalone = attrs.iter().find(|(n, _)| n == "standalone").map(|(_, v)| v.clone());
    if standalone.as_deref().is_some_and(|v| !matches!(v, "yes" | "no")) { return Err(invalid("Invalid XML standalone declaration")); }
    Ok(Declaration { standalone })
}
fn check_pi(target: &str, value: &str) -> Result<()> {
    check_value(value)?;
    if target.len() > MAX_BYTES { return Err(invalid("XML exceeds the 32 MiB limit")); }
    if !is_local(target) || target.eq_ignore_ascii_case("xml") { return Err(invalid("Invalid or reserved XML processing-instruction target")); }
    if value.contains("?>") { return Err(invalid("Processing instruction contains '?>'")); }
    Ok(())
}
fn check_comment(value: &str) -> Result<()> {
    check_value(value)?;
    if value.contains("--") || value.ends_with('-') { return Err(invalid("Invalid XML comment")); }
    Ok(())
}
/// Parse a document, or a sequence of nodes when `fragment` is true; `context` supplies the enclosing element's bindings.
fn parse_encoded(source: &str, encoding: &str, max_depth: usize, fragment: bool, context: Option<Namespaces>) -> Result<Document> {
    let mut reader = Reader::from_str(source);
    reader.config_mut().check_comments = true;
    let mut doc = Document { nodes: Vec::new(), root: 0, children: Vec::new(), declaration: None, mutation: 0 };
    let mut stack = Vec::new();
    let mut context_bytes = 0;
    let in_element = context.is_some();
    let context = context.unwrap_or_else(base_namespaces);
    loop {
        let at = reader.buffer_position();
        let event = reader.read_event().map_err(invalid)?;
        let parent = stack.last().copied();
        if parent.is_none() && !in_element && matches!(event, Event::CData(_) | Event::GeneralRef(_)) {
            return Err(invalid("Character data outside the document element"));
        }
        match event {
            Event::Start(ref start) | Event::Empty(ref start) => {
                if stack.len() >= max_depth { return Err(invalid(format!("XML exceeds the depth limit of {max_depth}"))); }
                let inherited = match parent { Some(id) => &doc.element(id)?.namespaces, None => &context };
                let element = Element::parse(start, inherited)?;
                if !Arc::ptr_eq(inherited, &element.namespaces) { context_bytes += context_size(&element.namespaces); }
                if context_bytes > MAX_CONTEXT { return Err(invalid("XML exceeds the 64 MiB namespace-context limit")); }
                let id = doc.add(parent, NodeKind::Element(element))?;
                if matches!(event, Event::Start(_)) { stack.push(id); }
            }
            Event::End(_) => { stack.pop(); }
            Event::Text(text) => {
                if text.as_ref().contains("]]>") { return Err(invalid("Literal ']]>' in XML text")); }
                doc.append_text(parent, &text.xml10_content())?;
            }
            Event::CData(text) => doc.append_text(parent, &text.xml10_content())?,
            Event::GeneralRef(reference) => {
                let mut buf = [0u8; 4];
                let value = match reference.resolve_char_ref().map_err(invalid)? {
                    Some(c) if xml_char(c) => c.encode_utf8(&mut buf), Some(_) => return Err(invalid("Illegal XML character")),
                    None => quick_xml::escape::resolve_predefined_entity(reference.as_ref()).ok_or_else(|| invalid("DTD and custom entities are disabled"))?
                };
                doc.append_text(parent, value)?;
            }
            Event::Comment(text) => {
                let value = text.xml10_content().into_owned();
                check_comment(&value)?;
                doc.add(parent, NodeKind::Comment(value))?;
            }
            Event::PI(pi) => {
                if !pi.content().is_empty() && !pi.content().starts_with(space) { return Err(invalid("XML processing-instruction data requires whitespace")); }
                let value = normalize_eols(pi.content()).get(1..).unwrap_or("").to_owned();
                check_pi(pi.target(), &value)?;
                doc.add(parent, NodeKind::Pi { target: pi.target().into(), value })?;
            }
            Event::Decl(d) => {
                if fragment || at != 0 || doc.declaration.is_some() { return Err(invalid("XML declaration must occur at the start")); }
                doc.declaration = Some(declaration(&d, encoding)?);
            }
            Event::DocType(_) => return Err(invalid("DTD processing is disabled")),
            Event::Eof => break,
        }
    }
    if !stack.is_empty() { return Err(invalid("Unclosed XML element")); }
    if !fragment { doc.set_root()?; }
    Ok(doc)
}
/// The decoded text and the encoding it was in.
fn decode(data: &[u8], max_bytes: usize) -> Result<(String, String)> {
    if data.len() > max_bytes { return Err(invalid("XML exceeds the input byte limit")); }
    let mut decoder = DecodingReader::new(data);
    let mut source = String::new();
    decoder.by_ref().take((max_bytes + 1) as u64).read_to_string(&mut source).map_err(invalid)?;
    if source.len() > max_bytes { return Err(invalid("XML exceeds the decoded byte limit")); }
    check_value(&source)?;
    Ok((source, decoder.encoding().name().into()))
}
pub(crate) fn parse_bytes(data: &[u8]) -> Result<Document> { parse_bytes_limited(data, MAX_BYTES, MAX_DEPTH) }
fn parse_bytes_limited(data: &[u8], max_bytes: usize, max_depth: usize) -> Result<Document> {
    let (source, encoding) = decode(data, max_bytes)?;
    parse_encoded(&source, &encoding, max_depth, false, None)
}

struct XmlState { document: Document, cached_bytes: Option<Vec<u8>>, revision: u64, live: bool, read_only: bool }

/// A handle to one XML tree, shared by standalone views and the containing package.
#[derive(Clone)]
#[pyclass(module = "oxml._core", from_py_object)]
pub struct Xml { state: Arc<RwLock<XmlState>> }
pub struct XmlRead<'a>(RwLockReadGuard<'a, XmlState>);
impl XmlRead<'_> { pub fn revision(&self) -> u64 { self.0.revision } }
impl Deref for XmlRead<'_> {
    type Target = Document;
    fn deref(&self) -> &Document { &self.0.document }
}
impl Xml {
    fn with_bytes(document: Document, cached_bytes: Option<Vec<u8>>) -> Self {
        Self { state: Arc::new(RwLock::new(XmlState { document, cached_bytes, revision: 0, live: true, read_only: false })) }
    }
    pub fn from_document(document: Document) -> Self { Self::with_bytes(document, None) }
    pub(crate) fn from_bytes_limited(data: &[u8], max_bytes: usize, max_depth: usize) -> Result<Self> {
        Ok(Self::with_bytes(parse_bytes_limited(data, max_bytes, max_depth)?, Some(data.to_vec())))
    }
    pub fn read(&self) -> Result<XmlRead<'_>> {
        let state = self.state.read().map_err(|_| invalid("XML state lock was poisoned"))?;
        if !state.live { return Err(stale()); }
        Ok(XmlRead(state))
    }
    pub fn edit<T>(&self, operation: impl FnOnce(&mut Document) -> Result<T>) -> Result<T> {
        let mut state = self.state.write().map_err(|_| invalid("XML state lock was poisoned"))?;
        if !state.live { return Err(stale()); }
        if state.read_only { return Err(invalid("Signed packages are read-only")); }
        let before = state.document.mutation;
        let result = operation(&mut state.document);
        // Includes partial edits before a failure, without dirtying rejected preconditions.
        if state.document.mutation != before {
            state.cached_bytes = None;
            state.revision += 1;
        }
        result
    }
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let mut state = self.state.write().map_err(|_| invalid("XML state lock was poisoned"))?;
        if !state.live { return Err(stale()); }
        if state.cached_bytes.is_none() { state.cached_bytes = Some(state.document.serialize()?.into_bytes()); }
        Ok(state.cached_bytes.as_ref().unwrap().clone())
    }
    pub fn subtree(&self, id: usize) -> Result<Vec<u8>> {
        let doc = self.read()?;
        doc.element(id)?;
        let mut out = String::new();
        // Include an empty default binding: the destination may have a nonempty default.
        doc.write_node(&mut out, id, &vec![("xml".into(), XML_NS.into())].into())?;
        Ok(out.into_bytes())
    }
    pub fn attach_document(&self, parent: usize, source: &Document, index: Option<usize>) -> Result<usize> {
        self.edit(|doc| doc.attach_document(parent, source, index))
    }
    pub(crate) fn set_read_only(&self, value: bool) { self.state.write().unwrap().read_only = value; }
}
#[pymethods]
impl Xml {
    #[new]
    pub fn new(data: &[u8]) -> Result<Self> { Self::from_bytes_limited(data, MAX_BYTES, MAX_DEPTH) }
    #[getter]
    pub fn root(&self) -> Result<usize> { Ok(self.read()?.root) }
    #[getter]
    pub fn revision(&self) -> u64 { self.state.read().unwrap().revision }
    pub fn same_state(&self, other: &Xml) -> bool { Arc::ptr_eq(&self.state, &other.state) }
    fn bytes<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyBytes>> { Ok(PyBytes::new(py, &py.detach(|| self.to_bytes())?)) }
    fn subtree_bytes<'py>(&self, py: Python<'py>, id: usize) -> PyResult<Bound<'py, PyBytes>> { Ok(PyBytes::new(py, &py.detach(|| self.subtree(id))?)) }
    pub fn document_text(&self) -> Result<String> { self.read()?.serialize() }
    pub fn node(&self, id: usize) -> Result<String> { Ok(self.read()?.row(id)?.to_string()) }
    pub fn is_element(&self, id: usize) -> Result<bool> { Ok(self.read()?.node(id)?.element().is_some()) }
    pub fn text(&self, id: usize) -> Result<String> {
        let doc = self.read()?;
        let node = doc.node(id)?;
        if node.element().is_some() { doc.text(id) } else { Ok(node.text().unwrap_or("").to_string()) }
    }
    pub fn qname(&self, id: usize) -> Result<(String, String)> {
        let doc = self.read()?;
        let (uri, local) = doc.element(id)?.name.expanded();
        Ok((uri.into(), local.into()))
    }
    pub fn attribute(&self, id: usize, uri: &str, local: &str) -> Result<Option<String>> {
        Ok(self.read()?.element(id)?.attribute(uri, local).map(str::to_owned))
    }
    pub fn element_ids(&self) -> Result<Vec<usize>> { Ok(self.read()?.element_ids()) }
    pub fn document_children(&self) -> Result<Vec<usize>> { Ok(self.read()?.children.clone()) }
    pub fn children(&self, id: usize) -> Result<Vec<usize>> { Ok(self.read()?.node(id)?.children.clone()) }
    pub fn child_count(&self, id: usize) -> Result<usize> { Ok(self.read()?.node(id)?.children.len()) }
    pub fn element_children(&self, id: usize) -> Result<Vec<usize>> {
        let doc = self.read()?;
        let children = doc.element_children(id)?;
        Ok(children.collect())
    }
    pub fn parent(&self, id: usize) -> Result<Option<usize>> { Ok(self.read()?.node(id)?.parent) }
    pub fn position(&self, id: usize) -> Result<(Option<usize>, usize)> { self.read()?.position(id) }
    pub fn set_text(&self, id: usize, value: &str) -> Result<()> { self.edit(|doc| doc.set_text(id, value)) }
    #[pyo3(signature=(id, uri, local, value, prefix=None))]
    pub fn set_attribute(&self, id: usize, uri: &str, local: &str, value: &str, prefix: Option<&str>) -> Result<()> {
        self.edit(|doc| doc.set_attribute(id, uri, local, value, prefix))
    }
    pub fn set_attribute_ns(&self, id: usize, uri: &str, local: &str, value: &str) -> Result<String> {
        self.edit(|doc| doc.set_attribute_ns(id, uri, local, value, schema::prefix_of(uri)))
    }
    pub fn remove_attribute(&self, id: usize, uri: &str, local: &str) -> Result<()> { self.edit(|doc| doc.remove_attribute(id, uri, local)) }
    #[pyo3(signature=(id, uri, local, prefix=None))]
    pub fn rename(&self, id: usize, uri: &str, local: &str, prefix: Option<&str>) -> Result<()> { self.edit(|doc| doc.rename(id, uri, local, prefix)) }
    pub fn declare_namespace(&self, id: usize, prefix: &str, uri: &str) -> Result<()> { self.edit(|doc| doc.declare_namespace(id, prefix, uri)) }
    pub fn insert_xml(&self, parent: usize, index: usize, data: &[u8]) -> Result<Vec<usize>> {
        self.edit(|doc| doc.insert_fragment(Some(parent), index, data, None))
    }
    #[pyo3(signature=(parent, data, index=None))]
    pub fn attach_xml(&self, parent: usize, data: &[u8], index: Option<usize>) -> Result<usize> { self.attach_document(parent, &parse_bytes(data)?, index) }
    #[pyo3(signature=(parent, source, id, index=None))]
    pub fn attach_element(&self, parent: usize, source: &Xml, id: usize, index: Option<usize>) -> Result<usize> {
        let source = source.read()?.subtree(id)?;
        self.attach_document(parent, &source, index)
    }
    pub fn insert_text(&self, parent: usize, index: usize, value: &str) -> Result<usize> {
        self.edit(|doc| { check_value(value)?; doc.insert_kind(parent, index, NodeKind::Text(value.into())) })
    }
    pub fn insert_comment(&self, parent: usize, index: usize, value: &str) -> Result<usize> {
        self.edit(|doc| {
            check_comment(value)?;
            doc.insert_kind(parent, index, NodeKind::Comment(normalize_eols(value)))
        })
    }
    #[pyo3(signature=(parent, index, target, value=""))]
    pub fn insert_pi(&self, parent: usize, index: usize, target: &str, value: &str) -> Result<usize> {
        self.edit(|doc| {
            check_pi(target, value)?;
            doc.insert_kind(parent, index, NodeKind::Pi { target: target.into(), value: normalize_eols(value) })
        })
    }
    pub fn delete(&self, id: usize) -> Result<()> { self.edit(|doc| doc.remove(id)) }
    pub fn replace_node(&self, id: usize, data: &[u8]) -> Result<Vec<usize>> {
        self.edit(|doc| { let (parent, index) = doc.position(id)?; doc.insert_fragment(parent, index, data, Some(id)) })
    }
    pub fn copy(&self, id: usize, parent: usize, index: usize) -> Result<usize> { self.edit(|doc| doc.copy(id, parent, index)) }
    pub fn copy_to(&self, id: usize, destination: &Xml, parent: usize, index: usize) -> Result<usize> {
        if self.same_state(destination) { return self.copy(id, parent, index); }
        let source = self.read()?.subtree(id)?;
        destination.edit(|doc| doc.import_at(&source, source.root, parent, index))
    }
    pub fn move_to(&self, id: usize, destination: &Xml, parent: usize, index: usize) -> Result<()> {
        if !self.same_state(destination) { return Err(invalid("Cross-part movement is not supported")); }
        self.move_node(id, parent, index)
    }
    pub fn move_node(&self, id: usize, parent: usize, index: usize) -> Result<()> { self.edit(|doc| doc.move_node(id, parent, index)) }
    pub fn replace(&self, data: &[u8]) -> Result<()> {
        let parsed = parse_bytes(data)?;
        self.edit(|doc| {
            let mut candidate = Document { nodes: vec![None; doc.nodes.len()], root: 0, children: Vec::new(), declaration: parsed.declaration.clone(),
                mutation: doc.mutation.wrapping_add(1) };
            for id in &parsed.children { candidate.import(&parsed, *id, None)?; }
            candidate.set_root()?;
            *doc = candidate;
            Ok(())
        })?;
        self.state.write().unwrap().cached_bytes = Some(data.to_vec());
        Ok(())
    }
    pub fn invalidate(&self) {
        let mut state = self.state.write().unwrap();
        state.live = false;
        state.document.nodes.clear();
        state.document.children.clear();
        state.cached_bytes = None;
        state.revision += 1;
    }
}
