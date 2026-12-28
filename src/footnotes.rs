//! Footnote bodies in the footnotes part and their reference marks in stories.
use crate::{
    definitions::{self, children, ensure, set_word_attribute, word_attribute}, error::{invalid, Error, Result}, package::Package,
    package_schema::{declared, story_parts}, text::{self, Range, Story, View, W}, xml::{self, Document, Xml}
};
use pyo3::prelude::*;

const PART: &str = "FootnotesPart";
fn parse(markup: String) -> Result<Document> { xml::parse_bytes(markup.as_bytes()) }
fn reference_run(id: i64) -> Result<Document> {
    parse(format!(r#"<w:r xmlns:w="{W}"><w:rPr><w:rStyle w:val="FootnoteReference"/></w:rPr><w:footnoteReference w:id="{id}"/></w:r>"#))
}
fn separator(kind: &str, id: i64) -> Result<Document> {
    parse(format!(
        r#"<w:footnote xmlns:w="{W}" w:type="{kind}" w:id="{id}"><w:p><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:r><w:{kind}/></w:r></w:p></w:footnote>"#
    ))
}
/// Give `paragraph` the `FootnoteText` style when it has none, and open the first one with Word's mark run and a space.
fn style_paragraph(doc: &mut Document, paragraph: usize, first: bool) -> Result<()> {
    let properties = ensure(doc, paragraph, "pPr")?;
    if text::unique_child(doc, properties, "pStyle")?.is_none() {
        let style = ensure(doc, properties, "pStyle")?;
        set_word_attribute(doc, style, "val", "FootnoteText")?;
    }
    if first {
        let index = doc.position(properties)?.1 + 1;
        let mark = parse(format!(r#"<w:r xmlns:w="{W}"><w:rPr><w:rStyle w:val="FootnoteReference"/></w:rPr><w:footnoteRef/></w:r>"#))?;
        let space = parse(format!(r#"<w:r xmlns:w="{W}"><w:t xml:space="preserve"> </w:t></w:r>"#))?;
        text::attach(doc, paragraph, index, &mark)?;
        text::attach(doc, paragraph, index + 1, &space)?;
    }
    Ok(())
}

#[pyclass(name = "NativeFootnotes", module = "oxml._core", from_py_object)]
#[derive(Clone)]
pub struct Footnotes { package: Package }
impl Footnotes {
    fn ensure_styles(&self) -> Result<()> {
        for (id, display, kind, base, body) in [
            ("FootnoteText", "footnote text", "paragraph", "Normal",
                r#"<w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:rPr><w:sz w:val="20"/><w:szCs w:val="20"/></w:rPr>"#),
            ("FootnoteReference", "footnote reference", "character", "DefaultParagraphFont", r#"<w:rPr><w:vertAlign w:val="superscript"/></w:rPr>"#),
        ] {
            match definitions::style_get(&self.package, id) { Ok(_) => continue, Err(Error::Missing(_)) => (), Err(e) => return Err(e) }
            let based_on = match definitions::style_get(&self.package, base) {
                Ok(_) => format!(r#"<w:basedOn w:val="{base}"/>"#), Err(Error::Missing(_)) => String::new(), Err(e) => return Err(e)
            };
            let style = parse(format!(r#"<w:style xmlns:w="{W}" w:type="{kind}" w:styleId="{id}"><w:name w:val="{display}"/>{based_on}{body}</w:style>"#))?;
            let xml = definitions::part_xml(&self.package, "StyleDefinitionsPart", true)?.unwrap();
            xml.attach_document(xml.root()?, &style, None)?;
        }
        Ok(())
    }
    /// The footnotes part; when `create`, adds it on demand with Word's two separator notes.
    fn part(&self, create: bool) -> Result<Option<Xml>> {
        let Some((_, xml)) = declared(&mut *self.package.lock()?, PART, create)? else { return Ok(None) };
        if create {
            for (kind, id) in [("separator", -1), ("continuationSeparator", 0)] {
                let present = {
                    let doc = xml.read()?;
                    let mut notes = children(&doc, doc.root, "footnote")?;
                    notes.any(|n| word_attribute(&doc, n, "type") == Some(kind))
                };
                if !present { xml.attach_document(xml.root()?, &separator(kind, id)?, None)?; }
            }
        }
        Ok(Some(xml))
    }
}
#[pymethods]
impl Footnotes {
    #[new]
    pub fn new(package: Package) -> Self { Self { package } }
    pub fn items(&self) -> Result<Vec<Footnote>> {
        let Some(xml) = self.part(false)? else { return Ok(Vec::new()) };
        let doc = xml.read()?;
        let notes = children(&doc, doc.root, "footnote")?.filter(|&n| matches!(word_attribute(&doc, n, "type"), None | Some("normal")));
        let items = notes.map(|element_id| Footnote { footnotes: self.clone(), xml: xml.clone(), element_id }).collect();
        Ok(items)
    }
    pub fn get(&self, ident: i64) -> Result<Footnote> {
        self.items()?.into_iter().find(|note| note.id().ok() == Some(ident)).ok_or_else(|| Error::Missing(format!("No footnote with id {ident}")))
    }
    /// A new note holding `blocks`, opened by an empty paragraph when the first block is not one.
    pub fn create(&self, blocks: Vec<Vec<u8>>) -> Result<Footnote> {
        let mut sources = blocks.iter().map(|b| xml::parse_bytes(b)).collect::<Result<Vec<_>>>()?;
        self.ensure_styles()?;
        let xml = self.part(true)?.unwrap();
        if !sources.first().is_some_and(|s| text::name(s, s.root) == Some("p")) { sources.insert(0, parse(format!(r#"<w:p xmlns:w="{W}"/>"#))?); }
        let element_id = xml.edit(|doc| {
            let id = children(doc, doc.root, "footnote")?.filter_map(|n| word_attribute(doc, n, "id")?.parse::<i64>().ok()).max().unwrap_or(0).max(0) + 1;
            let note = parse(format!(r#"<w:footnote xmlns:w="{W}" w:id="{id}"/>"#))?;
            let note = doc.attach_document(doc.root, &note, None)?;
            for (index, source) in sources.iter().enumerate() {
                let block = doc.import_at(source, source.root, note, index)?;
                if text::name(doc, block) == Some("p") { style_paragraph(doc, block, index == 0)?; }
            }
            Ok(note)
        })?;
        Ok(Footnote { footnotes: self.clone(), xml, element_id })
    }
    /// A new note whose reference mark follows `span`'s text.
    pub fn add(&self, span: &Range, blocks: Vec<Vec<u8>>) -> Result<Footnote> {
        span.editable()?;
        let main = self.package.main_xml()?;
        if !main.same_state(&span.story.xml) { return Err(invalid("Footnote references belong in the main document story")); }
        let selected = span.selection(&*main.read()?, false)?;
        let note = self.create(blocks)?;
        let reference = reference_run(note.id()?)?;
        main.edit(|doc| {
            let isolated = text::isolate(doc, selected, false)?;
            let index = isolated.runs.last().map(|&id| doc.position(id).map(|p| p.1 + 1)).transpose()?.unwrap_or(isolated.index);
            text::attach(doc, isolated.paragraph, index, &reference).map(|_| ())
        })?;
        Ok(note)
    }
}

#[pyclass(name = "NativeFootnote", module = "oxml._core", from_py_object)]
#[derive(Clone)]
pub struct Footnote { footnotes: Footnotes, #[pyo3(get)] pub xml: Xml, #[pyo3(get)] pub element_id: usize }
#[pymethods]
impl Footnote {
    #[getter]
    pub fn id(&self) -> Result<i64> {
        self.xml.attribute(self.element_id, W, "id")?.unwrap_or_default().parse().map_err(|_| invalid("Invalid footnote ID"))
    }
    #[getter]
    pub fn text(&self) -> Result<String> {
        let text = Story::new_native(self.xml.clone(), self.element_id, View::Current)?.text_native()?;
        Ok(text.strip_prefix(' ').unwrap_or(&text).to_string())
    }
    /// A detached run carrying this note's reference mark.
    pub fn reference(&self) -> Result<Xml> { Ok(Xml::from_document(reference_run(self.id()?)?)) }
    /// Remove the note and every run referencing it; returns the number of references removed.
    pub fn delete(&self) -> Result<usize> {
        let ident = self.id()?.to_string();
        let parts = story_parts(&mut *self.footnotes.package.lock()?)?;
        let mut removed = 0;
        for xml in parts {
            removed += xml.edit(|doc| {
                let references: Vec<usize> = doc.element_ids().into_iter()
                    .filter(|&n| text::name(doc, n) == Some("footnoteReference") && word_attribute(doc, n, "id") == Some(ident.as_str())).collect();
                for reference in &references {
                    let run = doc.node(*reference)?.parent.unwrap();
                    let other = doc.node(run)?.children.iter().any(|&c| c != *reference && text::name(doc, c) != Some("rPr"));
                    doc.remove(if other { *reference } else { run })?;
                }
                Ok(references.len())
            })?;
        }
        self.xml.edit(|doc| doc.remove(self.element_id))?;
        Ok(removed)
    }
}
