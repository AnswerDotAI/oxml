"Find and apply paragraph, character, and table styles without stripping direct formatting (`Document.styles`)."
# - order: 6
# - title: Styles
from .build import _W, _children, _ensure_child, _unique, _unique_child

__all__ = ['Styles', 'Style']

_TARGETS = dict(paragraph=('p', 'pPr', 'pStyle'), character=('r', 'rPr', 'rStyle'), table=('tbl', 'tblPr', 'tblStyle'))

class Styles:
    "Live styles collection indexed by exact `styleId`; use `find` to search by stored display name."
    def __init__(self, doc): self.doc = doc
    def _styles(self):
        part = self.doc.part('StyleDefinitionsPart')
        return [] if part is None else _children(part.xml.root, 'style')
    def __iter__(self): return (Style(self.doc, el) for el in self._styles())
    def __getitem__(self, style_id):
        style = _unique([s for s in self if s.id == style_id], 'Multiple style IDs')
        if style is None: raise KeyError(style_id)
        return style
    def find(self, name, kind=None):
        "Find a style by stored display `name` (optionally filtered by `kind`: `'paragraph'`, `'character'`, or `'table'`), or return `None`."
        return _unique([s for s in self if s.name == name and (kind is None or s.kind == kind)], 'Multiple style names')

class Style:
    "Live handle to one style definition in `styles.xml`."
    def __init__(self, doc, element): self._doc, self.element = doc, element
    @property
    def id(self): return self.element.attribute(_W, 'styleId')
    @property
    def kind(self): return self.element.attribute(_W, 'type') or 'paragraph'
    @property
    def name(self):
        nm = _unique_child(self.element, 'name')
        return None if nm is None else nm.attribute(_W, 'val')
    def apply(self, element):
        "Apply this style reference to `element` while keeping existing direct formatting."
        self._doc.package.owner(element._tree.xml)
        kind, style_id = self.kind, self.id
        if not style_id: raise ValueError('Style has no styleId')
        if kind not in _TARGETS: raise ValueError('Style kind must be paragraph, character or table')
        target, props_tag, ref_tag = _TARGETS[kind]
        if element.qname != (_W, target): raise ValueError(f'{kind} style requires a w:{target}')
        ref = _ensure_child(_ensure_child(element, props_tag), ref_tag)
        if ref.attribute(_W, 'val') != style_id: ref.set_attribute(_W, 'val', style_id)
        return element
