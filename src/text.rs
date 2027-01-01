//! Word text projections and edits over the native XML tree. Offsets count Unicode code points.
use crate::{error::{invalid, unsupported, Error, Result}, revisions, xml::{self, Document, Element, NodeKind, Xml}};
use pyo3::prelude::*;

pub const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
pub const W14: &str = "http://schemas.microsoft.com/office/word/2010/wordml";
pub const XML: &str = xml::XML_NS;
pub const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
pub(crate) const HYPERLINK: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink";
pub const OPAQUE: &str = "\u{fffc}";
pub fn name(doc: &Document, id: usize) -> Option<&str> { doc.node(id).ok()?.element().filter(|e| e.name.uri == W).map(|e| e.name.local.as_str()) }
pub fn container(name: &str) -> bool { matches!(name, "document" | "body" | "hdr" | "ftr" | "footnote" | "endnote" | "comment" | "tbl" | "tr" | "tc") }
pub(crate) fn block_marker(name: &str) -> bool { matches!(name, "bookmarkStart" | "bookmarkEnd" | "commentRangeStart" | "commentRangeEnd" | "proofErr") }
pub(crate) fn marker(name: &str) -> bool {
    matches!(
        name, "bookmarkStart" | "bookmarkEnd" | "commentRangeStart" | "commentRangeEnd" | "annotationRef" | "commentReference" | "footnoteRef" | "endnoteRef"
            | "footnoteReference" | "endnoteReference"
    )
}
pub fn child(doc: &Document, id: usize, local: &str) -> Option<usize> { doc.element_children(id).ok()?.find(|&id| name(doc, id) == Some(local)) }
pub(crate) fn children<'a>(doc: &'a Document, parent: usize, local: &'a str) -> Result<impl Iterator<Item = usize> + 'a> {
    Ok(doc.element_children(parent)?.filter(move |&id| name(doc, id) == Some(local)))
}
pub fn unique_child(doc: &Document, parent: usize, local: &str) -> Result<Option<usize>> { doc.unique_child(parent, W, local) }
pub fn inside(doc: &Document, root: usize, id: usize) -> Result<()> {
    if doc.ancestors(id)?.any(|n| n == root) { Ok(()) } else { Err(invalid("Target is outside this story")) }
}
fn check_ppr_revisions(doc: &Document, properties: usize, boundaries: bool, history: bool, message: &str) -> Result<()> {
    for element in doc.descendants(properties)? {
        if !revisions::is_revision(doc, element) { continue; }
        let allowed = if revisions::boundary_paragraph(doc, element).is_some() { boundaries }
        else { history && name(doc, element).is_some_and(|n| n.ends_with("Change")) };
        if !allowed { return Err(unsupported(message)); }
    }
    Ok(())
}
pub fn context(doc: &Document, id: usize) -> Result<()> {
    for id in doc.ancestors(id)? {
        let local = name(doc, id).unwrap_or("");
        if !container(local) && !matches!(local, "p" | "footnotes" | "endnotes" | "comments") {
            return Err(unsupported("Editing inside fields, content controls or other opaque containers is unsupported"));
        }
        let props: &[&str] = match local { "p" => &["pPr"], "tr" => &["trPr", "tblPrEx"], "tc" => &["tcPr"], "tbl" => &["tblPr", "tblGrid"], _ => &[] };
        for properties in doc.element_children(id)?.filter(|&c| name(doc, c).is_some_and(|n| props.contains(&n))) {
            if local == "p" {
                check_ppr_revisions(doc, properties, true, true, "Paragraph or table revision context is unsupported")?;
            } else if revisions::contains(doc, properties)? { return Err(unsupported("Paragraph or table revision context is unsupported")); }
        }
    }
    Ok(())
}
pub fn history(doc: &Document, id: usize) -> bool { doc.descendants(id).is_ok_and(|mut nodes| nodes.any(|id| name(doc, id) == Some("rPrChange"))) }
pub fn unsafe_content(doc: &Document, id: usize) -> bool {
    match name(doc, id) {
        Some("ins" | "del" | "rPr" | "pPr") => false, Some("sdt" | "txbxContent" | "moveFrom" | "moveTo" | "delText") => true,
        _ => doc.node(id).is_ok_and(|n| n.children.iter().any(|&id| unsafe_content(doc, id)))
    }
}
/// Static projection of a run child, or `None` for `<w:t>`/`<w:delText>` whose text is read from the node.
pub(crate) fn static_token(doc: &Document, id: usize) -> Result<Option<&'static str>> {
    let node = doc.node(id)?;
    let Some(e) = node.element() else { return Ok(Some(if matches!(&node.kind, NodeKind::Text(s) if !s.trim().is_empty()) { OPAQUE } else { "" })); };
    Ok(match name(doc, id) {
        Some("rPr" | "annotationRef" | "commentReference" | "footnoteRef" | "endnoteRef" | "footnoteReference" | "endnoteReference" | "fldChar" | "instrText"
            | "delInstrText" | "lastRenderedPageBreak",) => Some(""), Some("t" | "delText") => None, Some("tab") => Some("\t"),
        Some("br" | "cr") if e.attribute(W, "type").unwrap_or("textWrapping") == "textWrapping" => Some("\u{b}"), _ => Some(OPAQUE)
    })
}
pub fn token(doc: &Document, id: usize) -> Result<String> { match static_token(doc, id)? { Some(s) => Ok(s.into()), None => doc.text(id) } }
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum View { Current, Original }
impl View {
    fn parse(value: &str) -> Result<Self> {
        match value { "current" => Ok(Self::Current), "original" => Ok(Self::Original), _ => Err(invalid("view must be current or original")) }
    }
    fn label(self) -> &'static str { if self == Self::Current { "current" } else { "original" } }
    pub(crate) fn includes(self, local: &str) -> bool { match local { "ins" => self == Self::Current, "del" => self == Self::Original, _ => true } }
}
#[derive(Clone, Copy, Debug)]
pub struct Span { pub element: Option<usize>, pub start: usize, pub end: usize }
#[derive(Clone, Copy, Debug)]
pub struct Barrier { pub start: usize, pub end: usize, pub revision: bool }
/// A field in either form: `element` is the `fldSimple`, or the run holding its `begin` marker; `result` is its cached text.
#[derive(Clone, Debug)]
pub struct Field {
    pub start: usize, pub end: usize, pub result: (usize, usize), pub instruction: String, pub element: usize, pub separate: Option<usize>,
    pub close: Option<usize>
}
#[derive(Default, Debug)]
pub struct Projection { pub text: String, pub len: usize, pub spans: Vec<Span>, pub barriers: Vec<Barrier>, pub fields: Vec<Field> }
struct Projector<'a, const N: usize> { doc: &'a Document, view: View, out: Projection, open: Vec<Field>, targets: [usize; N], found: [Option<usize>; N] }
impl<'a, const N: usize> Projector<'a, N> {
    fn mark(&mut self, id: usize) { for (slot, &target) in self.found.iter_mut().zip(&self.targets) { if target == id { *slot = Some(self.out.len); } } }
    fn push(&mut self, value: &str) {
        self.out.text.push_str(value);
        self.out.len += value.chars().count();
    }
    fn block(&mut self, start: usize, end: usize, revision: bool) { self.out.barriers.push(Barrier { start, end, revision }); }
    fn field_marker(&mut self, run: usize, kind: &str) {
        let at = self.out.len;
        match kind {
            "begin" => self.open.push(Field { start: at, end: at, result: (at, at), instruction: String::new(), element: run, separate: None, close: None }),
            "separate" => match self.open.last_mut() {
                Some(field) => {
                    field.result.0 = at;
                    field.separate = Some(run);
                }
                None => self.block(at, at, false),
            },
            "end" => match self.open.pop() {
                Some(mut field) => {
                    field.result.1 = at;
                    // A field without a cached result still occupies one place, so a diff can see it come and go.
                    if field.result.0 == at { self.push(OPAQUE); }
                    field.end = self.out.len;
                    field.close = Some(run);
                    self.out.fields.push(field);
                }
                None => self.block(at, at, false),
            },
            _ => self.block(at, at, false),
        }
    }
    fn children(&mut self, parent: usize, visible: bool) -> Result<()> { self.doc.node(parent)?.children.iter().try_for_each(|&id| self.node(id, visible)) }
    fn node(&mut self, id: usize, visible: bool) -> Result<()> {
        self.mark(id);
        let (doc, start) = (self.doc, self.out.len);
        let node = doc.node(id)?;
        match name(doc, id) {
            Some("r") => {
                for &item in &node.children { self.mark(item); if visible { self.run_item(id, item)?; } }
                if visible && history(doc, id) { self.block(start, self.out.len, true); }
            }
            Some(local @ ("ins" | "del" | "hyperlink")) => {
                self.children(id, visible && self.view.includes(local))?;
                self.block(start, self.out.len, true);
            }
            Some("fldSimple") => {
                self.children(id, visible)?;
                if visible {
                    let result = (start, self.out.len);
                    if result.0 == result.1 { self.push(OPAQUE); }
                    let instruction = doc.attribute(id, W, "instr").unwrap_or("").into();
                    self.out.fields.push(Field { start, end: self.out.len, result, instruction, element: id, separate: None, close: None });
                }
            }
            Some(n) if block_marker(n) || n == "pPr" => (),
            _ if visible => {
                if matches!(node.kind, NodeKind::Comment(_) | NodeKind::Pi { .. }) { self.block(start, start, false); }
                if node.element().is_some() || matches!(&node.kind, NodeKind::Text(s) if !s.trim().is_empty()) {
                    self.block(start, start + 1, false);
                    self.push(OPAQUE);
                }
            }
            _ => (),
        }
        Ok(())
    }
    fn run_item(&mut self, run: usize, item: usize) -> Result<()> {
        let (doc, at) = (self.doc, self.out.len);
        let local = name(doc, item);
        match static_token(doc, item)? {
            None => {
                let mut only_text = true;
                for &child in &doc.node(item)?.children { if let NodeKind::Text(s) = &doc.live(child).kind { self.push(s); } else { only_text = false; } }
                if !only_text { self.block(at, at + (self.out.len - at).max(1), false); }
            }
            Some(value) => {
                if value == OPAQUE { self.block(at, at + 1, false); }
                if matches!(doc.node(item)?.kind, NodeKind::Comment(_) | NodeKind::Pi { .. })
                    || matches!(local, Some("annotationRef" | "footnoteRef" | "endnoteRef")) { self.block(at, at, false); }
                match local {
                    Some("fldChar") => self.field_marker(run, doc.attribute(item, W, "fldCharType").unwrap_or("")),
                    Some("instrText" | "delInstrText") => { if let Some(field) = self.open.last_mut() { field.instruction.push_str(&doc.text(item)?); } }
                    _ => (),
                }
                self.push(value);
            }
        }
        Ok(())
    }
}

