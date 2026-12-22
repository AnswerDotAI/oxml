"Create and apply Word multilevel numbering definitions and list instances (`Document.numbering`); reuse an instance to continue a list or `restart` it."
# - order: 7
# - title: Numbering and lists
from . import _core
from .model import Element, Tree, _Definition

__all__ = ['Numbering', 'NumberingInstance', 'Level']

class Numbering:
    "Live numbering instances indexed by numeric `numId`."
    def __init__(self, doc): self.doc = doc
    def __iter__(self): return (NumberingInstance(n) for n in _core.numbering_items(self.doc.package._native))
    def __getitem__(self, ident): return NumberingInstance(_core.numbering_get(self.doc.package._native, int(ident)))
    def add(self, levels):
        "Create an abstract numbering definition and list instance from a sequence of `Level` objects."
        return NumberingInstance(_core.numbering_add(self.doc.package._native, list(levels)))
    def insert(self, entry):
        "Copy a w:abstractNum or w:num into this document and return its fresh numeric ID. References within the entry are unchanged."
        if not isinstance(entry, Element): entry = Tree(entry).root
        return _core.numbering_insert(self.doc.package._native, *entry._ref)

class NumberingInstance(_Definition):
    "Live `w:num` list instance referencing an abstract numbering definition."
    @property
    def definition(self): return Tree(self._native.xml)._element(self._native.definition)
    def apply(self, paragraph, level=0):
        "Apply this list instance at 0-based `level` to `paragraph` and return `paragraph`."
        self._native.apply(*paragraph._ref, level)
        return paragraph
    def restart(self, start=1, level=0):
        "Create a new `NumberingInstance` sharing the same definition but restarting `level` at `start`."
        return NumberingInstance(self._native.restart(start, level))

from ._core import Level  # noqa: E402
