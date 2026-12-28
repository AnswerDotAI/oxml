use crate::error::{invalid, Error, Result};
use crate::schema::{namespace, s, schema};
use crate::xml::{self, check_local, escaped, xml_char, Attribute, Document, Element, Name, NodeKind};
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict, PyList};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::io::{Cursor, Read, Write};
use std::path::Path;
use std::str;
use std::sync::{Arc, Mutex, MutexGuard};
use std::{fs, io};
use xml::Xml;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const TYPES: &str = "/[Content_Types].xml";
const CT_NS: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
const REL_NS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const REL_CT: &str = "application/vnd.openxmlformats-package.relationships+xml";
const MAIN_CT: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";
const OFFICE_REL_PREFIX: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";
const STRICT_REL_PREFIX: &str = "http://purl.oclc.org/ooxml/officeDocument/relationships/";
const OFFICE_REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument";
const MAX_ENTRIES: usize = 10_000;
const MAX_PART: u64 = 256 * 1024 * 1024;
const MAX_TOTAL: u64 = 1024 * 1024 * 1024;
const MAX_ARCHIVE: usize = 512 * 1024 * 1024;
const MAX_METADATA: u64 = 8 * 1024 * 1024;

fn zip_error(error: impl std::fmt::Display) -> Error { invalid(format!("Invalid or unsupported ZIP archive: {error}")) }

// This preflight does not read ZIP entries. zip-rs silently deduplicates its index, so
// retain the bounded EOCD entry count before handing parsing to the ZIP implementation.
fn zip_entry_count(data: &[u8]) -> Result<usize> {
    if data.len() > MAX_ARCHIVE { return Err(invalid("Archive exceeds the 512 MiB limit")); }
    if data.starts_with(&[0xd0, 0xcf, 0x11, 0xe0]) { return Err(invalid("Encrypted/compound Office packages are unsupported")); }
    let end = (0..data.len().saturating_sub(21)).rev().take(65_536)
        .find(|&i| data[i..].starts_with(b"PK\x05\x06") && i + 22 + u16::from_le_bytes([data[i + 20], data[i + 21]]) as usize == data.len())
        .ok_or_else(|| invalid("Missing or malformed ZIP end-of-central-directory record"))?;
    let u16_at = |i| u16::from_le_bytes([data[end + i], data[end + i + 1]]);
    if end >= 20 && &data[end - 20..end - 16] == b"PK\x06\x07" || u16_at(10) == u16::MAX || data[end + 12..end + 16] == [255; 4]
        || data[end + 16..end + 20] == [255; 4] { return Err(invalid("ZIP64 archives are unsupported")); }
    if u16_at(4) != 0 || u16_at(6) != 0 || u16_at(8) != u16_at(10) { return Err(invalid("Multidisk ZIP archives are unsupported")); }
    let count = u16_at(10) as usize;
    if count > MAX_ENTRIES { return Err(invalid("Archive exceeds the 10,000 entry limit")); }
    let u32_at = |i| u32::from_le_bytes(data[end + i..end + i + 4].try_into().unwrap()) as usize;
    let (mut pos, size) = (u32_at(16), u32_at(12));
    if pos.checked_add(size) != Some(end) { return Err(invalid("Invalid ZIP central-directory bounds")); }
    for _ in 0..count {
        let header = data.get(pos..pos.saturating_add(46)).ok_or_else(|| invalid("Truncated ZIP central directory"))?;
        if !header.starts_with(b"PK\x01\x02") { return Err(invalid("Invalid ZIP central-directory entry count")); }
        pos += 46 + [28, 30, 32].iter().map(|&i| u16::from_le_bytes([header[i], header[i + 1]]) as usize).sum::<usize>();
        if pos > end { return Err(invalid("ZIP central-directory entry exceeds its bounds")); }
    }
    if pos != end { return Err(invalid("ZIP central-directory count does not cover every entry")); }
    Ok(count)
}

fn part_uri(uri: &str) -> Result<()> {
    if uri == TYPES { return Ok(()); }
    if !uri.starts_with('/') || uri.len() < 2 || uri.ends_with('/') { return Err(invalid(format!("Invalid OPC part URI: {uri}"))); }
    for segment in uri[1..].split('/') {
        if segment.is_empty() || segment.ends_with('.') { return Err(invalid(format!("Unsafe OPC part URI: {uri}"))); }
        let bytes = segment.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let c = bytes[i];
            if c == b'%' {
                let hex = bytes.get(i + 1..i + 3).and_then(|s| str::from_utf8(s).ok()).and_then(|s| u8::from_str_radix(s, 16).ok())
                    .ok_or_else(|| invalid(format!("Invalid percent escape in OPC part URI: {uri}")))?;
                if hex.is_ascii_alphanumeric() || b"-._~/\\".contains(&hex) || hex < 32 || hex == 127 {
                    return Err(invalid(format!("Unsafe/equivalent percent escape in OPC part URI: {uri}")));
                }
                i += 3;
            } else {
                if !c.is_ascii_alphanumeric() && !b"-._~!$&'()*+,;=@".contains(&c) { return Err(invalid(format!("Unsafe character in OPC part URI: {uri}"))); }
                i += 1;
            }
        }
    }
    Ok(())
}

fn rels_uri(source: &str) -> Result<String> {
    if source == "/" { return Ok("/_rels/.rels".into()); }
    part_uri(source)?;
    let (dir, name) = source.rsplit_once('/').unwrap();
    Ok(format!("{dir}/_rels/{name}.rels"))
}

