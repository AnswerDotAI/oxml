//! Conservative body comparison using the same native revision operations as explicit edits.
use crate::{
    error::{unsupported, Error, Result}, package::{self, Package}, revisions::{self, Metadata}, schema::MC, text::{self, View, R, W, W14, XML},
    xml::{Attribute, Document, NodeKind}
};
use pyo3::prelude::*;
use similar::{capture_diff_slices, Algorithm, DiffTag};
use std::{collections::{BTreeMap, HashMap, HashSet}, hash::Hash, ops::Range};
use text::Row;
use unicode_segmentation::UnicodeSegmentation;
type Attributes = Vec<(String, String, String)>;
#[derive(PartialEq, Eq)]
enum Key { Element((String, String), Attributes, Vec<(String, String)>, Vec<Key>), Text(String), Comment(String), Pi(String, String) }
fn attrs(doc: &Document, id: usize, bookkeeping: bool, links: Option<&HashMap<String, String>>) -> Result<Attributes> {
    let e = doc.element(id)?;
    // A hyperlink's relationship id stands for its target, so links compare by where they point.
    let target = |a: &Attribute| links.filter(|_| e.name.expanded() == (W, "hyperlink") && a.name.expanded() == (R, "id")).and_then(|l| l.get(&a.value));
    let mut result = e.attributes.iter().filter(|a| {
        !bookkeeping || !(a.name.uri == W && a.name.local.starts_with("rsid") || a.name.uri == W14 && matches!(a.name.local.as_str(), "paraId" | "textId"))
    }).map(|a| (a.name.uri.clone(), a.name.local.clone(), target(a).unwrap_or(&a.value).clone())).collect::<Vec<_>>();
    result.sort();
    Ok(result)
}
fn key(doc: &Document, id: usize, omit: &[&str], bookkeeping: bool, links: Option<&HashMap<String, String>>) -> Result<Key> {
    fn build(doc: &Document, id: usize, omit: &[&str], bookkeeping: bool, preserve: bool, links: Option<&HashMap<String, String>>) -> Result<Key> {
        let node = doc.node(id)?;
        let Some(e) = node.element() else {
            return Ok(match &node.kind {
                NodeKind::Text(s) => Key::Text(s.clone()), NodeKind::Comment(s) => Key::Comment(s.clone()),
                NodeKind::Pi { target, value } => Key::Pi(target.clone(), value.clone()), _ => unreachable!()
            });
        };
        let preserve = e.attribute(XML, "space").map_or(preserve, |space| space == "preserve");
        let has_elements = node.children.iter().any(|&id| doc.live(id).element().is_some());
        let mut children = Vec::new();
        for &id in &node.children {
            let child = doc.node(id)?;
            if child.element().is_some() {
                if text::name(doc, id).is_some_and(|name| omit.contains(&name)) { continue; }
            } else if matches!(&child.kind, NodeKind::Text(s) if s.trim().is_empty()) && has_elements && !preserve && e.name.uri == W { continue; }
            children.push(build(doc, id, &[], bookkeeping, preserve, links)?);
        }
        let attrs = attrs(doc, id, bookkeeping, links)?;
        let used = |p: &str| {
            !p.is_empty() && attrs.iter().any(|(u, l, v)| {
                let bare = u == MC && matches!(l.as_str(), "Ignorable" | "MustUnderstand")
                    || u.is_empty() && l == "Requires" && e.name.expanded() == (MC, "Choice");
                v.split_whitespace().any(|t| bare && t == p || t.split_once(':').is_some_and(|(pre, _)| pre == p))
            })
        };
        let mut ns: Vec<_> = e.namespaces.iter().filter(|(p, u)| !u.is_empty() && used(p)).cloned().collect();
        ns.sort();
        Ok(Key::Element((e.name.uri.clone(), e.name.local.clone()), attrs, ns, children))
    }
    let preserve = std::iter::successors(doc.node(id)?.parent, |&p| doc.node(p).ok()?.parent).find_map(|p| doc.live(p).element()?.attribute(XML, "space"))
        .is_some_and(|space| space == "preserve");
    build(doc, id, omit, bookkeeping, preserve, links)
}
fn props(doc: &Document, id: usize, name: &str, omit: &[&str]) -> Result<Key> {
    match text::child(doc, id, name) {
        Some(id) => key(doc, id, omit, false, None), None => Ok(Key::Element((W.into(), name.into()), Vec::new(), Vec::new(), Vec::new()))
    }
}
#[derive(PartialEq, Eq)]
enum Payload { Xml(Key), Bytes(Vec<u8>) }
type Relationships = Vec<(String, String, String, String)>;
#[derive(PartialEq, Eq)]
struct Dependencies { parts: BTreeMap<String, (String, Payload)>, relationships: BTreeMap<String, Relationships> }
fn dependencies(package: &Package) -> Result<(Dependencies, HashMap<String, String>)> {
    let mut package = package.lock()?;
    let main = package.main_part().to_string();
    let mut result = Dependencies { parts: BTreeMap::new(), relationships: BTreeMap::new() };
    let mut links = HashMap::new();
    let mut names = vec!["/".to_owned()];
    names.extend(package.part_names().into_iter().filter(|name| !package::is_metadata(name)));
    for uri in names {
        if uri != "/" {
            let content_type = package.content_type(&uri)?;
            if matches!(
                content_type.as_str(),
                "application/vnd.openxmlformats-package.core-properties+xml" | "application/vnd.openxmlformats-officedocument.extended-properties+xml"
            ) { continue; }
            if uri != main {
                let payload = if content_type.ends_with("xml") {
                    let tree = package.load_xml(&uri)?;
                    let doc = tree.read()?;
                    Payload::Xml(key(&doc, doc.root, if text::name(&doc, doc.root) == Some("settings") { &["rsids"] } else { &[] }, false, None)?)
                } else { Payload::Bytes(package.data(&uri)?) };
                result.parts.insert(uri.clone(), (content_type, payload));
            }
        }
        let mut relationships = Vec::new();
        for rel in package.relationships(&uri)? {
            let kind = package::canonical_relationship_kind(&rel.kind);
            if uri == main && kind == text::HYPERLINK { links.insert(rel.id, rel.target); continue; }
            if uri == "/" && matches!(
                kind.as_ref(), "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties"
                    | "http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties"
            ) { continue; }
            let target = if rel.mode == "External" { rel.target } else { package.relationship_target(&uri, &rel.target)? };
            relationships.push((if uri == "/" { String::new() } else { rel.id }, kind.into_owned(), target, rel.mode));
        }
        relationships.sort();
        result.relationships.insert(uri, relationships);
    }
    Ok((result, links))
}
struct Opcode { equal: bool, old: Range<usize>, new: Range<usize> }
fn myers_diff<T: Eq + Hash>(old: &[T], new: &[T]) -> Vec<Opcode> {
    capture_diff_slices(Algorithm::Myers, old, new).into_iter().map(|op| Opcode { equal: op.tag() == DiffTag::Equal, old: op.old_range(), new: op.new_range() })
        .collect()
}
/// Map Unicode word-diff ranges to the character positions used by native text operations.
fn opcodes(before: &str, after: &str) -> Vec<Opcode> {
    let (old_words, new_words): (Vec<&str>, Vec<&str>) = (before.split_word_bounds().collect(), after.split_word_bounds().collect());
    let (mut a, mut c) = (0, 0);
    myers_diff(&old_words, &new_words).into_iter().map(|op| {
        let b = a + old_words[op.old].iter().map(|w| w.chars().count()).sum::<usize>();
        let d = c + new_words[op.new].iter().map(|w| w.chars().count()).sum::<usize>();
        let result = Opcode { equal: op.equal, old: a..b, new: c..d };
        (a, c) = (b, d);
        result
    }).collect()
}
fn properties_document(doc: &Document, parent: usize, name: &str, omit: &[&str]) -> Result<Document> {
    let Some(id) = text::child(doc, parent, name) else { return Ok(Document::from_element(text::word_element(name))); };
    let children = doc.node(id)?.children.iter().copied().filter(|&id| !text::name(doc, id).is_some_and(|name| omit.contains(&name))).collect::<Vec<_>>();
    text::shell(doc, Some(id), &children)
}
/// Set a new paragraph's base properties outright, keeping its mark and section properties.
fn replace_properties(doc: &mut Document, paragraph: usize, properties: &Document) -> Result<()> {
    let old = text::unique_child(doc, paragraph, "pPr")?;
    let index = old.map(|id| doc.position(id).map(|(_, i)| i)).transpose()?.unwrap_or(0);
    let current = doc.import_at(properties, properties.root, paragraph, index)?;
    if let Some(old) = old {
        revisions::move_ppr_tails(doc, old, current)?;
        doc.remove(old)?;
    }
    Ok(())
}
/// Aligned paragraph runs of both documents, with the story position where the old run starts and whether another paragraph follows.
struct Region { old: Vec<usize>, new: Vec<usize>, position: usize, trailing: bool }
/// The revised document, and each side's hyperlink targets by relationship id.
struct Cx<'a> { revised: &'a Document, links: [HashMap<String, String>; 2] }
/// Rewrite every hyperlink under `root` as a HYPERLINK field, so links compare and track like fields.
fn expand_links(doc: &mut Document, root: usize, links: &HashMap<String, String>) -> Result<()> {
    let hyperlinks: Vec<_> = doc.descendants(root)?.filter(|&id| text::name(doc, id) == Some("hyperlink")).collect();
    for id in hyperlinks {
        let (parent, index) = doc.position(id)?;
        let parent = parent.ok_or_else(|| Error::Invalid("Hyperlink has no container".into()))?;
        let e = doc.element(id)?;
        if e.attributes.iter().any(|a| a.name.uri == W && matches!(a.name.local.as_str(), "tgtFrame" | "docLocation")) {
            return Err(unsupported("Hyperlinks with target frames or document locations are unsupported"));
        }
        let url = e.attribute(R, "id").map(|rid| links.get(rid).ok_or_else(|| Error::Invalid("Hyperlink relationship is missing".into()))).transpose()?;
        let target = match (url, e.attribute(W, "anchor")) {
            (Some(u), Some(a)) => format!("\"{u}\" \\l \"{a}\""), (Some(u), None) => format!("\"{u}\""), (None, Some(a)) => format!("\\l \"{a}\""),
            (None, None) => return Err(Error::Invalid("Hyperlink has no target".into()))
        };
        let instruction = match e.attribute(W, "tooltip") {
            Some(tip) => format!(" HYPERLINK {target} \\o \"{tip}\" "), None => format!(" HYPERLINK {target} ")
        };
        let content = doc.node(id)?.children.clone();
        text::complex_field(doc, parent, index, &instruction, &[], content)?;
        doc.remove(id)?;
    }
    Ok(())
}
/// The region paragraph holding new-text offsets `start..end`, with the offsets made local to it.
fn locate(lengths: &[usize], start: usize, end: usize) -> Result<(usize, usize, usize)> {
    let mut base = 0;
    for (index, &len) in lengths.iter().enumerate() {
        if start >= base && end <= base + len { return Ok((index, start - base, end - base)); }
        base += len + 1;
    }
    Err(Error::Invalid("Inserted text is outside the revised region".into()))
}
/// Project consecutive paragraphs, checking for opaque barriers and separating them with `\n` (plus a trailing `\n` when followed by another paragraph).
fn project_region<'a>(paragraphs: impl ExactSizeIterator<Item = (&'a Document, usize)>, trailing: bool) -> Result<(String, Vec<usize>)> {
    let (count, mut text, mut lengths) = (paragraphs.len(), String::new(), Vec::new());
    for (i, (doc, id)) in paragraphs.enumerate() {
        let projected = text::paragraph(doc, id, View::Current)?;
        if projected.barriers.iter().any(|b| !b.revision && b.start < b.end) {
            return Err(unsupported("Changed paragraphs with drawings or other opaque content are unsupported"));
        }
        text.push_str(&projected.text);
        lengths.push(projected.len);
        if i + 1 < count || trailing { text.push('\n'); }
    }
    Ok((text, lengths))
}
fn attribute(doc: &Document, id: usize, local: &str) -> String {
    doc.node(id).ok().and_then(|n| n.element()?.attribute(W, local).map(str::to_string)).unwrap_or_default()
}
fn bookmark_marker(doc: &Document, id: usize) -> bool { matches!(text::name(doc, id), Some("bookmarkStart" | "bookmarkEnd")) }

