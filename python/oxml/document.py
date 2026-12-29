"""Open, build, inspect, validate, and save WordprocessingML packages and parts.

Use `Document.open`, `Document.from_bytes`, or `Document.new` to load or create a `.docx`, and `save` (writes atomically) or `bytes` to serialize. Unchanged saves return the original package bytes verbatim, and edited saves retain untouched parts.
"""
# - order: 1
# - title: Documents and packages
import json, struct
from itertools import count
from pathlib import Path
from fastcore.basics import patch
from . import _core
from ._core import Package, Part
from .build import E, _canonical_rel, _story_parts, e
from .model import Report, Tree, namespace_uris
from .text import Story
from .revisions import Revisions
from .links import Bookmarks, Hyperlinks
from .comments import Comments
from .styles import Styles
from .numbering import Numbering
from .footnotes import Footnotes
from .properties import Properties
from .settings import Settings

__all__ = ['Document', 'Package', 'Part']

_DS, _WP, _R = namespace_uris['ds'], namespace_uris['wp'], namespace_uris['r']
_CUSTOM_XML_REL = 'http://schemas.openxmlformats.org/officeDocument/2006/relationships/customXml'
_CUSTOM_XML_PROPS_REL = 'http://schemas.openxmlformats.org/officeDocument/2006/relationships/customXmlProps'
_CUSTOM_XML_PROPS_CT = 'application/vnd.openxmlformats-officedocument.customXmlProperties+xml'
_IMG_EXT = {'image/png': 'png', 'image/jpeg': 'jpeg', 'image/gif': 'gif', 'image/tiff': 'tiff', 'image/svg+xml': 'svg', 'image/bmp': 'bmp'}
_SOF = {0xc0, 0xc1, 0xc2, 0xc3, 0xc5, 0xc6, 0xc7, 0xc9, 0xca, 0xcb, 0xcd, 0xce, 0xcf}
_I64_MAX = 2**63 - 1

def _sniff_image(data):
    n = len(data)
    if data[:8] == b'\x89PNG\r\n\x1a\n':
        if data[12:16] != b'IHDR' or n < 24: return None
        w, h = struct.unpack_from('>II', data, 16)
        dx, dy, i = 96, 96, 8
        while i + 8 <= n:
            length, kind = struct.unpack_from('>I4s', data, i)
            if kind == b'pHYs':
                if length == 9 and i + 17 <= n and data[i + 16] == 1:
                    px, py = struct.unpack_from('>II', data, i + 8)
                    dx, dy = round(px * 0.0254) or 96, round(py * 0.0254) or 96
                break
            if kind in (b'IDAT', b'IEND'): break
            i += length + 12
        return w, h, dx, dy, 'image/png'
    if data[:2] == b'\xff\xd8':
        dx, dy, i = 96, 96, 2
        while i < n and data[i] == 0xff:
            while i < n and data[i] == 0xff: i += 1
            if i >= n: return None
            marker, i = data[i], i + 1
            if marker in (0x00, 0xd9, 0xda): break
            if marker == 0x01 or 0xd0 <= marker <= 0xd8: continue
            if i + 2 > n: return None
            length = struct.unpack_from('>H', data, i)[0]
            if length < 2 or i + length > n: return None
            if marker == 0xe0 and length >= 14 and data[i + 2:i + 7] == b'JFIF\x00':
                units, xd, yd = struct.unpack_from('>BHH', data, i + 9)
                if units == 1: dx, dy = xd or 96, yd or 96
                elif units == 2: dx, dy = round(xd * 2.54) or 96, round(yd * 2.54) or 96
            elif marker in _SOF:
                if length < 7: return None
                h, w = struct.unpack_from('>HH', data, i + 3)
                return w, h, dx, dy, 'image/jpeg'
            i += length
        return None
    if data[:6] in (b'GIF87a', b'GIF89a') and n >= 10:
        w, h = struct.unpack_from('<HH', data, 6)
        return w, h, 96, 96, 'image/gif'
    return None