fn rels_source(uri: &str) -> Option<String> {
    if uri.eq_ignore_ascii_case("/_rels/.rels") { return Some("/".into()); }
    let (dir, name) = uri.rsplit_once('/')?;
    if !dir.to_ascii_lowercase().ends_with("/_rels") || !name.to_ascii_lowercase().ends_with(".rels") { return None; }
    Some(format!("{}/{}", &dir[..dir.len() - 6], &name[..name.len() - 5]))
}

fn resolve_target(source: &str, target: &str) -> Result<String> {
    let path = target.split('#').next().unwrap();
    if path.contains(['?', '\\']) || path.starts_with("//") || path.split('/').next().unwrap().contains(':') {
        return Err(invalid(format!("Unsafe internal relationship target: {target}")));
    }
    let joined = if path.starts_with('/') { path.to_string() } else { format!("{}/{path}", source.rsplit_once('/').unwrap().0) };
    let mut segments = Vec::new();
    for segment in joined.split('/').skip(1) {
        match segment {
            "." => (), ".." => { if segments.pop().is_none() { return Err(invalid("Relationship target escapes the package root")); } }
            _ => segments.push(segment)
        }
    }
    let result = format!("/{}", segments.join("/"));
    part_uri(&result)?;
    if result == TYPES || rels_source(&result).is_some() { return Err(invalid("Internal relationships cannot target package metadata")); }
    Ok(result)
}

fn required<'a>(element: &'a Element, name: &str) -> Result<&'a str> {
    element.attribute("", name).filter(|s| !s.is_empty()).ok_or_else(|| invalid(format!("Missing {name} on OPC {}", element.name.local)))
}

pub(crate) fn is_metadata(uri: &str) -> bool { uri.eq_ignore_ascii_case(TYPES) || rels_source(uri).is_some() }

/// Check content types, or the relationships of the part `source`.
fn check_metadata(doc: &Document, source: Option<&str>) -> Result<()> {
    let root = doc.node(doc.root)?;
    let name = &root.element().unwrap().name;
    let (namespace, local, kinds): (_, _, &[&str]) =
        if source.is_some() { (REL_NS, "Relationships", &["Relationship"]) } else { (CT_NS, "Types", &["Default", "Override"]) };
    if name.uri != namespace || name.local != local { return Err(invalid("Invalid OPC metadata root")); }
    let mut keys = HashSet::new();
    for &id in &root.children {
        let node = doc.node(id)?;
        match &node.kind {
            NodeKind::Element(e) if e.name.uri == namespace => {
                let kind = e.name.local.as_str();
                if !kinds.contains(&kind) { return Err(invalid(format!("Unsupported OPC metadata element: {kind}"))); }
                for &child in &node.children {
                    match &doc.node(child)?.kind {
                        NodeKind::Element(_) => return Err(invalid("OPC metadata records cannot contain elements")),
                        NodeKind::Text(t) if !t.trim().is_empty() => return Err(invalid("Unexpected text in OPC metadata")), _ => ()
                    }
                }
                if let Some(source) = source {
                    if !keys.insert((kind, required(e, "Id")?.to_string())) { return Err(invalid("Duplicate relationship Id within one source part")); }
                    required(e, "Type")?;
                    let target = required(e, "Target")?;
                    match e.attribute("", "TargetMode").unwrap_or("Internal") {
                        "Internal" => { resolve_target(source, target)?; } "External" => (), _ => return Err(invalid("Invalid relationship TargetMode"))
                    }
                } else {
                    let key = required(e, if kind == "Default" { "Extension" } else { "PartName" })?;
                    if kind == "Override" { part_uri(key)?; }
                    if !keys.insert((kind, key.to_ascii_lowercase())) { return Err(invalid("Duplicate content-type record")); }
                    required(e, "ContentType")?;
                }
            }
            NodeKind::Text(t) if !t.trim().is_empty() => return Err(invalid("Unexpected text in OPC metadata")),
            _ => (),
        }
    }
    Ok(())
}

fn records(doc: &Document) -> impl Iterator<Item = (usize, &Element)> {
    let root = doc.node(doc.root).unwrap();
    let namespace = &root.element().unwrap().name.uri;
    root.children.iter().filter_map(move |&id| {
        let element = doc.node(id).unwrap().element()?;
        (element.name.uri == *namespace).then_some((id, element))
    })
}

pub(crate) fn canonical_relationship_kind(kind: &str) -> Cow<'_, str> {
    match kind.strip_prefix(STRICT_REL_PREFIX) { Some(suffix) => Cow::Owned(format!("{OFFICE_REL_PREFIX}{suffix}")), None => Cow::Borrowed(kind) }
}
fn is_office_document(kind: &str) -> bool { canonical_relationship_kind(kind) == OFFICE_REL }
fn is_signature(kind: &str) -> bool { kind.contains("/digital-signature/") }

fn append_record(doc: &mut Document, local: &str, attributes: &[(&str, &str)]) -> Result<()> {
    let root = doc.element(doc.root)?;
    let name = Name { uri: root.name.uri.clone(), prefix: root.name.prefix.clone(), local: local.into() };
    let attributes = attributes.iter()
        .map(|&(local, value)| Attribute { name: Name { uri: String::new(), prefix: String::new(), local: local.into() }, value: value.into() }).collect();
    let element = Element { name, attributes, namespaces: root.namespaces.clone() };
    doc.add(Some(doc.root), NodeKind::Element(element))?;
    Ok(())
}

