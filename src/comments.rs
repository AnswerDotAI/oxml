//! Comment bodies, anchors and modern reply metadata over the same native package.
use crate::{
    definitions::{children, part_xml}, error::{invalid, unique, unsupported, Error, Result}, package::{Package, PackageData},
    package_schema::{declared, story_parts}, revisions::timestamp, schema::namespace as ns, text::{self, Range, Story, View, W, W14},
    xml::{Document, Element, NodeKind, Xml}
};
use pyo3::prelude::*;
use std::collections::HashSet;

const PARTS: [&str; 4] = ["WordprocessingCommentsPart", "WordprocessingCommentsExPart", "WordprocessingCommentsIdsPart", "WordCommentsExtensiblePart"];
const COMMENTS: usize = 0;
const EXTENDED: usize = 1;
const IDS: usize = 2;
const EXTENSIBLE: usize = 3;
fn number(value: Option<&str>) -> Result<i64> { value.unwrap_or("").parse().map_err(|_| invalid("Invalid comment ID")) }
fn last(doc: &Document, id: usize) -> Option<usize> { doc.descendants(id).ok()?.filter(|&n| text::name(doc, n) == Some("p")).last() }
fn comment_key(doc: &Document, element: usize) -> String { last(doc, element).and_then(|p| doc.attribute(p, W14, "paraId")).unwrap_or("").to_uppercase() }
fn is_done(value: Option<&str>) -> bool { matches!(value, Some("1" | "true" | "on")) }
/// The comment that an anchor in a story marks, or `None` for any other node.
fn anchored(doc: &Document, id: usize) -> Option<i64> {
    if !matches!(text::name(doc, id), Some("commentRangeStart" | "commentRangeEnd" | "commentReference")) { return None; }
    number(doc.attribute(id, W, "id")).ok()
}
/// The first unused eight-digit hexadecimal ID.
fn next_id(values: &[String]) -> Result<String> {
    let used = values.iter().map(|v| i64::from_str_radix(v, 16).map_err(|_| invalid("Invalid comment linkage ID"))).collect::<Result<HashSet<_>>>()?;
    let value = (1..).find(|i| !used.contains(i)).unwrap();
    if value >= 0x80000000 { return Err(invalid("No available paragraph/durable ID")); }
    Ok(format!("{value:08X}"))
}
fn element(prefix: &str, local: &str, attributes: &[(&str, &str)]) -> Result<Document> {
    let uri = ns(prefix);
    let mut doc = Document::from_element(Element::new(uri, local, prefix));
    for &(local, value) in attributes { doc.set_attribute(doc.root, uri, local, value, Some(prefix))?; }
    Ok(doc)
}
fn paragraph_id(doc: &mut Document, id: usize, value: &str) -> Result<()> {
    let prefix = doc.set_attribute_ns(id, W14, "paraId", value, "w14")?;
    let mut ignorable = doc.attribute(id, ns("mc"), "Ignorable").unwrap_or("").split_whitespace().map(str::to_string).collect::<Vec<_>>();
    if !ignorable.contains(&prefix) {
        ignorable.push(prefix);
        doc.set_attribute_ns(id, ns("mc"), "Ignorable", &ignorable.join(" "), "mc")?;
    }
    Ok(())
}
/// A comment element whose last paragraph carries `para_id`.
fn comment_body(attributes: &[(&str, &str)], text: &str, para_id: Option<&str>) -> Result<Document> {
    let mut body = element("w", "comment", attributes)?;
    let mut paragraph = body.root;
    for (i, line) in text.split('\n').enumerate() {
        paragraph = body.add(Some(body.root), NodeKind::Element(text::word_element("p")))?;
        if i == 0 {
            let run = body.add(Some(paragraph), NodeKind::Element(text::word_element("r")))?;
            body.add(Some(run), NodeKind::Element(text::word_element("annotationRef")))?;
        }
        let run = text::run_text(&body, None, line)?;
        body.import(&run, run.root, Some(paragraph))?;
    }
    if let Some(id) = para_id { paragraph_id(&mut body, paragraph, id)?; }
    Ok(body)
}
/// How replies refer to a comment: the ID of its last paragraph, newly `assigned` if the paragraph has none yet.
struct Linkage { paragraph: usize, para_id: String, assigned: bool }
impl Linkage {
    fn write(&self, comment: &Comment) -> Result<()> {
        if !self.assigned { return Ok(()); }
        comment.xml.edit(|doc| paragraph_id(doc, self.paragraph, &self.para_id))
    }
}
/// The comments part and the modern parts that hold records about its comments.
struct Roots([Option<Xml>; 4]);
impl Roots {
    fn load(package: &mut PackageData) -> Result<Self> {
        let mut roots = Self([None, None, None, None]);
        for (root, name) in roots.0.iter_mut().zip(PARTS) { *root = declared(package, name, false)?.map(|(_, xml)| xml); }
        Ok(roots)
    }
    fn values(parts: &[Option<Xml>], uris: &[&str], locals: &[&str]) -> Result<Vec<String>> {
        let mut values = Vec::new();
        for xml in parts.iter().flatten() {
            let doc = xml.read()?;
            for id in doc.element_ids() {
                for a in &doc.element(id)?.attributes {
                    if uris.contains(&a.name.uri.as_str()) && locals.contains(&a.name.local.as_str()) { values.push(a.value.clone()); }
                }
            }
        }
        Ok(values)
    }
    fn para_ids(&self) -> Result<Vec<String>> { Self::values(&self.0, &[W14, ns("w15"), ns("w16cid")], &["paraId", "paraIdParent"]) }
    /// The one comment whose last paragraph has the uppercase ID `key`. Several can lack an ID, so an empty one finds none.
    fn comment(&self, key: &str) -> Result<Option<usize>> {
        let Some(xml) = self.0[COMMENTS].as_ref().filter(|_| !key.is_empty()) else { return Ok(None) };
        let doc = xml.read()?;
        let ids = children(&doc, doc.root, "comment")?;
        unique(ids.filter(|&id| comment_key(&doc, id) == key), "Ambiguous comment paragraph ID")
    }
    /// The one record in a modern part whose `key` attribute is `value`.
    fn record(&self, index: usize, prefix: &str, key: &str, value: &str) -> Result<Option<usize>> {
        let Some(xml) = self.0[index].as_ref().filter(|_| !value.is_empty()) else { return Ok(None) };
        let doc = xml.read()?;
        let ids = doc.element_children(doc.root)?;
        unique(ids.filter(|&id| doc.attribute(id, ns(prefix), key).is_some_and(|v| v.eq_ignore_ascii_case(value))), format!("Ambiguous {key}"))
    }
    /// The records about the comment `para_id`, checking that each modern part present has the one it should.
    fn records(&self, para_id: &str) -> Result<[Option<usize>; 4]> {
        let mapping = self.record(IDS, "w16cid", "paraId", para_id)?;
        let durable = match (&self.0[IDS], mapping) {
            (Some(xml), Some(id)) => xml.attribute(id, ns("w16cid"), "durableId")?.unwrap_or_default(),
            (Some(_), None) => return Err(invalid("Comment has no durable-ID mapping")), (None, _) => String::new()
        };
        self.record(IDS, "w16cid", "durableId", &durable)?;
        let extensible = self.record(EXTENSIBLE, "w16cex", "durableId", &durable)?;
        if self.0[EXTENSIBLE].is_some() && extensible.is_none() { return Err(invalid("Comment has no extensible metadata record")); }
        Ok([None, self.record(EXTENDED, "w15", "paraId", para_id)?, mapping, extensible])
    }
    /// Uppercase paragraph IDs of the direct replies to the comment `key`.
    fn replies(&self, key: &str) -> Result<Vec<String>> {
        let Some(xml) = self.0[EXTENDED].as_ref().filter(|_| !key.is_empty()) else { return Ok(Vec::new()) };
        let doc = xml.read()?;
        let replies = doc.element_children(doc.root)?.filter_map(|id| doc.live(id).element())
            .filter(|e| e.attribute(ns("w15"), "paraIdParent").is_some_and(|parent| parent.eq_ignore_ascii_case(key)))
            .map(|e| e.attribute(ns("w15"), "paraId").unwrap_or("").to_uppercase()).collect();
        Ok(replies)
    }
    fn append(&mut self, package: &Package, index: usize, record: &Document) -> Result<usize> {
        if self.0[index].is_none() { self.0[index] = part_xml(package, PARTS[index], true)?; }
        let xml = self.0[index].as_ref().unwrap();
        xml.attach_document(xml.root()?, record, None)
    }
    fn ext_attr(&self, record: Option<usize>, local: &str) -> Result<Option<String>> {
        record.map_or(Ok(None), |r| self.0[EXTENDED].as_ref().unwrap().attribute(r, ns("w15"), local))
    }
}
#[pyclass(name = "NativeComments", module = "oxml._core", from_py_object)]
#[derive(Clone)]
pub struct Comments { package: Package }
impl Comments {
    fn roots(&self) -> Result<Roots> { Roots::load(&mut *self.package.lock()?) }
    fn anchors(&self, ident: i64) -> Result<(Xml, usize, usize)> {
        let xml = self.package.main_xml()?;
        let nodes = {
            let doc = xml.read()?;
            let anchors = doc.element_ids().into_iter().filter(|&id| anchored(&doc, id) == Some(ident)).collect::<Vec<_>>();
            ["commentRangeStart", "commentRangeEnd", "commentReference"]
                .map(|local| anchors.iter().copied().filter(|&id| text::name(&doc, id) == Some(local)).collect::<Vec<_>>())
        };
        let [[start], [end], [_]] = nodes.each_ref().map(Vec::as_slice) else { return Err(unsupported("Reply needs one complete anchor in the main story")) };
        Ok((xml, *start, *end))
    }
    fn create(&self, text: &str, author: &str, initials: &str, date: Option<&str>, parent: Option<&Comment>) -> Result<Comment> {
        let stamp = timestamp(date)?;
        let mut roots = self.roots()?;
        if roots.0[EXTENSIBLE].is_some() && roots.0[IDS].is_none() { return Err(invalid("commentsExtensible is missing its commentsIds linkage")); }
        let mut ids = self.package.main_xml()?.read().map(|doc| doc.element_ids().into_iter().filter_map(|id| anchored(&doc, id)).collect::<HashSet<_>>())?;
        if let Some(xml) = &roots.0[COMMENTS] {
            let doc = xml.read()?;
            for id in children(&doc, doc.root, "comment")? { ids.insert(number(doc.attribute(id, W, "id"))?); }
        }
        let ident = (0..).find(|id| !ids.contains(id)).unwrap().to_string();
        let (parent, para_id) = if parent.is_some() || roots.0[EXTENDED..].iter().any(Option::is_some) {
            let mut used = roots.para_ids()?;
            let parent = parent.map(|comment| comment.linkage(&roots, &mut used).map(|link| (comment, link))).transpose()?;
            if let Some((_, link)) = parent.as_ref().filter(|(_, link)| !link.assigned) { roots.records(&link.para_id)?; }
            (parent, Some(next_id(&used)?))
        } else { (None, None) };
        // Validate caller strings and linkages in detached native structures before changing parts.
        let body = comment_body(&[("id", &ident), ("author", author), ("initials", initials), ("date", &stamp)], text, para_id.as_deref())?;
        let mut records = vec![(COMMENTS, body)];
        if let Some(para_id) = para_id.as_deref() {
            if parent.is_some() || roots.0[EXTENDED].is_some() {
                let mut attributes = vec![("paraId", para_id)];
                if let Some((_, link)) = &parent { attributes.push(("paraIdParent", &link.para_id)); }
                records.push((EXTENDED, element("w15", "commentEx", &attributes)?));
            }
            if roots.0[IDS].is_some() {
                let durable = next_id(&Roots::values(&roots.0[IDS..], &[ns("w16cid"), ns("w16cex")], &["durableId"])?)?;
                records.push((IDS, element("w16cid", "commentId", &[("paraId", para_id), ("durableId", &durable)])?));
                if roots.0[EXTENSIBLE].is_some() {
                    records.push((EXTENSIBLE, element("w16cex", "commentExtensible", &[("durableId", &durable), ("dateUtc", &stamp)])?));
                }
            }
        }
        if let Some((comment, link)) = parent { link.write(comment)?; }
        let added = records.iter().map(|(index, record)| roots.append(&self.package, *index, record)).collect::<Result<Vec<_>>>()?;
        Ok(Comment { comments: self.clone(), xml: roots.0[COMMENTS].clone().unwrap(), element: added[0] })
    }
}
#[pymethods]
impl Comments {
    #[new]
    pub fn new(package: Package) -> Self { Self { package } }
    pub fn items(&self) -> Result<Vec<Comment>> {
        let Some(xml) = part_xml(&self.package, PARTS[COMMENTS], false)? else { return Ok(Vec::new()) };
        let doc = xml.read()?;
        let ids = children(&doc, doc.root, "comment")?;
        Ok(ids.map(|element| Comment { comments: self.clone(), xml: xml.clone(), element }).collect())
    }
    pub fn get(&self, ident: i64) -> Result<Comment> {
        let Some(xml) = part_xml(&self.package, PARTS[COMMENTS], false)? else { return Err(Error::Missing(ident.to_string())); };
        let doc = xml.read()?;
        let mut found = None;
        for id in children(&doc, doc.root, "comment")? {
            if number(doc.attribute(id, W, "id"))? == ident && found.replace(id).is_some() { return Err(invalid("Ambiguous comment ID")); }
        }
        drop(doc);
        found.map(|element| Comment { comments: self.clone(), xml, element }).ok_or_else(|| Error::Missing(ident.to_string()))
    }
    #[pyo3(signature=(span,text,author,initials="",date=None))]
    pub fn add(&self, span: &Range, text: &str, author: &str, initials: &str, date: Option<&str>) -> Result<Comment> {
        span.editable()?;
        let main = self.package.main_xml()?;
        if !main.same_state(&span.story.xml) { return Err(invalid("Comment range must belong to this document main story")); }
        let selected = span.selection(&*main.read()?, false)?;
        let comment = self.create(text, author, initials, date, None)?;
        let ident = comment.id()?.to_string();
        let (start, end, reference) = anchors(&ident)?;
        main.edit(|doc| {
            let isolated = text::isolate(doc, selected, false)?;
            text::attach(doc, isolated.paragraph, isolated.index, &start)?;
            let end_index = isolated.runs.last().map(|&id| doc.position(id).map(|p| p.1 + 1)).transpose()?.unwrap_or(isolated.index + 1);
            text::attach(doc, isolated.paragraph, end_index, &end)?;
            text::attach(doc, isolated.paragraph, end_index + 1, &reference)?;
            Ok(())
        })?;
        Ok(comment)
    }
}
fn anchors(ident: &str) -> Result<(Document, Document, Document)> {
    let mut run = Document::from_element(text::word_element("r"));
    let reference = element("w", "commentReference", &[("id", ident)])?;
    run.import(&reference, reference.root, Some(run.root))?;
    Ok((element("w", "commentRangeStart", &[("id", ident)])?, element("w", "commentRangeEnd", &[("id", ident)])?, run))
}
#[pyclass(name = "NativeComment", module = "oxml._core", from_py_object)]
#[derive(Clone)]
pub struct Comment { comments: Comments, xml: Xml, element: usize }
impl Comment {
    /// Uppercase ID of the last paragraph, which modern parts use to refer to this comment. Empty without one.
    fn key(&self) -> Result<String> {
        let doc = self.xml.read()?;
        doc.node(self.element)?;
        Ok(comment_key(&doc, self.element))
    }
    /// The ID that modern records use for this comment, choosing one outside `used` when it has none.
    fn linkage(&self, roots: &Roots, used: &mut Vec<String>) -> Result<Linkage> {
        let paragraph = last(&*self.xml.read()?, self.element).ok_or_else(|| unsupported("Comment has no paragraph for modern linkage"))?;
        if let Some(para_id) = self.xml.attribute(paragraph, W14, "paraId")? {
            roots.comment(&para_id.to_uppercase())?;
            return Ok(Linkage { paragraph, para_id, assigned: false });
        }
        if roots.0[IDS].is_some() { return Err(invalid("Comment has incomplete paragraph/durable-ID linkage")); }
        let para_id = next_id(used)?;
        used.push(para_id.clone());
        Ok(Linkage { paragraph, para_id, assigned: true })
    }
    /// This comment's record of its parent and resolution.
    fn extended(&self, roots: &Roots) -> Result<Option<usize>> {
        let key = self.key()?;
        roots.comment(&key)?;
        roots.record(EXTENDED, "w15", "paraId", &key)
    }
}
#[pymethods]
impl Comment {
    #[getter]
    pub fn xml(&self) -> Xml { self.xml.clone() }
    #[getter]
    pub fn element_id(&self) -> usize { self.element }
    #[getter]
    pub fn id(&self) -> Result<i64> { number(self.xml.attribute(self.element, W, "id")?.as_deref()) }
    #[getter]
    pub fn author(&self) -> Result<Option<String>> { self.xml.attribute(self.element, W, "author") }
    #[getter]
    pub fn text(&self) -> Result<String> { Story::new_native(self.xml.clone(), self.element, View::Current)?.text_native() }
    #[getter]
    pub fn range(&self) -> Result<Range> {
        let (xml, start, end) = self.comments.anchors(self.id()?)?;
        let root = xml.root()?;
        Story::new_native(xml, root, View::Current)?.marker_range(start, end)
    }
    #[getter]
    pub fn parent(&self) -> Result<Option<Comment>> {
        let roots = self.comments.roots()?;
        let Some(key) = roots.ext_attr(self.extended(&roots)?, "paraIdParent")? else { return Ok(None) };
        let element = roots.comment(&key.to_uppercase())?.ok_or_else(|| invalid("Comment parent paragraph does not exist"))?;
        Ok(Some(Comment { comments: self.comments.clone(), xml: self.xml.clone(), element }))
    }
    #[getter]
    pub fn replies(&self) -> Result<Vec<Comment>> {
        let keys = self.comments.roots()?.replies(&self.key()?)?;
        if keys.is_empty() { return Ok(Vec::new()); }
        let doc = self.xml.read()?;
        let ids = children(&doc, doc.root, "comment")?;
        Ok(ids.filter(|&id| keys.contains(&comment_key(&doc, id))).map(|element| Comment { comments: self.comments.clone(), xml: self.xml.clone(), element })
            .collect())
    }
    #[getter]
    pub fn resolved(&self) -> Result<bool> { let roots = self.comments.roots()?; Ok(is_done(roots.ext_attr(self.extended(&roots)?, "done")?.as_deref())) }
    #[pyo3(signature=(value=true))]
    pub fn resolve(&self, value: bool) -> Result<()> {
        let mut roots = self.comments.roots()?;
        let existing = self.extended(&roots)?;
        if value == is_done(roots.ext_attr(existing, "done")?.as_deref()) { return Ok(()); }
        let record = if let Some(record) = existing { record } else {
            let link = self.linkage(&roots, &mut roots.para_ids()?)?;
            link.write(self)?;
            roots.append(&self.comments.package, EXTENDED, &element("w15", "commentEx", &[("paraId", &link.para_id)])?)?
        };
        roots.0[EXTENDED].as_ref().unwrap().edit(|doc| doc.set_attribute_ns(record, ns("w15"), "done", if value { "1" } else { "0" }, "w15").map(|_| ()))
    }
    #[pyo3(signature=(text,author,initials="",date=None))]
    pub fn reply(&self, text: &str, author: &str, initials: &str, date: Option<&str>) -> Result<Comment> {
        let (main, start, end) = self.comments.anchors(self.id()?)?;
        let reply = self.comments.create(text, author, initials, date, Some(self))?;
        let (begin, finish, reference) = anchors(&reply.id()?.to_string())?;
        main.edit(|doc| {
            let (parent, index) = doc.position(start)?;
            text::attach(doc, parent.unwrap(), index + 1, &begin)?;
            let (parent, index) = doc.position(end)?;
            text::attach(doc, parent.unwrap(), index, &finish)?;
            text::attach(doc, parent.unwrap(), index + 1, &reference)?;
            Ok(())
        })?;
        Ok(reply)
    }
    pub fn delete(&self) -> Result<usize> {
        let roots = self.comments.roots()?;
        let mut deleted = HashSet::new();
        let mut records = [vec![self.element], Vec::new(), Vec::new(), Vec::new()];
        let mut cursor = 0;
        while let Some(&element) = records[COMMENTS].get(cursor) {
            cursor += 1;
            let (id, key) = { let doc = self.xml.read()?; (number(doc.element(element)?.attribute(W, "id"))?, comment_key(&doc, element)) };
            if !deleted.insert(id) { return Err(invalid("Cyclic or duplicate comment reply linkage")); }
            roots.comment(&key)?;
            for child in roots.replies(&key)? { records[COMMENTS].push(roots.comment(&child)?.ok_or_else(|| invalid("Reply metadata has no comment body"))?); }
            for (records, record) in records.iter_mut().zip(roots.records(&key)?) { records.extend(record); }
        }
        let selected_anchor = |doc: &Document, id: usize| anchored(doc, id).is_some_and(|id| deleted.contains(&id));
        let main = self.comments.package.main_xml()?;
        {
            let mut package = self.comments.package.lock()?;
            for xml in story_parts(&mut package)? {
                if xml.same_state(&main) { continue; }
                let doc = xml.read()?;
                if doc.descendants(doc.root)?.any(|id| selected_anchor(&doc, id)) {
                    return Err(unsupported("Comment anchors outside the main part are unsupported"));
                }
            }
        }
        main.edit(|doc| {
            for id in doc.element_ids().into_iter().filter(|&id| selected_anchor(doc, id)).collect::<Vec<_>>() {
                let run = doc.node(id)?.parent.filter(|&p| text::name(doc, p) == Some("r"));
                if let Some(run) = run.filter(|&r| !doc.node(r).unwrap().children.iter().any(|&c| c != id && text::name(doc, c) != Some("rPr"))) {
                    doc.remove(run)?;
                } else { doc.remove(id)?; }
            }
            Ok(())
        })?;
        for (xml, ids) in roots.0.iter().zip(records) { if let Some(xml) = xml { xml.edit(|doc| ids.into_iter().try_for_each(|id| doc.remove(id)))?; } }
        Ok(deleted.len())
    }
    pub fn delete_thread(&self) -> Result<usize> {
        let mut comment = self.clone();
        let mut seen = HashSet::new();
        loop {
            if !seen.insert(comment.id()?) { return Err(invalid("Cyclic comment reply linkage")); }
            match comment.parent()? { Some(parent) => comment = parent, None => return comment.delete() }
        }
    }
}