fn paragraph_seeking<const N: usize>(doc: &Document, element: usize, view: View, targets: [usize; N]) -> Result<(Projection, [Option<usize>; N])> {
    let mut projector = Projector { doc, view, out: Projection::default(), open: Vec::new(), targets, found: [None; N] };
    for &id in &doc.node(element)?.children {
        let start = projector.out.len;
        projector.node(id, true)?;
        projector.out.spans.push(Span { element: doc.live(id).element().map(|_| id), start, end: projector.out.len });
    }
    // A field left open here continues in a later paragraph, so its tail stays opaque.
    for field in projector.open { projector.out.barriers.push(Barrier { start: field.start, end: projector.out.len, revision: false }); }
    Ok((projector.out, projector.found))
}
pub fn paragraph(doc: &Document, element: usize, view: View) -> Result<Projection> { Ok(paragraph_seeking(doc, element, view, [])?.0) }
pub fn marks(doc: &Document, paragraph: usize) -> Vec<usize> {
    child(doc, paragraph, "pPr").and_then(|p| child(doc, p, "rPr"))
        .map(|p| doc.live(p).children.iter().copied().filter(|&id| matches!(name(doc, id), Some("ins" | "del"))).collect()).unwrap_or_default()
}
fn hidden_break(doc: &Document, paragraph: usize, view: View) -> bool {
    let m = marks(doc, paragraph);
    m.len() == 1 && !view.includes(name(doc, m[0]).unwrap())
}
pub fn adjacent(doc: &Document, first: usize, second: usize) -> Result<bool> {
    let parent = doc.node(first)?.parent;
    if parent.is_none() || parent != doc.node(second)?.parent { return Ok(false); }
    let mut children = doc.element_children(parent.unwrap())?;
    Ok(children.find(|&id| id == first).is_some() && children.next() == Some(second))
}
#[derive(Debug)]
pub struct Row { pub paragraph: Option<usize>, pub position: usize, pub projection: Projection, pub separated: bool }