#[derive(Clone)]
pub struct Relationship { node_id: usize, pub id: String, pub kind: String, pub target: String, pub mode: String }
impl Relationship { pub(crate) fn canonical_kind(&self) -> Cow<'_, str> { canonical_relationship_kind(&self.kind) } }

pub struct PackageData {
    original: Arc<[u8]>, archive: ZipArchive<Cursor<Arc<[u8]>>>, names: BTreeMap<String, String>, changes: BTreeMap<String, Option<Vec<u8>>>, main: String,
    signed: bool, loaded: BTreeMap<String, (Xml, u64)>, generations: BTreeMap<String, u64>, pub(crate) next_drawing_id: u32
}

/// Check every ZIP entry and map each lowercase name to the name it has in the archive; directories keep a trailing '/'.
fn read_names(data: &[u8], archive: &mut ZipArchive<Cursor<Arc<[u8]>>>) -> Result<BTreeMap<String, String>> {
    let mut names = BTreeMap::new();
    let (mut total, mut ranges) = (0_u64, Vec::new());
    let central = archive.central_directory_start();
    for i in 0..archive.len() {
        let entry = archive.by_index_raw(i).map_err(zip_error)?;
        if entry.encrypted() { return Err(invalid("Encrypted ZIP entries are unsupported")); }
        if entry.is_symlink() { return Err(invalid("Symlink ZIP entries are forbidden")); }
        if !matches!(entry.compression(), CompressionMethod::Stored | CompressionMethod::Deflated) {
            return Err(invalid("Only Stored and Deflated ZIP entries are supported"));
        }
        let header = |start: u64, len: usize| usize::try_from(start).ok().and_then(|start| data.get(start..start.saturating_add(len)));
        let local = header(entry.header_start(), 30).ok_or_else(|| invalid("Truncated ZIP local header"))?;
        let central_header = header(entry.central_header_start(), 46).ok_or_else(|| invalid("Truncated ZIP central header"))?;
        let name_len = u16::from_le_bytes([local[26], local[27]]) as usize;
        if !local.starts_with(b"PK\x03\x04") || local[6..10] != central_header[8..12] || header(entry.header_start() + 30, name_len) != Some(entry.name_raw()) {
            return Err(invalid("ZIP local-header name, flags or compression method disagrees with the central directory"));
        }
        let name = entry.name().map_err(zip_error)?;
        if str::from_utf8(entry.name_raw()).ok() != Some(name.as_ref()) { return Err(invalid("Non-UTF-8 ZIP entry names are unsupported")); }
        let uri = format!("/{name}");
        let part = uri.strip_suffix('/').unwrap_or(&uri);
        part_uri(part)?;
        if names.insert(part.to_ascii_lowercase(), uri).is_some() { return Err(invalid("Duplicate/equivalent OPC part names are forbidden")); }
        if entry.size() > MAX_PART { return Err(invalid("ZIP entry exceeds the 256 MiB uncompressed limit")); }
        total += entry.size();
        if total > MAX_TOTAL { return Err(invalid("Archive exceeds the 1 GiB uncompressed limit")); }
        let start = entry.data_start().ok_or_else(|| invalid("Missing ZIP payload offset"))?;
        let end = start.checked_add(entry.compressed_size()).ok_or_else(|| invalid("ZIP offset overflow"))?;
        if end > central || entry.header_start() >= start { return Err(invalid("Invalid ZIP entry bounds")); }
        ranges.push((entry.header_start(), end));
    }
    ranges.sort_unstable();
    if ranges.windows(2).any(|pair| pair[0].1 > pair[1].0) { return Err(invalid("Overlapping ZIP entries are forbidden")); }
    Ok(names)
}

fn read_entry(entry: &mut zip::read::ZipFile<'_, Cursor<Arc<[u8]>>>, uri: &str, out: &mut impl Write) -> Result<()> {
    let expected = entry.size();
    if is_metadata(uri) && expected > MAX_METADATA { return Err(invalid("OPC metadata exceeds the 8 MiB limit")); }
    if expected > MAX_PART { return Err(invalid("ZIP payload size does not match the bounded index")); }
    if io::copy(&mut (&mut *entry).take(expected + 1), out).map_err(zip_error)? != expected {
        return Err(invalid("ZIP payload size does not match the bounded index"));
    }
    Ok(())
}

impl PackageData {
    pub fn open(data: &[u8]) -> Result<Self> {
        let count = zip_entry_count(data)?;
        let original: Arc<[u8]> = data.into();
        let mut archive = ZipArchive::new(Cursor::new(original.clone())).map_err(zip_error)?;
        if archive.len() != count { return Err(invalid("Duplicate ZIP entry names are forbidden")); }
        let names = read_names(data, &mut archive)?;
        let mut package = Self { original, archive, names, changes: BTreeMap::new(), main: String::new(), signed: false, loaded: BTreeMap::new(),
            generations: BTreeMap::new(), next_drawing_id: 0 };
        package.signed = package.has_signature()?;
        let mains = package.rels("/", |r| r.attribute("", "Type").is_some_and(is_office_document) && r.attribute("", "TargetMode") != Some("External"))?;
        let [main] = mains.as_slice() else { return Err(invalid("DOCX needs exactly one internal officeDocument package relationship")) };
        package.main = package.relationship_target("/", &main.target)?;
        if package.content_type(&package.main.clone())? != MAIN_CT { return Err(invalid("The officeDocument part is not a DOCX document main part")); }
        Ok(package)
    }

    fn has_signature(&mut self) -> Result<bool> {
        let types = self.metadata(TYPES)?;
        let mut signed = records(&*types.read()?).any(|(_, r)| r.attribute("", "ContentType").is_some_and(|s| s.contains("digital-signature")));
        for uri in self.part_names() {
            signed |= uri.to_ascii_lowercase().starts_with("/_xmlsignatures/");
            // Reads every set of relationships, so opening a package checks them all.
            if let Some(source) = rels_source(&uri) { signed |= !self.rels(&source, |r| r.attribute("", "Type").is_some_and(is_signature))?.is_empty(); }
        }
        Ok(signed)
    }

