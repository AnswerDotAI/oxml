//! Tracked text, paragraph marks and direct-property histories, sharing the native text editor.
use crate::{error::{invalid, unsupported, Result}, schema, text::{self, *}, xml::{self, Document, Node, NodeKind, Xml}};
use chrono::{DateTime, SecondsFormat, Utc};
use pyo3::prelude::*;
use std::{collections::HashSet, time::SystemTime};

pub fn is_revision_name(expanded: (&str, &str)) -> bool {
    matches!(
        expanded, (
            W, "ins" | "del" | "delText" | "delInstrText" | "cellIns" | "cellDel" | "cellMerge" | "numberingChange" | "pPrChange" | "rPrChange" | "sectPrChange"
                | "tblGridChange" | "tblPrChange" | "tblPrExChange" | "tcPrChange" | "trPrChange" | "moveFrom" | "moveTo" | "moveFromRangeStart"
                | "moveFromRangeEnd" | "moveToRangeStart" | "moveToRangeEnd" | "customXmlInsRangeStart" | "customXmlInsRangeEnd" | "customXmlDelRangeStart"
                | "customXmlDelRangeEnd" | "customXmlMoveFromRangeStart" | "customXmlMoveFromRangeEnd" | "customXmlMoveToRangeStart" | "customXmlMoveToRangeEnd"
        ) | (
            W14, "conflictIns" | "conflictDel" | "customXmlConflictInsRangeStart" | "customXmlConflictInsRangeEnd" | "customXmlConflictDelRangeStart"
                | "customXmlConflictDelRangeEnd"
        )
    )
}
pub fn is_revision(doc: &Document, id: usize) -> bool { doc.node(id).ok().and_then(Node::element).is_some_and(|e| is_revision_name(e.name.expanded())) }
pub fn contains(doc: &Document, root: usize) -> Result<bool> { Ok(doc.descendants(root)?.any(|id| is_revision(doc, id))) }
pub fn boundary_paragraph(doc: &Document, id: usize) -> Option<usize> {
    if !matches!(name(doc, id), Some("ins" | "del")) { return None; }
    let run = doc.node(id).ok()?.parent?;
    let properties = doc.node(run).ok()?.parent?;
    let paragraph = doc.node(properties).ok()?.parent?;
    (name(doc, run) == Some("rPr") && name(doc, properties) == Some("pPr") && name(doc, paragraph) == Some("p")).then_some(paragraph)
}