fn paragraphs_seeking<const N: usize>(doc: &Document, root: usize, view: View, targets: [usize; N]) -> Result<(Vec<Row>, [Option<usize>; N])> {
    enum Item { Paragraph(usize, bool), Marker(usize), Opaque }
    fn walk(doc: &Document, id: usize, view: View, out: &mut Vec<Item>) -> Result<()> {
        if name(doc, id) == Some("p") { out.push(Item::Paragraph(id, false)); return Ok(()); }
        let mut prev_p = None;
        for child in doc.element_children(id)? {
            match name(doc, child) {
                Some("p") => {
                    out.push(Item::Paragraph(child, prev_p.is_some_and(|p| hidden_break(doc, p, view))));
                    prev_p = Some(child);
                }
                Some(n) if container(n) => {
                    prev_p = None;
                    walk(doc, child, view, out)?;
                }
                Some(n) if block_marker(n) => out.push(Item::Marker(child)),
                Some("tblPr" | "tblGrid" | "trPr" | "tblPrEx" | "tcPr" | "sectPr" | "background") => prev_p = None,
                _ => {
                    prev_p = None;
                    out.push(Item::Opaque);
                }
            }
        }
        Ok(())
    }
    let mut items = Vec::new();
    walk(doc, root, view, &mut items)?;
    let (mut rows, mut found, mut position) = (Vec::<Row>::new(), [None; N], 0);
    for item in items {
        if let Item::Marker(id) = item { for (slot, &target) in found.iter_mut().zip(&targets) { if target == id { *slot = Some(position); } } continue; }
        let (paragraph, hidden) = match item { Item::Paragraph(id, hidden) => (Some(id), hidden), _ => (None, false) };
        let separated = !rows.is_empty() && !hidden;
        if separated { position += 1; }
        let projection = match paragraph {
            Some(id) => {
                let (proj, hits) = paragraph_seeking(doc, id, view, targets)?;
                for (slot, hit) in found.iter_mut().zip(hits) { if let Some(offset) = hit { *slot = Some(position + offset); } }
                proj
            }
            None => Projection { text: OPAQUE.into(), len: 1, ..Projection::default() },
        };
        let len = projection.len;
        rows.push(Row { paragraph, position, projection, separated });
        position += len;
    }
    Ok((rows, found))
}

pub fn paragraphs(doc: &Document, root: usize, view: View) -> Result<Vec<Row>> { Ok(paragraphs_seeking(doc, root, view, [])?.0) }
pub fn projected_text(rows: &[Row]) -> String {
    let mut text = String::new();
    for row in rows {
        if row.separated { text.push('\n'); }
        text.push_str(&row.projection.text);
    }
    text
}
fn slice(value: &str, start: usize, end: usize) -> String { value.chars().skip(start).take(end - start).collect() }

