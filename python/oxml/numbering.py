"Create and apply Word multilevel numbering definitions and list instances (`Document.numbering`); reuse an instance to continue a list or `restart` it."
# - order: 7
# - title: Numbering and lists
from . import _core
from .model import Tree

__all__ = ['Numbering', 'NumberingInstance', 'Level']

class Numbering:
    "Live numbering instances indexed by numeric `numId`."
    def __init__(self, doc): self.doc = doc
    def __iter__(self): return (NumberingInstance(self, n) for n in _core.numbering_items(self.doc.package._native))
    def __getitem__(self, ident): return NumberingInstance(self, _core.numbering_get(self.doc.package._native, int(ident)))
    def add(self, levels):
        "Create an abstract numbering definition and list instance from a sequence of `Level` objects."
        return NumberingInstance(self, _core.numbering_add(self.doc.package._native, list(levels)))

class NumberingInstance:
    "Live `w:num` list instance referencing an abstract numbering definition."
    def __init__(self, numbering, native): self.numbering, self._native = numbering, native
    @property
    def element(self): return Tree._from_native(self._native.xml)._element(self._native.node_id)
    @property
    def id(self): return self._native.id
    @property
    def definition(self): return Tree._from_native(self._native.xml)._element(self._native.definition)
    def apply(self, paragraph, level=0):
        "Apply this list instance at 0-based `level` to `paragraph` and return `paragraph`."
        self._native.apply(paragraph._tree.xml, paragraph.node_id, level)
        return paragraph
    def restart(self, start=1, level=0):
        "Create a new `NumberingInstance` sharing the same definition but restarting `level` at `start`."
        return NumberingInstance(self.numbering, self._native.restart(start, level))

from ._core import Level  # noqa: E402