pub fn timestamp(date: Option<&str>) -> Result<String> {
    let date = match date {
        Some(date) => DateTime::parse_from_rfc3339(date).map_err(|_| invalid("date requires a timezone-aware datetime"))?.with_timezone(&Utc),
        None => DateTime::<Utc>::from(SystemTime::now()),
    };
    Ok(date.to_rfc3339_opts(if date.timestamp_subsec_nanos() == 0 { SecondsFormat::Secs } else { SecondsFormat::Micros }, true))
}
pub struct Metadata { author: String, date: String, used: HashSet<u64>, next: u64 }
impl Metadata {
    pub fn new(doc: &Document, author: &str, date: Option<&str>) -> Result<Self> {
        if author.is_empty() { return Err(invalid("A nonempty author is required")); }
        let date = timestamp(date)?;
        xml::check_value(author)?;
        let used = doc.nodes.iter().flatten().filter_map(|n| n.element()?.attribute(W, "id")?.trim().parse().ok()).collect();
        Ok(Self { author: author.into(), date, used, next: 0 })
    }
    /// The next revision or bookmark id unused in the tree.
    pub fn fresh(&mut self) -> u64 {
        while self.used.contains(&self.next) { self.next += 1; }
        self.next += 1;
        self.next - 1
    }
    pub fn insert(&mut self, doc: &mut Document, parent: usize, index: usize, kind: &str) -> Result<usize> {
        let id = doc.insert_element(parent, index, word_element(kind))?;
        let ident = self.fresh().to_string();
        for (key, value) in [("author", self.author.as_str()), ("date", self.date.as_str()), ("id", &ident)] { doc.set_attribute(id, W, key, value, None)?; }
        Ok(id)
    }
}
fn text_tag_for(local: &str, deleted: bool) -> Option<&'static str> {
    match (local, deleted) {
        ("t", true) => Some("delText"), ("instrText", true) => Some("delInstrText"), ("delText", false) => Some("t"),
        ("delInstrText", false) => Some("instrText"), _ => None
    }
}
fn visit_inline(doc: &Document, id: usize, mut out: Option<&mut String>) -> Result<()> {
    let parent = doc.node(id)?.parent.filter(|&p| name(doc, p) == Some("p"));
    let (deleted, parent) = match (name(doc, id), parent) {
        (Some("ins"), Some(p)) => (false, p), (Some("del"), Some(p)) => (true, p),
        _ => return Err(unsupported("Only inline insertion/deletion wrappers directly in paragraphs are supported"))
    };
    context(doc, parent)?;
    for &run in &doc.node(id)?.children {
        let node = doc.node(run)?;
        if node.element().is_none() {
            if matches!(&node.kind, NodeKind::Text(s) if !s.trim().is_empty()) { return Err(unsupported("Revision contains non-run text")); }
            continue;
        }
        if name(doc, run) != Some("r") {
            if name(doc, run).is_some_and(block_marker) { continue; }
            return Err(unsupported("Revision contains nested revisions or unsupported non-run content"));
        }
        for &item in &node.children {
            let tok = text::static_token(doc, item)?;
            if tok == Some(OPAQUE) { return Err(unsupported("Revision contains an unsupported run payload")); }
            if let Some(local) = name(doc, item) {
                if text_tag_for(local, deleted).is_some() { return Err(unsupported("Revision contains text with the wrong insertion/deletion form")); }
                if local == "rPr" {
                    if contains(doc, item)? { return Err(unsupported("Run-property revisions are unsupported")); }
                } else if !doc.only_text(item)? { return Err(unsupported("Revision text contains nested XML")); }
            }
            if let Some(buf) = out.as_deref_mut() { match tok { Some(s) => buf.push_str(s), None => buf.push_str(&doc.text(item)?) } }
        }
    }
    Ok(())
}
pub fn rename_text(doc: &mut Document, runs: &[usize], deleted: bool) -> Result<()> {
    for &run in runs {
        if name(doc, run) != Some("r") { continue; }
        for id in doc.node(run)?.children.clone() { if let Some(new) = name(doc, id).and_then(|n| text_tag_for(n, deleted)) { doc.rename(id, W, new, None)?; } }
    }
    Ok(())
}
fn check_boundary(doc: &Document, id: usize, following: Option<usize>) -> Result<(usize, usize)> {
    let paragraph = boundary_paragraph(doc, id).ok_or_else(|| unsupported("Not a paragraph-boundary revision"))?;
    check_paragraph(doc, paragraph, true, false)?;
    let following = following.or_else(|| doc.element_children(doc.node(paragraph).ok()?.parent?).ok()?.skip_while(|&p| p != paragraph).nth(1))
        .filter(|&p| name(doc, p) == Some("p")).ok_or_else(|| unsupported("Final paragraph marks and paragraph/table boundaries are unsupported"))?;
    check_paragraph(doc, following, true, true)?;
    if marks(doc, paragraph).len() != 1 || doc.node(id)?.children.iter().any(|&id| {
        let node = doc.live(id);
        node.element().is_some() || matches!(&node.kind, NodeKind::Text(s) if !s.trim().is_empty())
    }) { return Err(unsupported("Conflicting or nonempty paragraph-boundary markup is unsupported")); }
    Ok((paragraph, following))
}
pub fn add_mark(doc: &mut Document, paragraph: usize, kind: &str, attrs: &mut Metadata) -> Result<usize> {
    let ppr = match unique_child(doc, paragraph, "pPr")? { Some(id) => id, None => doc.insert_element(paragraph, 0, word_element("pPr"))? };
    let rpr = match unique_child(doc, ppr, "rPr")? {
        Some(id) => id, None => { let index = schema::insertion_position(doc, ppr, W, "rPr")?; doc.insert_element(ppr, index, word_element("rPr"))? }
    };
    let index = schema::insertion_position(doc, rpr, W, kind)?;
    attrs.insert(doc, rpr, index, kind)
}
fn property_owner(doc: &Document, properties: usize) -> Result<usize> {
    let owner = doc.node(properties)?.parent.ok_or_else(|| unsupported("Unsupported property revision location"))?;
    let valid = if name(doc, properties) == Some("pPr") { name(doc, owner) == Some("p") } else { matches!(name(doc, owner), Some("r" | "pPr")) };
    if !valid { return Err(unsupported("Unsupported property revision location")); }
    let paragraph = if matches!(name(doc, owner), Some("r" | "pPr")) { doc.node(owner)?.parent.unwrap_or(owner) } else { owner };
    if name(doc, paragraph) != Some("p") { return Err(unsupported("Expected properties of an ordinary run or paragraph")); }
    context(doc, paragraph)?;
    Ok(paragraph)
}
pub(crate) const PPR_TAILS: &[&str] = &["rPr", "sectPr"];
fn is_ppr_tail(doc: &Document, id: usize) -> bool { name(doc, id).is_some_and(|n| PPR_TAILS.contains(&n)) }
pub(crate) fn base_properties(doc: &Document, existing: Option<usize>, kind: &str) -> Result<Document> {
    let Some(id) = existing else { return Ok(Document::from_element(word_element(kind))) };
    let keep: Vec<_> = doc.node(id)?.children.iter().copied().filter(|&c| kind != "pPr" || !is_ppr_tail(doc, c)).collect();
    shell(doc, Some(id), &keep)
}