/// A detached XML shell used only to snapshot the formatting that an edit will reuse.
pub fn shell(doc: &Document, template: Option<usize>, properties: &[usize]) -> Result<Document> {
    let element = match template { Some(id) => doc.element(id)?.clone(), None => word_element("r") };
    let mut result = Document::from_element(element);
    for &id in properties { result.import(doc, id, Some(result.root))?; }
    Ok(result)
}
pub fn word_element(local: &str) -> Element { Element::new(W, local, "w") }
pub fn attach(doc: &mut Document, parent: usize, index: usize, source: &Document) -> Result<usize> { doc.import_at(source, source.root, parent, index) }
pub fn run_text(doc: &Document, template: Option<usize>, text: &str) -> Result<Document> {
    if text.contains(['\n', '\r']) { return Err(unsupported("Paragraph insertion/joining is unsupported; use \\v for a line break")); }
    if !text.chars().all(|c| c == '\u{b}' || xml::xml_char(c)) { return Err(invalid("Illegal XML character")); }
    let properties =
        template.map(|id| doc.live(id).children.iter().copied().filter(|&id| name(doc, id) == Some("rPr")).collect::<Vec<_>>()).unwrap_or_default();
    let mut result = shell(doc, template, &properties)?;
    let mut start = 0;
    let append = |result: &mut Document, local: &str, value: &str| -> Result<()> {
        let id = result.add(Some(result.root), NodeKind::Element(word_element(local)))?;
        if local == "t" {
            result.set_attribute(id, XML, "space", "preserve", None)?;
            result.set_text(id, value)?;
        }
        Ok(())
    };
    for (index, c) in text.char_indices() {
        if c != '\t' && c != '\u{b}' { continue; }
        if start < index { append(&mut result, "t", &text[start..index])?; }
        append(&mut result, if c == '\t' { "tab" } else { "br" }, "")?;
        start = index + c.len_utf8();
    }
    if start < text.len() { append(&mut result, "t", &text[start..])?; }
    Ok(result)
}
pub fn split_run(doc: &mut Document, run: usize, offset: usize) -> Result<usize> {
    let (parent, index) = doc.position(run)?;
    let parent = parent.ok_or_else(|| invalid("Run has no paragraph"))?;
    let nodes = doc.node(run)?.children.clone();
    let right = doc.copy(run, parent, index + 1)?;
    let copied = doc.node(right)?.children.clone();
    let mut position = 0;
    for (id, other) in nodes.into_iter().zip(copied) {
        if name(doc, id) == Some("rPr") { continue; }
        let value = token(doc, id)?;
        let end = position + value.chars().count();
        if position < offset && offset < end {
            for (id, value) in [(id, slice(&value, 0, offset - position)), (other, slice(&value, offset - position, end - position))] {
                doc.set_text(id, &value)?;
                doc.set_attribute(id, XML, "space", "preserve", None)?;
            }
        } else if end <= offset && (!value.is_empty() || position < offset) { doc.remove(other)?; }
        else { doc.remove(id)?; }
        position = end;
    }
    Ok(index + 1)
}
/// Insert a complex field at `index` in `parent`: the markers and instruction, with `content` moved in as the cached result.
pub(crate) fn complex_field(doc: &mut Document, parent: usize, index: usize, instruction: &str, flags: &[(&str, String)], content: Vec<usize>) -> Result<()> {
    let marker = |kind: &str| -> Result<Document> {
        let mut run = Document::from_element(word_element("r"));
        let element = run.insert_kind(run.root, 0, NodeKind::Element(word_element("fldChar")))?;
        run.set_attribute(element, W, "fldCharType", kind, Some("w"))?;
        if kind == "begin" { for (local, value) in flags { run.set_attribute(element, W, local, value, Some("w"))?; } }
        Ok(run)
    };
    let mut code = Document::from_element(word_element("r"));
    let element = code.insert_kind(code.root, 0, NodeKind::Element(word_element("instrText")))?;
    code.set_attribute(element, XML, "space", "preserve", Some("xml"))?;
    code.insert_kind(element, 0, NodeKind::Text(instruction.into()))?;
    let mut at = index;
    for run in [marker("begin")?, code, marker("separate")?] {
        attach(doc, parent, at, &run)?;
        at += 1;
    }
    for id in content {
        doc.move_node(id, parent, at)?;
        at += 1;
    }
    attach(doc, parent, at, &marker("end")?)?;
    Ok(())
}
/// Rewrite a simple field in the complex form, as Word does when it edits one, keeping its instruction and flags.
pub fn expand_field(doc: &mut Document, field: usize) -> Result<()> {
    let (parent, index) = doc.position(field)?;
    let parent = parent.ok_or_else(|| invalid("Field has no container"))?;
    let (instruction, flags) = {
        let e = doc.node(field)?.element().ok_or_else(|| invalid("Expected a field element"))?;
        let instruction = e.attribute(W, "instr").ok_or_else(|| invalid("Simple field has no instruction"))?.to_string();
        (instruction, ["dirty", "fldLock"].into_iter().filter_map(|local| e.attribute(W, local).map(|value| (local, value.to_string()))).collect::<Vec<_>>())
    };
    let content = doc.node(field)?.children.clone();
    complex_field(doc, parent, index, &instruction, &flags, content)?;
    doc.remove(field)
}
/// How a boundary at an offset relates to zero-width markers there: an insertion goes before a bookmark's or field's opening marker, a cut inside a field's result stays between its markers, and a whole-field cut takes the markers.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Cut { Insertion, Inside, Whole }
pub fn boundary(doc: &mut Document, paragraph_id: usize, offset: usize, cut: Cut) -> Result<usize> {
    let projected = paragraph(doc, paragraph_id, View::Current)?;
    let index_of = |element| projected.spans.iter().position(|s| s.element == Some(element));
    let fields = projected.fields.iter();
    // An offset at a field's start is before the field, not inside its zero-width markers, unless the range is its result.
    let placed = if cut == Cut::Inside {
        fields.clone().filter(|f| f.result.0 == offset).filter_map(|f| f.separate.and_then(index_of)).map(|i| i + 1).max()
            .or_else(|| fields.clone().filter(|f| f.result.1 == offset).filter_map(|f| f.close.and_then(index_of)).min())
    } else {
        fields.clone().filter(|f| f.start == offset).filter_map(|f| index_of(f.element)).min()
            .or_else(|| fields.clone().filter(|f| f.end == offset).filter_map(|f| f.close.and_then(index_of)).map(|i| i + 1).max())
    };
    if let Some(index) = placed { return Ok(index); }
    for (index, span) in projected.spans.iter().enumerate() {
        // An insertion at a bookmark's or comment's start goes before its marker, so the marker stays with its text.
        let opens = span.element.is_some_and(|id| matches!(name(doc, id), Some("bookmarkStart" | "commentRangeStart")));
        if span.start == offset && (offset < span.end || opens && cut == Cut::Insertion) { return Ok(index); }
        if span.start < offset && offset < span.end {
            let run =
                span.element.filter(|&id| name(doc, id) == Some("r") && !history(doc, id)).ok_or_else(|| unsupported("Boundary is inside protected XML"))?;
            return split_run(doc, run, offset - span.start);
        }
    }
    if offset == projected.len { return Ok(doc.node(paragraph_id)?.children.len()); }
    Err(unsupported("Cannot place a boundary inside opaque XML"))
}
#[derive(Clone, Copy, Debug)]
pub struct Selection { pub paragraph: usize, pub start: usize, pub end: usize, pub template: Option<usize>, pub anchor: bool, pub cut: Cut }
pub fn preflight(doc: &Document, paragraph_id: usize, projected: &Projection, start: usize, end: usize, anchor: bool, whole: bool) -> Result<Selection> {
    context(doc, paragraph_id)?;
    if !anchor && unsafe_content(doc, paragraph_id) { return Err(unsupported("Content controls, textboxes and moves are unsupported")); }
    for &Barrier { start: a, end: b, revision } in &projected.barriers {
        let blocked = if revision {
            if a == b { start < a && a < end } else if start == end { a < start && start < b } else { start < b && end > a }
        } else { start < b && end > a || start == end && a <= start && start < b || a == b && start <= a && a <= end };
        if blocked && !(anchor && !revision && start <= a && b <= end) {
            return Err(unsupported("Range touches a revision, hyperlink or opaque XML boundary"));
        }
    }
    // A range may lie inside a field's result or contain the whole field, but never cross its boundary.
    for field in &projected.fields {
        let inside = field.result.0 <= start && end <= field.result.1;
        let contains = start <= field.start && field.end <= end;
        if !(inside || contains || end <= field.start || start >= field.end) { return Err(unsupported("Range crosses a field boundary")); }
    }
    let mut ordinary = projected.spans.iter().filter(|s| s.element.is_some_and(|id| name(doc, id) == Some("r") && !history(doc, id)));
    let template = ordinary.clone().find(|s| s.start <= start && start < s.end || s.start >= start).or_else(|| ordinary.next_back()).and_then(|s| s.element);
    // A range inside a field's result is cut at the result, not before the field's markers, unless the caller takes the whole field.
    let within = !whole && start < end && projected.fields.iter().any(|f| f.result.0 <= start && end <= f.result.1);
    let cut = if start == end { Cut::Insertion } else if within { Cut::Inside } else { Cut::Whole };
    Ok(Selection { paragraph: paragraph_id, start, end, template, anchor, cut })
}
#[derive(Debug)]
pub struct Isolated { pub paragraph: usize, pub runs: Vec<usize>, pub index: usize, pub stop: usize }
pub fn isolate(doc: &mut Document, selection: Selection, extract_references: bool) -> Result<Isolated> {
    let Selection { paragraph: p, start, end, anchor, cut, .. } = selection;
    // Word rewrites a simple field in the complex form when editing it: a boundary inside one, or a replacement containing one, converts it first.
    let inside = |f: &Field, offset| f.start < offset && offset < f.end;
    let simple = paragraph(doc, p, View::Current)?.fields.into_iter()
        .filter(|f| name(doc, f.element) == Some("fldSimple") && (inside(f, start) || inside(f, end) || !anchor && start <= f.start && f.end <= end))
        .map(|f| f.element).collect::<Vec<_>>();
    for field in simple { expand_field(doc, field)?; }
    let index = boundary(doc, p, start, cut)?;
    let stop = if start == end { index } else { boundary(doc, p, end, cut)? };
    // Runs overlapping the range, plus the zero-width field markers cut into it by a whole-field boundary.
    let projected = paragraph(doc, p, View::Current)?;
    let mut runs = projected.spans.iter().enumerate().filter_map(|(i, s)| {
        s.element.filter(|&id| {
            name(doc, id) == Some("r") && (s.start < end && s.end > start || (index..stop).contains(&i) && doc.node(id).ok()
                            .is_some_and(|n| n.children.iter().any(|&c| matches!(name(doc, c), Some("fldChar" | "instrText" | "delInstrText")))))
        })
    }).collect::<Vec<_>>();
    if extract_references {
        runs.retain(|&r| {
            let kids = &doc.live(r).children;
            !(kids.iter().any(|&c| name(doc, c) == Some("commentReference")) && kids.iter().all(|&c| {
                matches!(name(doc, c), Some("rPr" | "commentReference")) || matches!(&doc.live(c).kind, NodeKind::Text(s) if s.trim().is_empty())
            }))
        });
        for &run in &runs {
            let references = doc.node(run)?.children.iter().copied().filter(|&id| name(doc, id) == Some("commentReference")).collect::<Vec<_>>();
            if references.is_empty() { continue; }
            let props = doc.node(run)?.children.iter().copied().filter(|&id| name(doc, id) == Some("rPr")).collect::<Vec<_>>();
            let snapshot = shell(doc, Some(run), &props)?;
            let marker_run = attach(doc, p, doc.position(run)?.1 + 1, &snapshot)?;
            for id in references { doc.move_node(id, marker_run, doc.node(marker_run)?.children.len())?; }
        }
    }
    Ok(Isolated { paragraph: p, runs, index, stop })
}
pub fn check_paragraph(doc: &Document, id: usize, boundaries: bool, history: bool) -> Result<()> {
    let Some(parent) = (name(doc, id) == Some("p")).then(|| doc.node(id).ok()?.parent).flatten() else {
        return Err(invalid("Expected a paragraph in a Word container"));
    };
    if !matches!(name(doc, parent), Some("body" | "hdr" | "ftr" | "tc" | "footnote" | "endnote" | "comment")) {
        return Err(unsupported("Paragraph edits require one ordinary immediate container"));
    }
    context(doc, parent)?;
    if let Some(properties) = unique_child(doc, id, "pPr")? {
        unique_child(doc, properties, "rPr")?;
        if doc.descendants(properties)?.any(|e| name(doc, e) == Some("sectPr")) { return Err(unsupported("Editing section-break paragraphs is unsupported")); }
        check_ppr_revisions(doc, properties, boundaries, history, "Paragraph edits cannot discard existing property/boundary revisions")?;
    }
    if marks(doc, id).len() > 1 { return Err(unsupported("Conflicting paragraph-boundary revisions are unsupported")); }
    Ok(())
}
pub fn split_at(doc: &mut Document, paragraph: usize, index: usize) -> Result<(usize, usize)> {
    let (parent, location) = doc.position(paragraph)?;
    let parent = parent.ok_or_else(|| invalid("Paragraph has no parent"))?;
    let properties = unique_child(doc, paragraph, "pPr")?;
    let prefix = doc.node(paragraph)?.children[..index].iter().copied().filter(|id| Some(*id) != properties).collect::<Vec<_>>();
    let snapshot = shell(doc, Some(paragraph), properties.as_slice())?;
    let left = attach(doc, parent, location, &snapshot)?;
    for local in ["paraId", "textId"] { doc.remove_attribute(left, W14, local)?; }
    for mark in marks(doc, left) { doc.remove(mark)?; }
    for id in prefix { doc.move_node(id, left, doc.node(left)?.children.len())?; }
    Ok((left, paragraph))
}
pub fn content_start(doc: &Document, paragraph: usize) -> Result<usize> {
    match unique_child(doc, paragraph, "pPr")? { Some(id) => Ok(doc.position(id)?.1 + 1), None => Ok(0) }
}
pub fn join(doc: &mut Document, first: usize, second: usize) -> Result<usize> {
    // PowerTools RP052: the final paragraph owns the surviving mark and properties.
    let mut index = content_start(doc, second)?;
    let properties = unique_child(doc, first, "pPr")?;
    for id in doc.node(first)?.children.clone() {
        if Some(id) == properties { continue; }
        doc.move_node(id, second, index)?;
        index += 1;
    }
    doc.remove(first)?;
    Ok(second)
}
pub fn split_paragraph(doc: &mut Document, id: usize, offset: usize) -> Result<(usize, usize)> {
    check_paragraph(doc, id, false, false)?;
    let projected = paragraph(doc, id, View::Current)?;
    if offset > projected.len { return Err(invalid("Range positions are outside the story")); }
    preflight(doc, id, &projected, offset, offset, false, false)?;
    let index = boundary(doc, id, offset, Cut::Insertion)?;
    split_at(doc, id, index)
}
pub fn join_paragraphs(doc: &mut Document, first: usize, second: usize) -> Result<usize> {
    check_paragraph(doc, first, false, false)?;
    check_paragraph(doc, second, false, false)?;
    if !adjacent(doc, first, second)? { return Err(unsupported("Only adjacent paragraphs in the same container can be joined")); }
    join(doc, first, second)
}
pub fn span_parts(doc: &Document, rows: &[Row], start: usize, end: usize) -> Result<Vec<Selection>> {
    let index = |offset| rows.iter().position(|row| row.position <= offset && offset <= row.position + row.projection.len);
    let first = index(start).ok_or_else(|| unsupported("Range touches an opaque paragraph boundary"))?;
    let last = index(end).ok_or_else(|| unsupported("Range touches an opaque paragraph boundary"))?;
    let mut result: Vec<Selection> = Vec::new();
    for (i, row) in rows[first..=last].iter().enumerate() {
        let id = row.paragraph.ok_or_else(|| unsupported("Range crosses opaque content"))?;
        // The terminal paragraph keeps its mark and properties through a join, so its existing revisions are tolerated.
        let terminal = first + i == last;
        check_paragraph(doc, id, terminal, terminal)?;
        if let Some(previous) = result.last() {
            if !adjacent(doc, previous.paragraph, id)? { return Err(unsupported("Range crosses a table/container boundary")); }
        }
        result.push(preflight(doc, id, &row.projection, start.saturating_sub(row.position), (end - row.position).min(row.projection.len), false, false)?);
    }
    Ok(result)
}
/// The selections a replacement of `start..end` cuts, one per paragraph.
pub fn prepare_parts(doc: &Document, root: usize, start: usize, end: usize, breaks: bool) -> Result<Vec<Selection>> {
    let rows = paragraphs(doc, root, View::Current)?;
    let length = rows.last().map(|r| r.position + r.projection.len).unwrap_or(0);
    if start > end || end > length { return Err(invalid("Range positions are outside the story")); }
    let single = rows.iter().find(|r| r.paragraph.is_some() && r.position <= start && end <= r.position + r.projection.len);
    if breaks || single.is_none() { return span_parts(doc, &rows, start, end); }
    let row = single.unwrap();
    Ok(vec![preflight(doc, row.paragraph.unwrap(), &row.projection, start - row.position, end - row.position, false, false)?])
}
pub struct Replacement { pub parts: Vec<Selection>, pub chunks: Vec<Vec<Document>> }
impl Replacement {
    pub fn is_multiline(&self) -> bool { self.parts.len() > 1 || self.chunks.len() > 1 }
    pub fn is_empty(&self) -> bool { !self.is_multiline() && self.parts[0].start == self.parts[0].end && self.chunks[0].is_empty() }
    pub fn from_text(doc: &Document, root: usize, start: usize, end: usize, text: &str) -> Result<Self> {
        if text.contains('\r') { return Err(invalid("Use \\n for paragraph boundaries")); }
        let parts = prepare_parts(doc, root, start, end, text.contains('\n'))?;
        let chunks = text.split('\n').map(|chunk| if chunk.is_empty() { Ok(Vec::new()) } else { run_text(doc, parts[0].template, chunk).map(|run| vec![run]) })
            .collect::<Result<_>>()?;
        Ok(Self { parts, chunks })
    }
}