    pub fn existing(&self, uri: &str) -> Result<String> {
        part_uri(uri)?;
        self.names.get(&uri.to_ascii_lowercase()).filter(|name| !name.ends_with('/') && self.changes.get(*name) != Some(&None)).cloned()
            .ok_or_else(|| Error::Missing(format!("No such OPC part: {uri}")))
    }

    fn occupied(&self, uri: &str) -> bool { self.names.get(&uri.to_ascii_lowercase()).is_some_and(|n| n.ends_with('/') || self.changes.get(n) != Some(&None)) }

    pub fn data(&self, uri: &str) -> Result<Vec<u8>> {
        let name = self.existing(uri)?;
        if let Some((xml, _)) = self.loaded.get(&name) { return xml.to_bytes(); }
        self.stored_data(&name)
    }

    fn stored_data(&self, name: &str) -> Result<Vec<u8>> {
        if let Some(Some(data)) = self.changes.get(name) { return Ok(data.clone()); }
        let mut archive = self.archive.clone();
        let mut entry = archive.by_name(&name[1..]).map_err(zip_error)?;
        let mut data = Vec::new();
        read_entry(&mut entry, name, &mut data)?;
        Ok(data)
    }

    pub(crate) fn archive_errors(&self) -> Vec<(String, String)> {
        let mut archive = self.archive.clone();
        let mut errors = Vec::new();
        for index in 0..archive.len() {
            let mut entry = match archive.by_index(index) {
                Ok(entry) => entry, Err(e) => { errors.push((format!("ZIP entry {index}"), e.to_string())); continue; }
            };
            let uri = match entry.name() {
                Ok(name) => format!("/{name}"), Err(e) => { errors.push((format!("ZIP entry {index}"), e.to_string())); continue; }
            };
            if self.changes.contains_key(&uri) || self.loaded.contains_key(&uri) { continue; }
            if let Err(e) = read_entry(&mut entry, &uri, &mut io::sink()) { errors.push((uri, e.to_string())); }
        }
        errors
    }

    fn editable(&self) -> Result<()> {
        if self.signed { return Err(invalid("Signed packages are read-only; only unchanged pass-through saving is supported")); }
        Ok(())
    }

    fn ordinary(&self, uri: &str) -> Result<()> {
        self.editable()?;
        part_uri(uri)?;
        if is_metadata(uri) { return Err(invalid("Use content-type/relationship operations for OPC metadata")); }
        if uri.to_ascii_lowercase().starts_with("/_xmlsignatures/") { return Err(invalid("Creating digital signatures is unsupported")); }
        Ok(())
    }

    fn put(&mut self, uri: &str, data: Vec<u8>) {
        let name = self.names.entry(uri.to_ascii_lowercase()).or_insert_with(|| uri.to_string()).clone();
        self.changes.insert(name, Some(data));
    }

    /// Live OPC metadata, parsed and checked on first use. Edits are serialized with the other loaded parts.
    fn metadata(&mut self, uri: &str) -> Result<Xml> {
        let name = self.existing(uri)?;
        if let Some((xml, _)) = self.loaded.get(&name) { return Ok(xml.clone()); }
        let xml = Xml::new(&self.stored_data(&name)?)?;
        check_metadata(&*xml.read()?, rels_source(&name).as_deref())?;
        self.loaded.insert(name, (xml.clone(), 0));
        Ok(xml)
    }

    /// The relationships of `source` whose record passes `keep`.
    fn rels(&mut self, source: &str, keep: impl Fn(&Element) -> bool) -> Result<Vec<Relationship>> {
        let uri = rels_uri(source)?;
        if self.existing(&uri).is_err() { return Ok(Vec::new()); }
        let xml = self.metadata(&uri)?;
        let doc = xml.read()?;
        Ok(records(&doc).filter(|(_, record)| keep(record)).map(|(node_id, record)| {
            let get = |name| record.attribute("", name).unwrap().to_string();
            Relationship { node_id, id: get("Id"), kind: get("Type"), target: get("Target"),
                mode: record.attribute("", "TargetMode").unwrap_or("Internal").into() }
        }).collect())
    }

    fn set_type(&mut self, uri: &str, content_type: &str) -> Result<()> {
        if !content_type.contains('/') || content_type.chars().any(|c| !xml_char(c) || c.is_control() || c.is_whitespace()) {
            return Err(invalid("Invalid content type"));
        }
        self.metadata(TYPES)?.edit(|doc| {
            let old: Vec<_> = records(doc)
                .filter(|(_, r)| r.name.local == "Override" && r.attribute("", "PartName").is_some_and(|p| p.eq_ignore_ascii_case(uri))).map(|(i, _)| i)
                .collect();
            for id in old { doc.remove(id)?; }
            append_record(doc, "Override", &[("PartName", uri), ("ContentType", content_type)])
        })
    }

    fn invalidate(&mut self, uri: &str) {
        if let Some((xml, _)) = self.loaded.remove(uri) { xml.invalidate(); }
        *self.generations.entry(uri.to_string()).or_default() += 1;
    }

    pub fn load_xml(&mut self, uri: &str) -> Result<Xml> {
        let name = self.existing(uri)?;
        if is_metadata(&name) { return Err(invalid("Use scoped content-type and relationship APIs for package metadata")); }
        if let Some((xml, _)) = self.loaded.get(&name) { return Ok(xml.clone()); }
        let xml = Xml::new(&self.stored_data(&name)?)?;
        xml.set_read_only(self.signed);
        self.loaded.insert(name, (xml.clone(), 0));
        Ok(xml)
    }