pub fn property_change(doc: &Document, id: usize) -> Result<(usize, usize)> {
    let kind = name(doc, id).unwrap_or("");
    let current = doc.node(id)?.parent.ok_or_else(|| unsupported("Expected a run or paragraph property change"))?;
    if !matches!(kind, "rPrChange" | "pPrChange") || name(doc, current) != kind.strip_suffix("Change") {
        return Err(unsupported("Expected a run or paragraph property change"));
    }
    property_owner(doc, current)?;
    unique_child(doc, doc.node(current)?.parent.unwrap(), name(doc, current).unwrap())?;
    let mut children = doc.element_children(id)?;
    let previous = match (children.next(), children.next()) {
        (Some(previous), None) if name(doc, previous) == name(doc, current) => previous,
        _ => return Err(unsupported("Property change requires exactly one previous-properties snapshot")),
    };
    if doc.descendants(current)?.any(|e| e != id && is_revision(doc, e)) {
        return Err(unsupported("Nested or conflicting property revision history is unsupported"));
    }
    if kind == "pPrChange" && doc.element_children(previous)?.any(|id| is_ppr_tail(doc, id)) {
        return Err(unsupported("Paragraph history cannot replace paragraph-mark or section properties"));
    }
    Ok((current, previous))
}
pub(crate) fn move_ppr_tails(doc: &mut Document, from: usize, to: usize) -> Result<()> {
    for child in doc.node(from)?.children.clone() { if is_ppr_tail(doc, child) { doc.move_node(child, to, doc.node(to)?.children.len())?; } }
    Ok(())
}
enum Action { Property(usize, usize), Boundary(usize, usize), Inline }
fn check(doc: &Document, id: usize, following: Option<usize>) -> Result<Action> {
    doc.node(id)?;
    if matches!(name(doc, id), Some("rPrChange" | "pPrChange")) {
        let (c, p) = property_change(doc, id)?;
        Ok(Action::Property(c, p))
    } else if boundary_paragraph(doc, id).is_some() { let (p, f) = check_boundary(doc, id, following)?; Ok(Action::Boundary(p, f)) }
    else { visit_inline(doc, id, None)?; Ok(Action::Inline) }
}
fn checked_apply(doc: &mut Document, id: usize, action: Action, accept: bool) -> Result<()> {
    match action {
        Action::Property(current, previous) => {
            if accept { return doc.remove(id); }
            let (parent, index) = doc.position(current)?;
            let restored = doc.copy(previous, parent.unwrap(), index)?;
            if name(doc, current) == Some("pPr") { move_ppr_tails(doc, current, restored)?; }
            doc.remove(current)
        }
        Action::Boundary(paragraph, following) => {
            if (name(doc, id) == Some("ins")) == accept { doc.remove(id) } else { text::join(doc, paragraph, following).map(|_| ()) }
        }
        Action::Inline => {
            if (name(doc, id) == Some("ins")) == accept {
                let children = doc.node(id)?.children.clone();
                if name(doc, id) == Some("del") { rename_text(doc, &children, false)?; }
                let (parent, mut index) = doc.position(id)?;
                for child in children {
                    doc.move_node(child, parent.unwrap(), index)?;
                    index += 1;
                }
            }
            doc.remove(id)
        }
    }
}
pub fn apply(doc: &mut Document, id: usize, accept: bool) -> Result<()> { let action = check(doc, id, None)?; checked_apply(doc, id, action, accept) }
fn collect_with_successors(doc: &Document, scope: usize) -> Result<Vec<(usize, Option<usize>)>> {
    fn visit(doc: &Document, id: usize, following: Option<usize>, revisions: &mut Vec<(usize, Option<usize>)>) -> Result<()> {
        if is_revision(doc, id) { revisions.push((id, following)); return Ok(()); }
        let mut children = doc.element_children(id)?.peekable();
        while let Some(child) = children.next() {
            let next = if name(doc, child) == Some("p") { children.peek().copied() } else { following };
            visit(doc, child, next, revisions)?;
        }
        Ok(())
    }
    let mut revisions = Vec::new();
    visit(doc, scope, None, &mut revisions)?;
    Ok(revisions)
}
pub fn collect(doc: &Document, scope: usize) -> Result<Vec<usize>> { Ok(collect_with_successors(doc, scope)?.into_iter().map(|(id, _)| id).collect()) }
pub fn apply_all(doc: &mut Document, scope: usize, accept: bool) -> Result<usize> {
    let ids = collect_with_successors(doc, scope)?;
    let actions = ids.iter().map(|&(id, following)| check(doc, id, following)).collect::<Result<Vec<_>>>()?;
    for (&(id, _), action) in ids.iter().zip(actions) { checked_apply(doc, id, action, accept)?; }
    Ok(ids.len())
}
pub fn revision_text(doc: &Document, id: usize) -> Result<String> {
    doc.node(id)?;
    if matches!(name(doc, id), Some("rPrChange" | "pPrChange")) { return Ok(String::new()); }
    if boundary_paragraph(doc, id).is_some() { return Ok("\n".into()); }
    let mut result = String::new();
    visit_inline(doc, id, Some(&mut result))?;
    Ok(result)
}
pub fn format(doc: &mut Document, target: usize, properties: &Document, attrs: &mut Metadata) -> Result<usize> {
    let expected = match name(doc, target) {
        Some("r") => "rPr", Some("p") => "pPr", _ => return Err(invalid("Formatting target requires a run or paragraph"))
    };
    let paragraph = if expected == "pPr" { Some(target) } else { doc.node(target)?.parent };
    let paragraph = paragraph.filter(|&id| name(doc, id) == Some("p")).ok_or_else(|| unsupported("Formatting requires an ordinary paragraph"))?;
    context(doc, paragraph)?;
    if name(properties, properties.root) != Some(expected) { return Err(invalid(format!("Expected w:{expected} properties"))); }
    if expected == "pPr" && properties.element_children(properties.root)?.any(|id| is_ppr_tail(properties, id)) {
        return Err(invalid("Supply paragraph base properties only; paragraph-mark and section properties are retained"));
    }
    let old = unique_child(doc, target, expected)?;
    if contains(properties, properties.root)? || old.map(|id| contains(doc, id)).transpose()?.unwrap_or(false) {
        return Err(unsupported("Nested or conflicting property revision history is unsupported"));
    }
    let previous = base_properties(doc, old, expected)?;
    // Property elements need their ordinary run/paragraph context for schema ordering.
    let mut replacement = shell(doc, Some(target), &[])?;
    let replacement_root = replacement.import(properties, properties.root, Some(replacement.root))?;
    if let Some(old) = old.filter(|_| expected == "pPr") {
        for &id in &doc.node(old)?.children { if is_ppr_tail(doc, id) { replacement.import(doc, id, Some(replacement_root))?; } }
    }
    let kind = format!("{expected}Change");
    let index = schema::insertion_position(&mut replacement, replacement_root, W, &kind)?;
    let history = attrs.insert(&mut replacement, replacement_root, index, &kind)?;
    replacement.import_at(&previous, previous.root, history, 0)?;
    let index = old.map(|id| doc.position(id).map(|(_, i)| i)).transpose()?.unwrap_or(0);
    let current = doc.import_at(&replacement, replacement_root, target, index)?;
    if let Some(old) = old { doc.remove(old)?; }
    Ok(child(doc, current, &kind).unwrap())
}
pub fn tracked_replace(doc: &mut Document, scope: usize, range_root: usize, start: usize, end: usize, text: &str, attrs: &mut Metadata) -> Result<Vec<usize>> {
    let plan = Replacement::from_text(doc, range_root, start, end, text)?;
    inside(doc, scope, plan.parts[0].paragraph)?;
    if plan.is_multiline() && name(doc, scope) == Some("p") {
        return Err(unsupported("Tracked paragraph creation requires a containing Story, not paragraph-only scope"));
    }
    apply_replacement(doc, plan, attrs)
}
/// Record prepared selections as deletions and each chunk's nodes as an insertion, splitting and joining paragraphs between chunks.
pub fn apply_replacement(doc: &mut Document, plan: Replacement, attrs: &mut Metadata) -> Result<Vec<usize>> {
    if plan.is_empty() { return Ok(Vec::new()); }
    let isolated = plan.parts.into_iter().map(|p| isolate(doc, p, true)).collect::<Result<Vec<_>>>()?;
    let mut created = Vec::new();
    let mut index = isolated[0].index;
    for (i, part) in isolated.iter().enumerate() {
        if part.runs.is_empty() { continue; }
        let element = attrs.insert(doc, part.paragraph, part.index, "del")?;
        for &run in &part.runs { doc.move_node(run, element, doc.node(element)?.children.len())?; }
        rename_text(doc, &part.runs, true)?;
        created.push(element);
        if i == 0 { index += 1; }
    }
    let paragraph = isolated[0].paragraph;
    for (i, chunk) in plan.chunks.iter().enumerate() {
        if !chunk.is_empty() {
            let element = attrs.insert(doc, paragraph, index, "ins")?;
            for (at, node) in chunk.iter().enumerate() { attach(doc, element, at, node)?; }
            created.push(element);
            index += 1;
        }
        if i + 1 < plan.chunks.len() {
            let (left, _) = split_at(doc, paragraph, index)?;
            created.push(add_mark(doc, left, "ins", attrs)?);
            index = content_start(doc, paragraph)?;
        }
    }
    for part in &isolated[..isolated.len() - 1] { created.push(add_mark(doc, part.paragraph, "del", attrs)?); }
    Ok(created)
}