#[pyclass(name = "NativeStory", module = "oxml._core", from_py_object)]
#[derive(Clone)]
pub struct Story { #[pyo3(get)] pub xml: Xml, #[pyo3(get, name = "element_id")] pub element: usize, pub view: View }
impl Story {
    pub fn new_native(xml: Xml, element: usize, view: View) -> Result<Self> {
        {
            let doc = xml.read()?;
            doc.node(element)?;
            if !name(&doc, element).is_some_and(|n| container(n) || n == "p") { return Err(invalid("Expected a Word story container or paragraph")); }
        }
        Ok(Self { xml, element, view })
    }
    pub fn text_native(&self) -> Result<String> { Ok(projected_text(&paragraphs(&*self.xml.read()?, self.element, self.view)?)) }
}
#[pymethods]
impl Story {
    #[new]
    #[pyo3(signature=(xml, element, view="current"))]
    fn new(xml: Xml, element: usize, view: &str) -> Result<Self> { Self::new_native(xml, element, View::parse(view)?) }
    #[getter]
    fn view(&self) -> &'static str { self.view.label() }
    #[getter]
    fn text(&self, py: Python<'_>) -> Result<String> { py.detach(|| self.text_native()) }
    pub fn element_text(&self, element_id: usize) -> Result<String> { Ok(paragraph(&*self.xml.read()?, element_id, self.view)?.text) }
    pub fn marker_range(&self, start_id: usize, end_id: usize) -> Result<Range> {
        let doc = self.xml.read()?;
        if !name(&doc, start_id).is_some_and(marker) || !name(&doc, end_id).is_some_and(marker) {
            return Err(invalid("Expected a zero-width Word marker in this story"));
        }
        let [Some(start), Some(end)] = paragraphs_seeking(&doc, self.element, self.view, [start_id, end_id])?.1 else {
            return Err(invalid("Marker is outside the projected story"));
        };
        if start > end { return Err(invalid("Range positions are outside the story")); }
        Ok(Range { story: self.clone(), start, end, revision: doc.revision() })
    }
    pub fn range(&self, start: usize, end: usize) -> Result<Range> {
        let doc = self.xml.read()?;
        let rows = paragraphs(&doc, self.element, self.view)?;
        let length = rows.last().map(|r| r.position + r.projection.len).unwrap_or(0);
        if start > end || end > length { return Err(invalid("Range positions are outside the story")); }
        Ok(Range { story: self.clone(), start, end, revision: doc.revision() })
    }
    #[pyo3(signature=(literal, start=0))]
    fn find(&self, py: Python<'_>, literal: &str, start: isize) -> Result<Option<Range>> {
        if literal.is_empty() { return Err(invalid("find requires a nonempty literal string")); }
        py.detach(|| {
            let (text, revision) = { let doc = self.xml.read()?; (projected_text(&paragraphs(&doc, self.element, self.view)?), doc.revision()) };
            let length = text.chars().count();
            let start = if start < 0 { length.saturating_sub(start.unsigned_abs()) } else { start as usize };
            if start > length { return Ok(None); }
            let byte = text.char_indices().nth(start).map(|(i, _)| i).unwrap_or(text.len());
            Ok(text[byte..].find(literal).map(|offset| {
                let start = start + text[byte..byte + offset].chars().count();
                Range { story: self.clone(), start, end: start + literal.chars().count(), revision }
            }))
        })
    }
    pub fn position(&self, marker_id: usize) -> Result<usize> {
        let doc = self.xml.read()?;
        if !name(&doc, marker_id).is_some_and(marker) { return Err(invalid("Expected a zero-width Word marker in this story")); }
        paragraphs_seeking(&doc, self.element, self.view, [marker_id])?.1[0].ok_or_else(|| invalid("Marker is outside the projected story"))
    }
    pub fn check_editable(&self) -> Result<()> { if self.view != View::Current { return Err(unsupported("Original text view is read-only")); } Ok(()) }
    pub fn contains(&self, xml: &Xml, id: usize) -> Result<()> {
        if !self.xml.same_state(xml) { return Err(invalid("Target is outside this story")); }
        let doc = self.xml.read()?;
        doc.node(self.element)?;
        inside(&doc, self.element, id)
    }
    pub fn visible_bookmarks(&self) -> Result<Vec<usize>> {
        let doc = self.xml.read()?;
        let ids = doc.descendants(self.element)?.filter(|&id| {
            name(&doc, id) == Some("bookmarkStart") && doc.ancestors(id).unwrap().all(|a| name(&doc, a).is_none_or(|local| self.view.includes(local)))
        }).collect();
        Ok(ids)
    }
}
#[pyclass(name = "NativeRange", module = "oxml._core", from_py_object)]
#[derive(Clone)]
pub struct Range { #[pyo3(get)] pub story: Story, #[pyo3(get)] pub start: usize, #[pyo3(get)] pub end: usize, pub revision: u64 }
impl Range {
    pub fn check(&self) -> Result<()> {
        let doc = self.story.xml.read()?;
        doc.node(self.story.element)?;
        if self.revision != doc.revision() { return Err(Error::Stale("Text range is stale; find or select it again".into())); }
        Ok(())
    }
    pub fn editable(&self) -> Result<()> { self.check()?; self.story.check_editable() }
    pub fn selection(&self, doc: &Document, anchor: bool) -> Result<Selection> {
        let rows = paragraphs(doc, self.story.element, self.story.view)?;
        let Some(row) = rows.iter().find(|r| r.position <= self.start && self.end <= r.position + r.projection.len) else {
            return Err(unsupported("Cross-paragraph replacement is unsupported"));
        };
        let id = row.paragraph.ok_or_else(|| unsupported("Range contains an opaque story structure"))?;
        preflight(doc, id, &row.projection, self.start - row.position, self.end - row.position, anchor, false)
    }
    pub fn replace_native(&self, text: &str) -> Result<Range> {
        self.editable()?;
        let (mut story, mut start) = (self.story.clone(), self.start);
        let plan = {
            let doc = self.story.xml.read()?;
            let plan = Replacement::from_text(&doc, self.story.element, self.start, self.end, text)?;
            let first = plan.parts[0].paragraph;
            if plan.is_multiline() && name(&doc, self.story.element) == Some("p") {
                story.element = doc.node(first)?.parent.ok_or_else(|| invalid("Paragraph has no parent"))?;
                start = paragraphs(&doc, story.element, View::Current)?.iter().find(|r| r.paragraph == Some(first)).unwrap().position + plan.parts[0].start;
            }
            plan
        };
        if plan.is_empty() { return Ok(self.clone()); }
        self.story.xml.edit(|doc| {
            let isolated = plan.parts.into_iter().map(|part| isolate(doc, part, true)).collect::<Result<Vec<_>>>()?;
            let mut paragraph = isolated[0].paragraph;
            for part in &isolated { for &run in &part.runs { doc.remove(run)?; } }
            let mut index = isolated[0].index;
            for (i, chunk) in plan.chunks.iter().enumerate() {
                for expression in chunk {
                    attach(doc, paragraph, index, expression)?;
                    index += 1;
                }
                if i + 1 < plan.chunks.len() {
                    (_, paragraph) = split_at(doc, paragraph, index)?;
                    index = content_start(doc, paragraph)?;
                }
            }
            for part in &isolated[1..] { paragraph = join(doc, paragraph, part.paragraph)?; }
            Ok(())
        })?;
        Ok(Range { revision: story.xml.revision(), story, start, end: start + text.chars().count() })
    }
}
#[pymethods]
impl Range {
    #[new]
    fn new(story: Story, start: usize, end: usize) -> Result<Self> { story.range(start, end) }
    #[getter]
    fn text(&self, py: Python<'_>) -> Result<String> { self.check()?; py.detach(|| self.story.text_native().map(|s| slice(&s, self.start, self.end))) }
    #[getter]
    fn paragraph_id(&self) -> Result<usize> {
        self.check()?;
        let doc = self.story.xml.read()?;
        let rows = paragraphs(&doc, self.story.element, self.story.view)?;
        let Some(row) = rows.iter().find(|r| r.position <= self.start && self.end <= r.position + r.projection.len) else {
            return Err(Error::Invalid("Range spans paragraphs".into()));
        };
        row.paragraph.ok_or_else(|| unsupported("Range contains an opaque story structure"))
    }
    fn replace(&self, py: Python<'_>, text: &str) -> Result<Self> { py.detach(|| self.replace_native(text)) }
    #[pyo3(signature=(root=None, anchor=false))]
    fn check_edit(&self, root: Option<usize>, anchor: bool) -> Result<()> {
        self.editable()?;
        let doc = self.story.xml.read()?;
        let selected = self.selection(&doc, anchor)?;
        if let Some(root) = root { inside(&doc, root, selected.paragraph)?; }
        Ok(())
    }
    #[pyo3(signature=(anchor=false))]
    fn isolate(&self, anchor: bool) -> Result<(usize, usize, usize, Vec<usize>)> {
        self.editable()?;
        let selected = self.selection(&*self.story.xml.read()?, anchor)?;
        let isolated = self.story.xml.edit(|doc| isolate(doc, selected, false))?;
        Ok((isolated.paragraph, isolated.index, isolated.stop, isolated.runs))
    }
}
#[pyfunction]
pub fn split(xml: &Xml, paragraph: usize, offset: usize) -> Result<(usize, usize)> { xml.edit(|doc| split_paragraph(doc, paragraph, offset)) }
#[pyfunction]
pub fn join_pair(xml: &Xml, first: usize, second: usize) -> Result<usize> { xml.edit(|doc| join_paragraphs(doc, first, second)) }
#[pyfunction]
pub fn check_context(xml: &Xml, id: usize) -> Result<()> { context(&*xml.read()?, id) }
