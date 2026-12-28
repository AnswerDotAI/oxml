"""Open, build, inspect, validate, and save WordprocessingML packages and parts.

Use `Document.open`, `Document.from_bytes`, or `Document.new` to load or create a `.docx`, and `save` (writes atomically) or `bytes` to serialize. Unchanged saves return the original package bytes verbatim, and edited saves retain untouched parts.
"""
# - order: 1
# - title: Documents and packages
import json
from pathlib import Path
from fastcore.basics import patch
from . import _core
from ._core import Package, Part
from .model import Report, Tree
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
        "Set a native custom XML datastore by GUID, retaining other stores and existing properties."
        return self.package.set_custom_xml(item_id, data, schema_uri)
    def part(self, name:str, create:bool=False):
        "Find a main-document related XML part by SDK name (e.g. `'HeaderPart'`), optionally creating it."
        return _core.declared_part(self.package, name, create)
    def add_part(self, name:str):
        "Create another main-document related XML part by SDK name, such as a second `HeaderPart`."
        return _core.add_declared_part(self.package, name)
    def stories(self, view:str='current'):
        "Yield `Story` objects across body, headers, footers, notes, and comments (`view`: `'current'` or `'original'`)."
        for part, node_id in _core.package_stories(self.package):
            yield Story(part.xml._element(node_id), view=view, part_uri=part.uri)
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
    return Tree(self._add_image(data, content_type, width, height, description)).root