#[pyfunction]
pub fn has_revisions(xml: &Xml, id: usize) -> Result<bool> { contains(&*xml.read()?, id) }
#[pyfunction]
pub fn revision_ids(py: Python<'_>, story: &Story) -> Result<Vec<usize>> { py.detach(|| collect(&*story.xml.read()?, story.element)) }
#[pyfunction(name = "revision_text")]
pub fn py_revision_text(xml: &Xml, id: usize) -> Result<String> { revision_text(&*xml.read()?, id) }
#[pyfunction]
pub fn revision_is_boundary(xml: &Xml, id: usize) -> Result<bool> {
    let doc = xml.read()?;
    doc.node(id)?;
    Ok(boundary_paragraph(&doc, id).is_some())
}
#[pyfunction]
pub fn revision_properties(xml: &Xml, id: usize) -> Result<(usize, usize)> { property_change(&*xml.read()?, id) }
#[pyfunction]
pub fn revision_apply(py: Python<'_>, xml: &Xml, id: usize, accept: bool) -> Result<()> { py.detach(|| xml.edit(|doc| apply(doc, id, accept))) }
#[pyfunction]
pub fn revisions_apply(py: Python<'_>, story: &Story, accept: bool) -> Result<usize> {
    py.detach(|| story.xml.edit(|doc| apply_all(doc, story.element, accept)))
}
#[pyfunction]
#[pyo3(signature=(story, span, text, author, date=None))]
pub fn revisions_replace(py: Python<'_>, story: &Story, span: &text::Range, text: &str, author: &str, date: Option<&str>) -> Result<Vec<usize>> {
    span.editable()?;
    if !story.xml.same_state(&span.story.xml) { return Err(invalid("Target is outside this story")); }
    py.detach(|| {
        story.xml.edit(|doc| {
            let mut attrs = Metadata::new(doc, author, date)?;
            tracked_replace(doc, story.element, span.story.element, span.start, span.end, text, &mut attrs)
        })
    })
}
#[pyfunction]
#[pyo3(signature=(story, target, properties, author, date=None))]
pub fn revisions_format(py: Python<'_>, story: &Story, target: usize, properties: &[u8], author: &str, date: Option<&str>) -> Result<usize> {
    let properties = xml::parse_bytes(properties)?;
    py.detach(|| {
        story.xml.edit(|doc| {
            inside(doc, story.element, target)?;
            let mut attrs = Metadata::new(doc, author, date)?;
            format(doc, target, &properties, &mut attrs)
        })
    })
}