fn bookmark_pairs(doc: &Document, nodes: &[usize]) -> Vec<[usize; 2]> {
    let mut starts = HashMap::new();
    let mut pairs = Vec::new();
    for &id in nodes {
        if !bookmark_marker(doc, id) { continue; }
        let Ok(number) = attribute(doc, id, "id").parse::<i64>() else { continue };
        if text::name(doc, id) == Some("bookmarkStart") { starts.insert(number, id); }
        else if let Some(start) = starts.remove(&number) { pairs.push([start, id]); }
    }
    pairs
}
/// The content of a scratch paragraph's range, cut at its offsets, as standalone nodes ready to insert, with the bookmarks it wholly encloses.
fn cut(source: &mut Document, start: usize, end: usize, whole: bool) -> Result<Vec<Document>> {
    let projected = text::paragraph(source, source.root, View::Current)?;
    let selection = text::preflight(source, source.root, &projected, start, end, false, whole)?;
    let isolated = text::isolate(source, selection, false)?;
    let children = &source.node(source.root)?.children;
    let (mut index, mut stop) = (isolated.index, isolated.stop);
    while index > 0 && text::name(source, children[index - 1]) == Some("bookmarkStart") { index -= 1; }
    while stop < children.len() && text::name(source, children[stop]) == Some("bookmarkEnd") { stop += 1; }
    // A bookmark lying wholly within the range travels with the copy; one straddling it stays with the old text.
    let nodes = &children[index..stop];
    let keep: HashSet<_> = bookmark_pairs(source, nodes).into_iter().flatten().collect();
    nodes.iter().filter(|&&id| !bookmark_marker(source, id) || keep.contains(&id)).map(|&id| source.subtree(id)).collect()
}
fn region_diff(doc: &mut Document, scope: usize, region: &Region, cx: &Cx, metadata: &mut Metadata) -> Result<()> {
    for &id in &region.old { expand_links(doc, id, &cx.links[0])?; }
    let mut scratches = region.new.iter().map(|&id| {
        let mut copy = cx.revised.subtree(id)?;
        let root = copy.root;
        expand_links(&mut copy, root, &cx.links[1])?;
        Ok(copy)
    }).collect::<Result<Vec<_>>>()?;
    let (before, _) = project_region(region.old.iter().map(|&id| (&*doc, id)), region.trailing)?;
    let (after, lengths) = project_region(scratches.iter().map(|s| (s, s.root)), region.trailing)?;
    let chars = after.chars().collect::<Vec<_>>();
    for op in opcodes(&before, &after).iter().rev().filter(|op| !op.equal) {
        let replacement = chars[op.new.clone()].iter().collect::<String>();
        let (mut chunks, mut start) = (Vec::new(), op.new.start);
        for piece in replacement.split('\n') {
            let len = piece.chars().count();
            chunks.push(if len == 0 { Vec::new() } else {
                let (index, local_start, local_end) = locate(&lengths, start, start + len)?;
                cut(&mut scratches[index], local_start, local_end, false)?
            });
            start += len + 1;
        }
        let (parts, multiline) = text::prepare_parts(doc, scope, region.position + op.old.start, region.position + op.old.end, replacement.contains('\n'))?;
        revisions::apply_replacement(doc, scope, parts, chunks, multiline, metadata)?;
    }
    pair_properties(doc, scope, region, &mut scratches, chars.len(), metadata)
}
/// Result paragraphs of a story range as `(position, paragraph)`, grouped: paragraphs joined by a deleted mark share one revised paragraph.
fn groups(doc: &Document, scope: usize, start: usize, end: usize, trailing: bool) -> Result<Vec<Vec<(usize, usize)>>> {
    let (mut result, mut group_end): (Vec<Vec<(usize, usize)>>, Option<usize>) = (Vec::new(), None);
    for row in text::paragraphs(doc, scope, View::Current)? {
        let Some(paragraph) = row.paragraph else { continue; };
        if row.position < start || row.position + row.projection.len > end || trailing && row.position == end { continue; }
        match result.last_mut() {
            Some(group) if group_end == Some(row.position) => group.push((row.position, paragraph)), _ => result.push(vec![(row.position, paragraph)])
        }
        group_end = Some(row.position + row.projection.len);
    }
    Ok(result)
}
/// A retained paragraph records a property history; an inserted one takes the revised properties outright, as Word writes them.
fn paragraph_properties(doc: &mut Document, scope: usize, last: usize, revised: &Document, metadata: &mut Metadata) -> Result<()> {
    let right = revised.root;
    let inserted = text::marks(doc, last).iter().any(|&mark| text::name(doc, mark) == Some("ins"));
    if !inserted {
        if attrs(doc, last, true, None)? != attrs(revised, right, true, None)? { return Err(unsupported("Changed paragraph attributes are unsupported")); }
        for name in ["rPr", "sectPr"] {
            let old = text::child(doc, last, "pPr").and_then(|id| text::child(doc, id, name));
            let new = text::child(revised, right, "pPr").and_then(|id| text::child(revised, id, name));
            if old.map(|id| key(doc, id, &[], false, None)).transpose()? != new.map(|id| key(revised, id, &[], false, None)).transpose()? {
                return Err(unsupported("Paragraph-mark and section property differences are unsupported"));
            }
        }
    }
    let omit = ["rPr", "sectPr"];
    if props(doc, last, "pPr", &omit)? != props(revised, right, "pPr", &omit)? {
        let properties = properties_document(revised, right, "pPr", &omit)?;
        if inserted { replace_properties(doc, last, &properties)?; } else { revisions::format(doc, scope, last, &properties, metadata)?; }
    }
    Ok(())
}
/// Pair the group's fields with the revised paragraph's by position; a changed instruction replaces the whole field.
fn field_instructions(doc: &mut Document, scope: usize, group: &[(usize, usize)], revised: &mut Document, metadata: &mut Metadata) -> Result<()> {
    let mut fields = Vec::new();
    for &(position, paragraph) in group {
        let offset = position - group[0].0;
        fields.extend(text::paragraph(doc, paragraph, View::Current)?.fields.into_iter().map(|f| (f, paragraph, offset)));
    }
    let expected = text::paragraph(revised, revised.root, View::Current)?.fields;
    if fields.len() != expected.len() || fields.iter().zip(&expected).any(|((f, _, offset), e)| (f.start + offset, f.end + offset) != (e.start, e.end)) {
        return Err(unsupported("Changed fields are unsupported"));
    }
    let mut replaced: Vec<(usize, usize)> = Vec::new();
    for ((field, paragraph, _), new) in fields.iter().zip(&expected) {
        if field.instruction == new.instruction || replaced.iter().any(|&(s, e)| s <= new.start && new.end <= e) { continue; }
        let projected = text::paragraph(doc, *paragraph, View::Current)?;
        let part = text::preflight(doc, *paragraph, &projected, field.start, field.end, false, true)?;
        let chunk = cut(revised, new.start, new.end, true)?;
        revisions::apply_replacement(doc, scope, vec![part], vec![chunk], false, metadata)?;
        replaced.push((new.start, new.end));
    }
    Ok(())
}
/// Retained runs whose properties differ from the revised run at the same offsets, as `(paragraph, start, end, properties)`.
fn run_formatting(doc: &Document, group: &[(usize, usize)], revised: &Document) -> Result<Vec<(usize, usize, usize, Document)>> {
    let new_runs = text::paragraph(revised, revised.root, View::Current)?.spans.into_iter()
        .filter_map(|s| s.element.filter(|&id| text::name(revised, id) == Some("r") && s.start < s.end).map(|id| (s.start, s.end, id))).collect::<Vec<_>>();
    let mut result = Vec::new();
    for &(position, paragraph) in group {
        let offset = position - group[0].0;
        for span in text::paragraph(doc, paragraph, View::Current)?.spans {
            let Some(run) = span.element.filter(|&id| text::name(doc, id) == Some("r") && !text::history(doc, id) && span.start < span.end) else { continue; };
            for &(start, end, new) in &new_runs {
                let (low, high) = ((span.start + offset).max(start), (span.end + offset).min(end));
                if low >= high { continue; }
                if attrs(doc, run, true, None)? != attrs(revised, new, true, None)? {
                    return Err(unsupported("Changed attributes on retained runs are unsupported"));
                }
                if props(doc, run, "rPr", &[])? != props(revised, new, "rPr", &[])? {
                    result.push((paragraph, low - offset, high - offset, properties_document(revised, new, "rPr", &[])?));
                }
            }
        }
    }
    Ok(result)
}
/// Compare paragraph and run properties, and field instructions, between the result's current-view paragraphs and the revised paragraphs they now equal in text.
fn pair_properties(doc: &mut Document, scope: usize, region: &Region, scratches: &mut [Document], len: usize, metadata: &mut Metadata) -> Result<()> {
    if region.new.is_empty() { return Ok(()); }
    let groups = groups(doc, scope, region.position, region.position + len, region.trailing)?;
    if groups.len() != region.new.len() { return Err(Error::Invalid("Comparison produced an unexpected paragraph count".into())); }
    for (group, revised) in groups.iter().zip(scratches.iter_mut()) {
        paragraph_properties(doc, scope, group.last().unwrap().1, revised, metadata)?;
        field_instructions(doc, scope, group, revised, metadata)?;
        for (paragraph, start, end, properties) in run_formatting(doc, group, revised)? {
            let projected = text::paragraph(doc, paragraph, View::Current)?;
            let selection = text::preflight(doc, paragraph, &projected, start, end, false, false)?;
            for run in text::isolate(doc, selection, false)?.runs { revisions::format(doc, scope, run, &properties, metadata)?; }
        }
    }
    Ok(())
}
/// Keep both bookmark locations under distinct IDs. Original markers become deletions, so resolving the revisions selects the right location without losing the information needed for rejection.
fn settle_bookmarks(doc: &mut Document, scope: usize, metadata: &mut Metadata) -> Result<()> {
    let inserted = |id| std::iter::successors(Some(id), |&id| doc.node(id).ok()?.parent).any(|id| text::name(doc, id) == Some("ins"));
    let (inside, outside): (Vec<_>, Vec<_>) = doc.descendants(scope)?.filter(|&id| bookmark_marker(doc, id)).partition(|&id| inserted(id));
    let mut moved = HashSet::new();
    for pair in bookmark_pairs(doc, &inside) {
        moved.insert(attribute(doc, pair[0], "name"));
        let fresh = metadata.fresh().to_string();
        for id in pair { doc.set_attribute(id, W, "id", &fresh, None)?; }
    }
    if moved.is_empty() { return Ok(()); }
    for pair in bookmark_pairs(doc, &outside) {
        if !moved.contains(&attribute(doc, pair[0], "name")) { continue; }
        for id in pair {
            let (parent, index) = doc.position(id)?;
            let parent = parent.unwrap();
            if text::name(doc, parent) == Some("del") { continue; }
            if text::name(doc, parent) != Some("p") { return Err(unsupported("Moved bookmark markers in unsupported containers")); }
            let deletion = metadata.element("del", None)?;
            let wrapper = text::attach(doc, parent, index, &deletion)?;
            doc.move_node(id, wrapper, 0)?;
        }
    }
    Ok(())
}

