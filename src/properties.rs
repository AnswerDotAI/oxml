//! Core properties and flat document settings over the native package and schema.
use crate::{
    definitions, error::{invalid, Error, Result}, package::Package, package_schema, schema::{self, namespace as ns, s}, text::W, xml::{Document, Element, Xml}
};
use pyo3::prelude::*;

const XSI: &str = "http://www.w3.org/2001/XMLSchema-instance";

fn core_prefix(name: &str) -> Result<&'static str> {
    match name {
        "title" | "subject" | "creator" | "description" | "identifier" | "language" => Ok("dc"),
        "keywords" | "category" | "contentStatus" | "contentType" | "lastModifiedBy" | "lastPrinted" | "revision" | "version" => Ok("cp"),
        "created" | "modified" => Ok("dcterms"), _ => Err(Error::Missing(format!("Unknown core property {name}")))
    }
}
#[pyclass(name = "NativeProperties", module = "oxml._core")]
pub struct Properties { package: Package }
impl Properties {
    fn xml(&self, create: bool) -> Result<Option<Xml>> {
        let root = Ok((ns("cp"), "coreProperties"));
        Ok(package_schema::related_part(&mut *self.package.lock()?, "/", "CoreFilePropertiesPart", root, create)?.map(|(_, xml)| xml))
    }
}
#[pymethods]
impl Properties {
    #[new]
    pub fn new(package: Package) -> Self { Self { package } }
    pub fn get(&self, name: &str) -> Result<String> {
        let uri = ns(core_prefix(name)?);
        let xml = self.xml(false)?.ok_or_else(|| Error::Missing(name.into()))?;
        let doc = xml.read()?;
        doc.text(doc.unique_child(doc.root, uri, name)?.ok_or_else(|| Error::Missing(name.into()))?)
    }
    pub fn set(&self, name: &str, value: &str) -> Result<()> {
        let prefix = core_prefix(name)?;
        let uri = ns(prefix);
        let mut source = Document::from_element(Element::new(uri, name, prefix));
        source.set_text(source.root, value)?;
        if prefix == "dcterms" { source.set_attribute_ns(source.root, XSI, "type", "dcterms:W3CDTF", "xsi")?; }
        self.xml(true)?.unwrap().edit(|doc| {
            if let Some(id) = doc.unique_child(doc.root, uri, name)? {
                doc.set_text(id, value)?;
                if prefix == "dcterms" {
                    doc.declare_namespace(id, "dcterms", uri)?;
                    doc.set_attribute_ns(id, XSI, "type", "dcterms:W3CDTF", "xsi")?;
                }
            } else { doc.import_at(&source, source.root, doc.root, doc.node(doc.root)?.children.len())?; }
            Ok(())
        })
    }
    pub fn remove(&self, name: &str) -> Result<()> {
        let uri = ns(core_prefix(name)?);
        self.xml(false)?.ok_or_else(|| Error::Missing(name.into()))?.edit(|doc| {
            let id = doc.unique_child(doc.root, uri, name)?.ok_or_else(|| Error::Missing(name.into()))?;
            doc.remove(id)
        })
    }
    pub fn keys(&self) -> Result<Vec<String>> {
        let Some(xml) = self.xml(false)? else { return Ok(Vec::new()); };
        let doc = xml.read()?;
        let keys = doc.element_children(doc.root)?.filter_map(|id| {
            let name = &doc.element(id).ok()?.name;
            (name.uri == ns(core_prefix(&name.local).ok()?)).then(|| name.local.clone())
        }).collect();
        Ok(keys)
    }
}

#[derive(Debug, PartialEq, FromPyObject, IntoPyObject)]
pub enum SettingValue { #[pyo3(transparent)] Bool(bool), #[pyo3(transparent)] Text(String) }

#[pyclass(name = "NativeSettings", module = "oxml._core")]
pub struct Settings { package: Package }
impl Settings {
    fn xml(&self, create: bool) -> Result<Option<Xml>> { definitions::part_xml(&self.package, "DocumentSettingsPart", create) }
}
#[pymethods]
impl Settings {
    #[new]
    pub fn new(package: Package) -> Self { Self { package } }
    #[getter]
    pub fn root(&self) -> Result<Xml> { Ok(self.xml(true)?.unwrap()) }
    pub fn get(&self, name: &str) -> Result<SettingValue> {
        let attribute = schema::setting_attribute(name)?;
        let xml = self.xml(false)?.ok_or_else(|| Error::Missing(name.into()))?;
        let doc = xml.read()?;
        let id = doc.unique_child(doc.root, W, name)?.ok_or_else(|| Error::Missing(name.into()))?;
        let value = doc.attribute(id, W, "val");
        let kind = s(&attribute["Type"]);
        if value.is_none() && kind == "OnOffValue" { return Ok(SettingValue::Bool(true)); }
        let value = value.ok_or_else(|| invalid(format!("Missing {name}/@w:val")))?;
        schema::checked_attribute(attribute, name, value, false)?;
        Ok(match schema::boolean(kind, value) { Some(b) => SettingValue::Bool(b), None => SettingValue::Text(value.into()) })
    }
    pub fn set(&self, name: &str, value: SettingValue) -> Result<()> {
        let attribute = schema::setting_attribute(name)?;
        let kind = s(&attribute["Type"]);
        let bare = matches!(value, SettingValue::Bool(true)) && kind == "OnOffValue";
        let value = match value {
            SettingValue::Bool(b) if matches!(kind, "OnOffValue" | "BooleanValue") => b.to_string(),
            SettingValue::Bool(_) => return Err(invalid(format!("{name} is not an on/off setting"))), SettingValue::Text(s) => s
        };
        schema::checked_attribute(attribute, name, &value, true)?;
        let xml = self.xml(true)?.unwrap();
        xml.edit(|doc| {
            let id = definitions::ensure(doc, doc.root, name)?;
            if bare { doc.remove_attribute(id, W, "val") } else { definitions::set_word_attribute(doc, id, "val", &value) }
        })
    }
    pub fn remove(&self, name: &str) -> Result<()> {
        schema::setting_attribute(name)?;
        let xml = self.xml(false)?.ok_or_else(|| Error::Missing(name.into()))?;
        xml.edit(|doc| {
            let id = doc.unique_child(doc.root, W, name)?.ok_or_else(|| Error::Missing(name.into()))?;
            doc.remove(id)
        })
    }
    pub fn keys(&self) -> Result<Vec<String>> {
        let Some(xml) = self.xml(false)? else { return Ok(Vec::new()); };
        let doc = xml.read()?;
        let keys = doc.element_children(doc.root)?.filter_map(|id| {
            let name = &doc.element(id).ok()?.name;
            (name.uri == W && schema::setting_attribute(&name.local).is_ok()).then(|| name.local.clone())
        }).collect();
        Ok(keys)
    }
}