def _emu(pixels, dpi): return (pixels * 914400 + dpi // 2) // dpi

def _peek_drawing_id(pkg):
    if (ident := pkg._next_drawing_id): return ident
    mx = max((int(v) for p in _story_parts(pkg) for el in p.xml.elements()
        if el.qname == (_WP, 'docPr') and (v := el.attribute('', 'id')) and v.isascii() and v.isdigit() and int(v) < 2**32), default=0)
    return mx + 1

class Document:
    "High-level WordprocessingML document wrapping an Open XML `Package`."
    def __init__(self, package): self.package = package
    @classmethod
    def open(cls, path): return cls(Package.open(path))
    @classmethod
    def from_bytes(cls, data:bytes): return cls(Package(data))
    @classmethod
    def new(cls): return cls(Package.new())
    @property
    def main(self): return self.package.part(self.package.main_part)
    @property
    def story(self):
        part = self.main
        return Story(part.xml.root, part_uri=part.uri)
    @property
    def revisions(self): return Revisions(self.story)
    @property
    def bookmarks(self): return Bookmarks(self.story)
    @property
    def hyperlinks(self): return Hyperlinks(self.package, self.story)
    comments = property(Comments)
    styles = property(Styles)
    numbering = property(Numbering)
    footnotes = property(Footnotes)
    properties = property(Properties)
    settings = property(Settings)
    def bytes(self):
        "Serialize the package to `.docx` bytes (original bytes verbatim when unmodified)."
        return self.package.bytes()
    def save(self, path):
        "Write the `.docx` package atomically to `path`."
        self.package.save(path)
    def set_custom_xml(self, item_id:str, data:bytes, *, schema_uri:str=None):
        "Set a custom XML datastore by GUID, retaining other stores and existing properties."
        pkg, main, item_id = self.package, self.package.main_part, item_id.upper()
        def _targets(src, rel_type):
            return [pkg.relationship_target(src, r['target']) for r in pkg.relationships(src)
                if r['target_mode'] == 'Internal' and _canonical_rel(r['type']) == rel_type]
        for item in _targets(main, _CUSTOM_XML_REL):
            for props in _targets(item, _CUSTOM_XML_PROPS_REL):
                val = pkg.part(props).xml.root.attribute(_DS, 'itemID')
                if val is not None and val.upper() == item_id: return pkg.replace_part(item, data)
        eds = E('ds', attr_ns='ds')
        refs = eds.schemaRefs(eds.schemaRef(uri=schema_uri)) if schema_uri is not None else None
        props_bytes = Tree(eds.datastoreItem(refs, itemID=item_id)).bytes()
        used = {n.lower() for n in pkg.part_names()}
        item, props = next((f'/customXml/item{n}.xml', f'/customXml/itemProps{n}.xml') for n in count(1)
            if f'/customxml/item{n}.xml' not in used and f'/customxml/itemprops{n}.xml' not in used)
        part = pkg.add_part(item, 'application/xml', data)
        pkg.add_part(props, _CUSTOM_XML_PROPS_CT, props_bytes)
        pkg.add_relationship(item, _CUSTOM_XML_PROPS_REL, props)
        pkg.add_relationship(main, _CUSTOM_XML_REL, item)
        return part
    def part(self, name:str, create:bool=False):
        "Find a main-document related XML part by SDK name (e.g. `'HeaderPart'`), optionally creating it."
        return _core.declared_part(self.package, name, create)
    def add_part(self, name:str):
        "Create another main-document related XML part by SDK name, such as a second `HeaderPart`."
        return _core.add_declared_part(self.package, name)
    def stories(self, view:str='current'):
        "Yield `Story` objects across body, headers, footers, notes, and comments (`view`: `'current'` or `'original'`)."
        for part, node_id in _core.package_stories(self.package): yield Story(part.xml._element(node_id), view=view, part_uri=part.uri)
    def validate(self, target:str='Microsoft365'):
        "Validate reachable parts, relationships, and Open XML schema constraints for `target`."
        return Report(json.loads(_core.validate_package(self.package, target)))

@patch(cls_method=True)
def open(cls:Package, path): return cls(Path(path).read_bytes())

@patch
def save(self:Package, path):
    "Write the `.docx` package atomically to `path`."
    self._save(str(path))

@patch(as_prop=True)
def xml(self:Part): return Tree(self._xml)

@patch
def add_image(self:Part, data, *, width=None, height=None, description='', content_type=None):
    "Embed image bytes and return detached drawing XML; EMU sizes default to the image's own size at its resolution, and one given size keeps the aspect ratio."
    for v in (width, height):
        if v is not None and (isinstance(v, bool) or not isinstance(v, int)): raise TypeError('Image extents must be integers')
        if v is not None and v <= 0: raise ValueError('Image extents must be positive EMUs')
    sniffed = _sniff_image(data)
    if (content_type := content_type or (sniffed[4] if sniffed else None)) is None:
        raise ValueError('Unrecognised image format; supply content_type, width and height')
    natural = (_emu(sniffed[0], sniffed[2]), _emu(sniffed[1], sniffed[3])) if sniffed else None
    if natural is not None and (natural[0] <= 0 or natural[1] <= 0): natural = None
    if width is None or height is None:
        if natural is None: raise ValueError('Image extents are required when the format is not recognised')
        if width is None and height is None: width, height = natural
        elif height is None: height = width * natural[1] // natural[0]
        else: width = height * natural[0] // natural[1]
    if width <= 0 or height <= 0: raise ValueError('Image extents must be positive EMUs')
    if width > _I64_MAX or height > _I64_MAX: raise ValueError('Image extent exceeds EMU range')
    _ = self.content_type
    if self.uri.lower().endswith('.rels'): raise ValueError('Use content-type/relationship operations for OPC metadata')
    ewp, ea, epic = E('wp'), E('a'), E('pic')
    if description: Tree(ewp.docPr(descr=description))
    pkg = self._package
    drawing_id = _peek_drawing_id(pkg)
    ext = _IMG_EXT.get(content_type, 'bin')
    directory = pkg.main_part.rsplit('/', 1)[0]
    used = {n.lower() for n in pkg.part_names()}
    uri = next(f'{directory}/media/image{n}.{ext}' for n in count(1) if f'{directory}/media/image{n}.{ext}'.lower() not in used)
    pkg.add_part(uri, content_type, data)
    rid = pkg.add_relationship(self.uri, f'{_R}/image', uri)
    pkg._next_drawing_id = min(drawing_id + 1, 2**32 - 1)
    nv = epic.nvPicPr(epic.cNvPr(id=drawing_id, name=f'Picture {drawing_id}', descr=description), epic.cNvPicPr())
    blip = epic.blipFill(ea.blip(r__embed=rid), ea.stretch(ea.fillRect()))
    sp = epic.spPr(ea.xfrm(ea.off(x=0, y=0), ea.ext(cx=width, cy=height)), ea.prstGeom(ea.avLst(), prst='rect'))
    graphic = ea.graphic(ea.graphicData(epic.pic(nv, blip, sp), uri='http://schemas.openxmlformats.org/drawingml/2006/picture'))
    inline = ewp.inline(ewp.extent(cx=width, cy=height), ewp.effectExtent(l=0, t=0, r=0, b=0),
        ewp.docPr(id=drawing_id, name=f'Picture {drawing_id}', descr=description),
        ewp.cNvGraphicFramePr(ea.graphicFrameLocks(noChangeAspect=1)), graphic, distT=0, distB=0, distL=0, distR=0)
    return Tree(e.drawing(inline)).root