/// Split a table or row into its content children and the structural keys of everything else.
fn table_parts(source: &Document, id: usize, content: &str, properties: &[&str]) -> Result<(Vec<Key>, Vec<usize>)> {
    let (mut keys, mut children) = (Vec::new(), Vec::new());
    for child in source.element_children(id)? {
        match text::name(source, child) {
            Some(local) if local == content => children.push(child),
            Some(local) if properties.contains(&local) => keys.push(key(source, child, &[], true, None)?),
            _ => return Err(unsupported("Tables with content other than rows and cells are unsupported")),
        }
    }
    Ok((keys, children))
}
/// Paired tables with the same grid compare cell by cell; any structural difference is refused.
fn plan_table(doc: &Document, rows: &HashMap<usize, &Row>, old: usize, cx: &Cx, new: usize, regions: &mut Vec<Region>) -> Result<()> {
    let (old_keys, old_rows) = table_parts(doc, old, "tr", &["tblPr", "tblGrid"])?;
    let (new_keys, new_rows) = table_parts(cx.revised, new, "tr", &["tblPr", "tblGrid"])?;
    if old_keys != new_keys || old_rows.len() != new_rows.len() { return Err(unsupported("Changed table structure or row count is unsupported")); }
    for (&left, &right) in old_rows.iter().zip(&new_rows) {
        let (old_keys, old_cells) = table_parts(doc, left, "tc", &["trPr"])?;
        let (new_keys, new_cells) = table_parts(cx.revised, right, "tc", &["trPr"])?;
        if old_keys != new_keys || old_cells.len() != new_cells.len() { return Err(unsupported("Changed table row structure is unsupported")); }
        for (&left, &right) in old_cells.iter().zip(&new_cells) {
            if props(doc, left, "tcPr", &[])? != props(cx.revised, right, "tcPr", &[])? {
                return Err(unsupported("Changed table cell properties are unsupported"));
            }
            plan(doc, rows, left, cx, right, regions)?;
        }
    }
    Ok(())
}
/// Queue diff regions for paired paragraph-only runs between container barriers.
fn plan_paragraphs(doc: &Document, rows: &HashMap<usize, &Row>, old: &[usize], cx: &Cx, new: &[usize], regions: &mut Vec<Region>) -> Result<()> {
    if old.is_empty() && new.is_empty() { return Ok(()); }
    if old.is_empty() || new.is_empty() { return Err(unsupported("Paragraph changes beside tables need a neighbouring paragraph")); }
    let revised = cx.revised;
    let old_keys = old.iter()
        .map(|id| rows.get(id).map(|row| row.projection.text.as_str()).ok_or_else(|| Error::Invalid("Paragraph is outside the comparison story".into())))
        .collect::<Result<Vec<_>>>()?;
    let new_texts = new.iter().map(|&id| Ok(text::paragraph(revised, id, View::Current)?.text)).collect::<Result<Vec<_>>>()?;
    let new_keys = new_texts.iter().map(String::as_str).collect::<Vec<_>>();
    let mut ops = myers_diff(&old_keys, &new_keys);
    // Appending or deleting at the end of a paragraph run changes the preceding equal paragraph's trailing mark, so absorb it.
    if let [.., prev, last] = ops.as_mut_slice() {
        if !last.equal && (last.old.is_empty() || last.new.is_empty()) {
            (prev.old.end, prev.new.end, last.old.start, last.new.start) = (prev.old.end - 1, prev.new.end - 1, last.old.start - 1, last.new.start - 1);
        }
    }
    for op in ops {
        if op.equal {
            for (oi, ni) in op.old.zip(op.new) {
                if key(doc, old[oi], &[], true, Some(&cx.links[0]))? != key(revised, new[ni], &[], true, Some(&cx.links[1]))? {
                    regions.push(Region { old: vec![old[oi]], new: vec![new[ni]], position: rows[&old[oi]].position, trailing: oi + 1 < old.len() });
                }
            }
        } else {
            regions.push(Region { old: old[op.old.clone()].to_vec(), new: new[op.new.clone()].to_vec(), position: rows[&old[op.old.start]].position,
                trailing: op.old.end < old.len() });
        }
    }
    Ok(())
}
/// Align the block children of paired containers and queue the paragraph regions to diff, descending into paired tables.
fn plan(doc: &Document, rows: &HashMap<usize, &Row>, old_parent: usize, cx: &Cx, new_parent: usize, regions: &mut Vec<Region>) -> Result<()> {
    let revised = cx.revised;
    let blocks = |source: &Document, parent: usize| {
        source.element_children(parent).map(|ids| ids.filter(|&id| text::name(source, id) != Some("tcPr")).collect::<Vec<_>>())
    };
    let (old, new) = (blocks(doc, old_parent)?, blocks(revised, new_parent)?);
    let is_barrier = |source: &Document, id: usize| text::name(source, id) != Some("p");
    let old_barriers = old.iter().copied().filter(|&id| is_barrier(doc, id)).collect::<Vec<_>>();
    let new_barriers = new.iter().copied().filter(|&id| is_barrier(revised, id)).collect::<Vec<_>>();
    if old_barriers.len() != new_barriers.len() { return Err(unsupported("Changed opaque body content or section properties are unsupported")); }
    let (mut old_groups, mut new_groups) = (old.split(|&id| is_barrier(doc, id)), new.split(|&id| is_barrier(revised, id)));
    for (&left, &right) in old_barriers.iter().zip(&new_barriers) {
        plan_paragraphs(doc, rows, old_groups.next().unwrap(), cx, new_groups.next().unwrap(), regions)?;
        if key(doc, left, &[], true, Some(&cx.links[0]))? != key(revised, right, &[], true, Some(&cx.links[1]))? {
            if text::name(doc, left) != Some("tbl") || text::name(revised, right) != Some("tbl") {
                return Err(unsupported("Changed opaque body content or section properties are unsupported"));
            }
            plan_table(doc, rows, left, cx, right, regions)?;
        }
    }
    plan_paragraphs(doc, rows, old_groups.next().unwrap(), cx, new_groups.next().unwrap(), regions)
}
fn comparable_body(doc: &Document) -> Result<usize> {
    if doc.descendants(doc.root)?.any(|id| text::revision_name(doc, id).is_some()) {
        return Err(unsupported("Resolve existing revisions before comparing documents"));
    }
    let body = text::child(doc, doc.root, "body").ok_or_else(|| Error::Invalid("Expected a document body".into()))?;
    if doc.element_children(doc.root)?.any(|id| id != body) { return Err(unsupported("Extra document-root content is unsupported")); }
    Ok(body)
}