    fn flush(&mut self) -> Result<()> {
        for (uri, (xml, saved_revision)) in &mut self.loaded {
            let revision = xml.revision();
            if revision != *saved_revision {
                let data = xml.to_bytes()?;
                if is_metadata(uri) && data.len() as u64 > MAX_METADATA { return Err(invalid("OPC metadata exceeds the 8 MiB limit")); }
                self.changes.insert(uri.clone(), Some(data));
                *saved_revision = revision;
            }
        }
        Ok(())
    }

    pub fn output(&mut self) -> Result<Vec<u8>> {
        enum Entry<'a> { Replace(String, SimpleFileOptions, &'a [u8]), Copy(usize, Option<String>) }
        self.flush()?;
        if self.changes.is_empty() { return Ok(self.original.to_vec()); }
        self.editable()?;
        let mut archive = self.archive.clone();
        let mut plan = Vec::with_capacity(archive.len());
        let (mut total, mut count) = (0_u64, 0);
        for i in 0..archive.len() {
            let entry = archive.by_index_raw(i).map_err(zip_error)?;
            let name = format!("/{}", entry.name().map_err(zip_error)?);
            let size = match self.changes.get(&name) {
                Some(Some(data)) => { plan.push(Entry::Replace(name, entry.options(), data)); data.len() as u64 } Some(None) => continue,
                None => { plan.push(Entry::Copy(i, (!self.loaded.contains_key(&name)).then_some(name))); entry.size() }
            };
            total += size;
            count += 1;
        }
        let added: Vec<_> = self.changes.iter()
            .filter_map(|(name, change)| change.as_deref().filter(|_| archive.index_for_name(&name[1..]).is_none()).map(|data| (name.as_str(), data)))
            .collect();
        total += added.iter().map(|(_, data)| data.len() as u64).sum::<u64>();
        count += added.len();
        if count > MAX_ENTRIES || total > MAX_TOTAL { return Err(invalid("Saved package exceeds the 10,000 entry or 1 GiB uncompressed limit")); }
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        writer.set_raw_comment(archive.comment().into()).map_err(zip_error)?;
        for item in plan {
            match item {
                Entry::Replace(name, options, data) => {
                    writer.start_file(&name[1..], options).map_err(zip_error)?;
                    writer.write_all(data).map_err(zip_error)?;
                }
                Entry::Copy(i, verify) => {
                    // raw_copy_file trusts the CRC. Verify decompression before accepting it.
                    if let Some(name) = verify { read_entry(&mut archive.by_index(i).map_err(zip_error)?, &name, &mut io::sink())?; }
                    writer.raw_copy_file(archive.by_index_raw(i).map_err(zip_error)?).map_err(zip_error)?;
                }
            }
        }
        for (name, data) in added {
            writer.start_file(&name[1..], SimpleFileOptions::default().compression_method(CompressionMethod::Deflated)).map_err(zip_error)?;
            writer.write_all(data).map_err(zip_error)?;
        }
        let result = writer.finish().map_err(zip_error)?.into_inner();
        if result.len() > MAX_ARCHIVE { return Err(invalid("Saved archive exceeds the 512 MiB limit")); }
        Ok(result)
    }
}

impl PackageData {
    pub fn new() -> Result<Self> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in [
            ("[Content_Types].xml", format!(
                r#"<Types xmlns="{CT_NS}"><Default Extension="rels" ContentType="{REL_CT}"/><Override PartName="/word/document.xml" ContentType="{MAIN_CT}"/></Types>"#
            )), ("_rels/.rels",
                format!(r#"<Relationships xmlns="{REL_NS}"><Relationship Id="rId1" Type="{OFFICE_REL}" Target="word/document.xml"/></Relationships>"#)),
            ("word/document.xml", r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body/></w:document>"#.into()),
        ] {
            writer.start_file(name, SimpleFileOptions::default().compression_method(CompressionMethod::Deflated)).map_err(zip_error)?;
            writer.write_all(data.as_bytes()).map_err(zip_error)?;
        }
        Self::open(&writer.finish().map_err(zip_error)?.into_inner())
    }

    pub fn main_part(&self) -> &str { &self.main }

    /// The first of the numbered names that no part has.
    pub(crate) fn unused_uri(&self, name: impl Fn(usize) -> String) -> String { (0..).map(name).find(|uri| !self.occupied(uri)).unwrap() }

    pub fn part_names(&self) -> Vec<String> { self.names.values().filter(|n| !n.ends_with('/') && self.changes.get(*n) != Some(&None)).cloned().collect() }

    pub fn content_type(&mut self, uri: &str) -> Result<String> {
        let name = self.existing(uri)?;
        if name == TYPES { return Err(invalid("[Content_Types].xml is package metadata, not a typed OPC part")); }
        let types = self.metadata(TYPES)?;
        let doc = types.read()?;
        let extension = name.rsplit_once('.').map_or("", |(_, e)| e);
        let mut default = None;
        for (_, record) in records(&doc) {
            if record.name.local == "Override" && required(record, "PartName")?.eq_ignore_ascii_case(&name) {
                return Ok(required(record, "ContentType")?.into());
            }
            if record.name.local == "Default" && required(record, "Extension")?.eq_ignore_ascii_case(extension) {
                default = Some(required(record, "ContentType")?.to_string());
            }
        }
        default.ok_or_else(|| invalid(format!("No content type for OPC part {name}")))
    }

    pub fn add_part(&mut self, uri: &str, content_type: &str, data: &[u8]) -> Result<()> {
        self.ordinary(uri)?;
        if self.occupied(uri) { return Err(invalid("OPC part already exists")); }
        if content_type.contains("digital-signature") { return Err(invalid("Creating digital signatures is unsupported")); }
        if data.len() as u64 > MAX_PART { return Err(invalid("Part exceeds the 256 MiB limit")); }
        self.set_type(uri, content_type)?;
        self.put(uri, data.to_vec());
        Ok(())
    }

    pub fn set_content_type(&mut self, uri: &str, content_type: &str) -> Result<()> {
        let name = self.existing(uri)?;
        if self.content_type(&name).is_ok_and(|s| s == content_type) { return Ok(()); }
        self.ordinary(&name)?;
        if name == self.main && content_type != MAIN_CT { return Err(invalid("The DOCX main part content type cannot be changed")); }
        if content_type.contains("digital-signature") { return Err(invalid("Creating digital signatures is unsupported")); }
        self.set_type(&name, content_type)
    }

    pub fn replace_part(&mut self, uri: &str, data: &[u8]) -> Result<()> {
        let name = self.existing(uri)?;
        if self.data(&name)? == data {
            // A replacement still ends this part handle's lifetime, including for equal bytes.
            self.flush()?;
            self.invalidate(&name);
            return Ok(());
        }
        self.ordinary(&name)?;
        if data.len() as u64 > MAX_PART { return Err(invalid("Part exceeds the 256 MiB limit")); }
        self.invalidate(&name);
        self.put(&name, data.to_vec());
        Ok(())
    }

    pub fn remove_part(&mut self, uri: &str) -> Result<()> {
        let name = self.existing(uri)?;
        self.ordinary(&name)?;
        if name == self.main { return Err(invalid("The DOCX main part cannot be removed")); }
        let own_rels = rels_uri(&name)?;
        let types = self.metadata(TYPES)?;
        let overrides = records(&*types.read()?).filter(|(_, r)| {
            r.name.local == "Override" && r.attribute("", "PartName").is_some_and(|p| p.eq_ignore_ascii_case(&name) || p.eq_ignore_ascii_case(&own_rels))
        }).map(|(i, _)| i).collect();
        let mut removals: Vec<(Xml, Vec<usize>)> = vec![(types, overrides)];
        for rel_uri in self.part_names() {
            let Some(source) = rels_source(&rel_uri) else { continue };
            if rel_uri.eq_ignore_ascii_case(&own_rels) { continue; }
            let inbound = self.rels(&source, |_| true)?.into_iter()
                .filter(|r| r.mode == "Internal" && resolve_target(&source, &r.target).is_ok_and(|p| p.eq_ignore_ascii_case(&name))).map(|r| r.node_id)
                .collect();
            removals.push((self.metadata(&rel_uri)?, inbound));
        }
        for (xml, ids) in removals { xml.edit(|doc| ids.into_iter().try_for_each(|id| doc.remove(id)))?; }
        self.invalidate(&name);
        self.changes.insert(name, None);
        if let Ok(uri) = self.existing(&own_rels) {
            self.invalidate(&uri);
            self.changes.insert(uri, None);
        }
        Ok(())
    }

    /// The part owning a set of relationships, or `/` for the package itself.
    fn relationship_source(&self, uri: &str) -> Result<String> { if uri == "/" { Ok("/".into()) } else { self.existing(uri) } }

    pub fn relationships(&mut self, source_uri: &str) -> Result<Vec<Relationship>> {
        let source = self.relationship_source(source_uri)?;
        self.rels(&source, |_| true)
    }

    pub fn relationship(&mut self, source_uri: &str, id: &str) -> Result<Option<Relationship>> {
        let source = self.relationship_source(source_uri)?;
        Ok(self.rels(&source, |r| r.attribute("", "Id") == Some(id))?.pop())
    }

    /// The parts that `source_uri` relates to internally as `kind`.
    fn targets(&mut self, source_uri: &str, kind: &str) -> Result<Vec<String>> {
        let source = self.relationship_source(source_uri)?;
        let rels = self.rels(&source, |r| r.attribute("", "Type").is_some_and(|t| canonical_relationship_kind(t) == kind))?;
        rels.iter().filter(|r| r.mode == "Internal").map(|r| self.relationship_target(&source, &r.target)).collect()
    }

    pub fn relationship_part(&mut self, source_uri: &str, relationship_id: &str) -> Result<Option<String>> {
        let rel = self.relationship(source_uri, relationship_id)?.ok_or_else(|| Error::Missing("No such relationship in this scope".into()))?;
        if rel.mode == "External" { return Ok(None); }
        self.relationship_target(source_uri, &rel.target).map(Some)
    }

    // Resolve an already-read internal relationship.
    pub fn relationship_target(&self, source_uri: &str, target: &str) -> Result<String> {
        let source = self.relationship_source(source_uri)?;
        self.existing(&resolve_target(&source, target)?)
    }

    pub fn relationship_id(&mut self, source_uri: &str, target_uri: &str) -> Result<String> {
        let source = self.relationship_source(source_uri)?;
        let target = self.existing(target_uri)?;
        let rel = self.rels(&source, |_| true)?.into_iter()
            .find(|r| r.mode == "Internal" && resolve_target(&source, &r.target).is_ok_and(|p| p.eq_ignore_ascii_case(&target)));
        rel.map(|r| r.id).ok_or_else(|| Error::Missing("No relationship to that part in this scope".into()))
    }

    pub fn add_relationship(
        &mut self, source_uri: &str, relationship_type: &str, target: &str, target_mode: &str, relationship_id: Option<&str>) -> Result<String> {
        self.editable()?;
        let source = self.relationship_source(source_uri)?;
        if source != "/" { self.ordinary(&source)?; }
        if !["Internal", "External"].contains(&target_mode) { return Err(invalid("TargetMode must be Internal or External")); }
        if !relationship_type.contains(':') || relationship_type.chars().any(|c| c.is_whitespace() || !xml_char(c)) || target.is_empty()
            || target.chars().any(|c| c.is_whitespace() || !xml_char(c)) { return Err(invalid("Invalid relationship type or target")); }
        if is_signature(relationship_type) { return Err(invalid("Creating digital signatures is unsupported")); }
        if source == "/" && is_office_document(relationship_type) { return Err(invalid("The DOCX already has its officeDocument relationship")); }
        if target_mode == "Internal" { self.existing(&resolve_target(&source, target)?)?; }
        let rels = self.rels(&source, |_| true)?;
        let used: HashSet<_> = rels.iter().map(|r| r.id.as_str()).collect();
        let id = relationship_id.map(str::to_string).unwrap_or_else(|| (1..).map(|n| format!("rId{n}")).find(|id| !used.contains(id.as_str())).unwrap());
        check_local(&id)?;
        if used.contains(id.as_str()) { return Err(invalid("Relationship Id already exists in this scope")); }
        let uri = rels_uri(&source)?;
        if self.existing(&uri).is_err() {
            if self.occupied(&uri) { return Err(invalid("OPC part already exists")); }
            self.set_type(&uri, REL_CT)?;
            self.put(&uri, format!(r#"<Relationships xmlns="{REL_NS}"/>"#).into_bytes());
        }
        let attributes = [("Id", id.as_str()), ("Type", relationship_type), ("Target", target), ("TargetMode", target_mode)];
        self.metadata(&uri)?.edit(|doc| append_record(doc, "Relationship", &attributes))?;
        Ok(id)
    }

    pub fn remove_relationship(&mut self, source_uri: &str, relationship_id: &str) -> Result<()> {
        self.editable()?;
        let rel = self.relationship(source_uri, relationship_id)?.ok_or_else(|| Error::Missing("No such relationship in this scope".into()))?;
        if source_uri == "/" && is_office_document(&rel.kind) { return Err(invalid("The main officeDocument relationship cannot be removed")); }
        self.metadata(&rels_uri(source_uri)?)?.edit(|doc| doc.remove(rel.node_id))
    }

    pub fn set_custom_xml(&mut self, item_id: &str, data: &[u8], schema_uri: Option<&str>) -> Result<String> {
        let parts = &schema()["parts"];
        let (item_rel, props_info) = (s(&parts["CustomXmlPart"]["RelationshipType"]), &parts["CustomXmlPropertiesPart"]);
        let props_rel = s(&props_info["RelationshipType"]);
        let ds = namespace("ds");
        let item_id = item_id.to_uppercase();
        let main = self.main.clone();
        for item in self.targets(&main, item_rel)? {
            for props in self.targets(&item, props_rel)? {
                let xml = self.load_xml(&props)?;
                if xml.attribute(xml.root()?, ds, "itemID")?.is_some_and(|v| v.to_uppercase() == item_id) { self.replace_part(&item, data)?; return Ok(item); }
            }
        }
        let refs = schema_uri.map_or(String::new(), |uri| format!(r#"<ds:schemaRefs><ds:schemaRef ds:uri="{}"/></ds:schemaRefs>"#, escaped(uri, true)));
        let properties = format!(r#"<ds:datastoreItem xmlns:ds="{ds}" ds:itemID="{}">{refs}</ds:datastoreItem>"#, escaped(&item_id, true));
        let properties = xml::parse_bytes(properties.as_bytes())?.serialize()?;
        let uris = |n| (format!("/customXml/item{n}.xml"), format!("/customXml/itemProps{n}.xml"));
        let (item, props) = (1..).map(uris).find(|(item, props)| !self.occupied(item) && !self.occupied(props)).unwrap();
        self.add_part(&item, "application/xml", data)?;
        self.add_part(&props, s(&props_info["ContentType"]), properties.as_bytes())?;
        self.add_relationship(&item, props_rel, &props, "Internal", None)?;
        self.add_relationship(&main, item_rel, &item, "Internal", None)?;
        Ok(item)
    }

    /// Write a temporary file beside `path`, then put it in place.
    pub fn save(&mut self, path: &Path) -> Result<()> {
        let data = self.output()?;
        let mut temporary = tempfile::Builder::new().make_in(path.parent().unwrap_or(path), |path| fs::File::create_new(path))?;
        if let Ok(metadata) = fs::metadata(path) { temporary.as_file().set_permissions(metadata.permissions())?; }
        temporary.write_all(&data)?;
        temporary.as_file().sync_all()?;
        temporary.persist(path).map_err(|error| error.error)?;
        Ok(())
    }
}

/// Low-level OPC ZIP container owning parts, content types, and relationships.
///
/// The package retains every loaded XML part; cloned handles never copy document state.
#[derive(Clone)]
#[pyclass(module = "oxml._core", from_py_object)]
pub struct Package { state: Arc<Mutex<PackageData>> }
impl Package {
    pub fn lock(&self) -> Result<MutexGuard<'_, PackageData>> { self.state.lock().map_err(|_| invalid("Package state lock was poisoned")) }
    pub fn from_bytes(data: &[u8]) -> Result<Self> { Ok(Self { state: Arc::new(Mutex::new(PackageData::open(data)?)) }) }
    pub fn to_bytes(&self) -> Result<Vec<u8>> { self.lock()?.output() }
    /// The main document's live XML.
    pub fn main_xml(&self) -> Result<Xml> {
        let mut state = self.lock()?;
        let main = state.main.clone();
        state.load_xml(&main)
    }
}
#[pymethods]
impl Package {
    #[new]
    fn py_new(data: &[u8]) -> Result<Self> { Self::from_bytes(data) }
    #[staticmethod]
    pub fn new() -> Result<Self> { Ok(Self { state: Arc::new(Mutex::new(PackageData::new()?)) }) }
    #[getter]
    pub fn main_part(&self) -> Result<String> { Ok(self.lock()?.main.clone()) }
    pub fn same_state(&self, other: &Package) -> bool { Arc::ptr_eq(&self.state, &other.state) }
    pub fn resolve_part(&self, uri: &str) -> Result<String> { self.lock()?.existing(uri) }
    pub fn part_names(&self) -> Result<Vec<String>> { Ok(self.lock()?.part_names()) }
    pub fn part(&self, uri: &str) -> Result<Part> {
        let state = self.lock()?;
        let uri = state.existing(uri)?;
        let generation = state.generations.get(&uri).copied().unwrap_or(0);
        Ok(Part { package: self.clone(), uri, generation })
    }
    pub fn xml(&self, uri: &str) -> Result<Xml> { self.lock()?.load_xml(uri) }
    pub fn owner(&self, xml: &Xml) -> Result<String> {
        xml.read()?;
        self.lock()?.loaded.iter().find(|(_, (tree, _))| tree.same_state(xml)).map(|(uri, _)| uri.clone())
            .ok_or_else(|| invalid("Element does not belong to this package"))
    }
    fn read_part<'py>(&self, py: Python<'py>, uri: &str) -> PyResult<Bound<'py, PyBytes>> { Ok(PyBytes::new(py, &self.lock()?.data(uri)?)) }
    pub fn content_type(&self, uri: &str) -> Result<String> { self.lock()?.content_type(uri) }
    pub fn set_content_type(&self, uri: &str, content_type: &str) -> Result<()> { self.lock()?.set_content_type(uri, content_type) }
    pub fn add_part(&self, uri: &str, content_type: &str, data: &[u8]) -> Result<Part> { self.lock()?.add_part(uri, content_type, data)?; self.part(uri) }
    pub fn replace_part(&self, uri: &str, data: &[u8]) -> Result<Part> { self.lock()?.replace_part(uri, data)?; self.part(uri) }
    pub fn remove_part(&self, uri: &str) -> Result<()> { self.lock()?.remove_part(uri) }
    /// Return relationships for `source_uri` (`/` for package-level relationships).
    #[pyo3(signature = (source_uri="/"))]
    fn relationships<'py>(&self, py: Python<'py>, source_uri: &str) -> PyResult<Bound<'py, PyList>> {
        let result = PyList::empty(py);
        for rel in self.lock()?.relationships(source_uri)? {
            let item = PyDict::new(py);
            item.set_item("id", rel.id)?;
            item.set_item("type", rel.kind)?;
            item.set_item("target", rel.target)?;
            item.set_item("target_mode", rel.mode)?;
            result.append(item)?;
        }
        Ok(result)
    }
    pub fn relationship_part(&self, source_uri: &str, relationship_id: &str) -> Result<Option<String>> {
        self.lock()?.relationship_part(source_uri, relationship_id)
    }
    pub fn relationship_target(&self, source_uri: &str, target: &str) -> Result<String> { self.lock()?.relationship_target(source_uri, target) }
    /// Add an internal or external relationship from `source_uri` to `target` and return its ID.
    #[pyo3(signature = (source_uri, relationship_type, target, target_mode="Internal", relationship_id=None))]
    pub fn add_relationship(
        &self, source_uri: &str, relationship_type: &str, target: &str, target_mode: &str, relationship_id: Option<&str>) -> Result<String> {
        self.lock()?.add_relationship(source_uri, relationship_type, target, target_mode, relationship_id)
    }
    pub fn remove_relationship(&self, source_uri: &str, relationship_id: &str) -> Result<()> { self.lock()?.remove_relationship(source_uri, relationship_id) }
    pub fn relationship_id(&self, source_uri: &str, target_uri: &str) -> Result<String> { self.lock()?.relationship_id(source_uri, target_uri) }
    #[pyo3(signature = (item_id, data, schema_uri=None))]
    pub fn set_custom_xml(&self, item_id: &str, data: &[u8], schema_uri: Option<&str>) -> Result<Part> {
        let uri = self.lock()?.set_custom_xml(item_id, data, schema_uri)?;
        self.part(&uri)
    }
    fn bytes<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyBytes>> { Ok(PyBytes::new(py, &py.detach(|| self.to_bytes())?)) }
    #[pyo3(name = "_save")]
    pub fn save(&self, path: &str) -> Result<()> { self.lock()?.save(Path::new(path)) }
}

/// Live handle to one part inside an Open XML `Package`.
#[derive(Clone)]
#[pyclass(module = "oxml._core", from_py_object)]
pub struct Part { package: Package, uri: String, generation: u64 }
impl Part {
    fn check(&self) -> Result<MutexGuard<'_, PackageData>> {
        let state = self.package.lock()?;
        if state.generations.get(&self.uri).copied().unwrap_or(0) != self.generation {
            return Err(Error::Stale("Package part was removed or replaced".into()));
        }
        Ok(state)
    }
}
#[pymethods]
impl Part {
    #[getter]
    pub fn uri(&self) -> &str { &self.uri }
    #[getter]
    pub fn content_type(&self) -> Result<String> { self.check()?.content_type(&self.uri) }
    #[getter(_xml)]
    pub fn xml(&self) -> Result<Xml> { self.check()?.load_xml(&self.uri) }
    fn read_bytes<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyBytes>> { Ok(PyBytes::new(py, &self.check()?.data(&self.uri)?)) }
    pub fn replace(&self, data: &[u8]) -> Result<Part> { self.check()?.replace_part(&self.uri, data)?; self.package.part(&self.uri) }
    #[pyo3(name = "_add_image", signature = (data, content_type=None, width=None, height=None, description=""))]
    pub fn add_image(&self, data: &[u8], content_type: Option<&str>, width: Option<i64>, height: Option<i64>, description: &str) -> Result<Xml> {
        crate::images::add(&mut *self.check()?, &self.uri, data, content_type, width, height, description)
    }
}