fn check_comparable(original: &Document, revised: &Document) -> Result<()> {
    let (old_body, new_body) = (comparable_body(original)?, comparable_body(revised)?);
    if text::name(original, original.root) != Some("document") || text::name(revised, revised.root) != Some("document")
        || attrs(original, original.root, true, None)? != attrs(revised, revised.root, true, None)? {
            return Err(unsupported("Changed document-root attributes or non-Transitional vocabulary are unsupported"));
        }
    if attrs(original, old_body, true, None)? != attrs(revised, new_body, true, None)? { return Err(unsupported("Changed body attributes are unsupported")); }
    Ok(())
}

pub fn compare_packages(original: &Package, revised: &Package, author: &str, date: Option<&str>) -> Result<Package> {
    let main = original.main_part()?;
    if main != revised.main_part()? { return Err(unsupported("Changed content or formatting dependencies are unsupported")); }
    let ((old_deps, old_links), (new_deps, new_links)) = (dependencies(original)?, dependencies(revised)?);
    if old_deps != new_deps { return Err(unsupported("Changed content or formatting dependencies are unsupported")); }
    let (old_tree, new_tree) = (original.xml(&main)?, revised.xml(&main)?);
    let mut metadata = {
        let (old_doc, new_doc) = (old_tree.read()?, new_tree.read()?);
        check_comparable(&old_doc, &new_doc)?;
        Metadata::new(&old_doc, author, date)?
    };
    let result = Package::from_bytes(&original.to_bytes()?)?;
    let new_doc = new_tree.read()?;
    result.xml(&main)?.edit(|doc| {
        let cx = Cx { revised: &new_doc, links: [old_links, new_links] };
        let rows = text::paragraphs(doc, doc.root, View::Current)?;
        let by_id = rows.iter().filter_map(|row| row.paragraph.map(|p| (p, row))).collect();
        let mut regions = Vec::new();
        plan(doc, &by_id, text::child(doc, doc.root, "body").unwrap(), &cx, text::child(&new_doc, new_doc.root, "body").unwrap(), &mut regions)?;
        for region in regions.iter().rev() { region_diff(doc, doc.root, region, &cx, &mut metadata)?; }
        settle_bookmarks(doc, doc.root, &mut metadata)
    })?;
    Ok(result)
}
#[pyfunction]
#[pyo3(signature=(original, revised, author, date=None))]
pub fn compare(py: Python<'_>, original: &Package, revised: &Package, author: &str, date: Option<&str>) -> Result<Package> {
    py.detach(|| compare_packages(original, revised, author, date))
}
