"Create and apply Word multilevel numbering definitions and list instances (`Document.numbering`); reuse an instance to continue a list or `restart` it."
# - order: 7
# - title: Numbering and lists
from dataclasses import dataclass
from functools import cache
from .build import _W, _children, _ensure_child, _int_val, _unique, _unique_child, e
from .model import Element, Tree, w

__all__ = ['Numbering', 'NumberingInstance', 'Level']

_I32_MAX = 2**31 - 1

@cache
def _number_formats(): return {m.value for m in w.NumberFormatValues}

def _check_int(value, label, maximum=_I32_MAX):
    if isinstance(value, bool) or not isinstance(value, int) or not (0 <= value <= maximum):
        raise ValueError(f'{label} must be an integer between 0 and {maximum}')

def _num_attr(el, attr):
    if (v := el.attribute(_W, attr)) is None: raise ValueError(f'Missing {attr}')
    return _int_val(v, attr)

def _find_id(parent, local, attr, value):
    return _unique([c for c in _children(parent, local) if _num_attr(c, attr) == value], f'Multiple {local} IDs')

def _next_id(root, local, attr, start):
    used = {_num_attr(c, attr) for c in _children(root, local) if c.attribute(_W, attr) is not None}
    while start in used: start += 1
    _check_int(start, attr)
    return start

def _assign_number(root, entry, tag):
    attr = f'{tag}Id'
    ident = _next_id(root, tag, attr, int(tag == 'num'))
    entry.set_attribute(_W, attr, str(ident))
    if entry.attribute(_W, 'durableId') is not None: entry.set_attribute(_W, 'durableId', str(_next_id(root, tag, 'durableId', 1)))
    return ident

@dataclass
class Level:
    "Configuration for one level of a multilevel list (`Numbering.add`)."
    format: str = 'decimal'
    text: str | None = None
    start: int = 1
    indent: int | None = None
    hanging: int = 360
    restart: int | None = None

    def _expr(self, index):
        if self.format not in _number_formats(): raise ValueError('Unknown numbering format')
        indent = 720 * (index + 1) if self.indent is None else self.indent
        for label, value in (('start', self.start), ('indent', indent), ('hanging', self.hanging)): _check_int(value, label)
        if self.restart is not None: _check_int(self.restart, 'restart', index)
        label = ('•' if self.format == 'bullet' else f'%{index + 1}.') if self.text is None else self.text
        ppr = e.pPr(e.tabs(e.tab(val='num', pos=indent)), e.ind(left=indent, hanging=self.hanging))
        restart = e.lvlRestart(val=self.restart) if self.restart is not None else None
        return e.lvl(e.start(val=self.start), e.numFmt(val=self.format), restart, e.lvlText(val=label), e.lvlJc(val='left'), ppr, ilvl=index)

class Numbering:
    "Live numbering instances indexed by numeric `numId`."
    def __init__(self, doc): self.doc = doc
    def _part(self, create=False): return self.doc.part('NumberingDefinitionsPart', create=create)
    def __iter__(self):
        part = self._part()
        return iter(()) if part is None else (NumberingInstance(self.doc, c) for c in _children(part.xml.root, 'num'))
    def __getitem__(self, ident):
        ident = int(ident)
        part = self._part()
        if part is None or (el := _find_id(part.xml.root, 'num', 'numId', ident)) is None: raise KeyError(str(ident))
        return NumberingInstance(self.doc, el)
    def add(self, levels):
        "Create an abstract numbering definition and list instance from a sequence of `Level` objects."
        levels = list(levels)
        if not (1 <= len(levels) <= 9): raise ValueError('Numbering needs 1–9 Level values')
        kind = 'singleLevel' if len(levels) == 1 else 'multilevel'
        abstract = Tree(e.abstractNum(e.multiLevelType(val=kind), *(lvl._expr(i) for i, lvl in enumerate(levels)))).root
        part = self._part()
        if part is not None:
            abstract_id = _next_id(part.xml.root, 'abstractNum', 'abstractNumId', 0)
            num_id = _next_id(part.xml.root, 'num', 'numId', 1)
        else:
            part = self._part(True)
            abstract_id, num_id = 0, 1
        abstract.set_attribute(_W, 'abstractNumId', str(abstract_id))
        root = part.xml.root
        root(abstract)
        return NumberingInstance(self.doc, root(e.num(e.abstractNumId(val=abstract_id), numId=num_id)))
    def insert(self, entry):
        "Copy a w:abstractNum or w:num into this document and return its fresh numeric ID. References within the entry are unchanged."
        copy = Tree(entry.bytes() if isinstance(entry, Element) else entry).root
        if copy.qname not in ((_W, 'abstractNum'), (_W, 'num')): raise ValueError('Expected w:abstractNum or w:num')
        root = self._part(True).xml.root
        ident = _assign_number(root, copy, copy.qname[1])
        root(copy)
        return ident

class NumberingInstance:
    "Live `w:num` list instance referencing an abstract numbering definition."
    def __init__(self, doc, element): self._doc, self.element = doc, element
    @property
    def id(self): return _num_attr(self.element, 'numId')
    @property
    def definition(self):
        ref = _unique_child(self.element, 'abstractNumId')
        if ref is None: raise ValueError('Numbering instance has no abstractNumId')
        defn = _find_id(self.element.parent, 'abstractNum', 'abstractNumId', _num_attr(ref, 'val'))
        if defn is None: raise ValueError('Abstract numbering definition does not exist')
        return defn
    def _check_level(self, level):
        _check_int(level, 'level', 8)
        if (ov := _find_id(self.element, 'lvlOverride', 'ilvl', level)) is not None and _unique_child(ov, 'lvl') is not None: return
        defn = self.definition
        if _find_id(defn, 'lvl', 'ilvl', level) is not None: return
        if _unique_child(defn, 'numStyleLink') is not None: raise NotImplementedError('Linked numbering styles are not resolved')
        raise ValueError('Level is not defined by this numbering instance')
    def apply(self, paragraph, level=0):
        "Apply this list instance at 0-based `level` to `paragraph` and return `paragraph`."
        self._doc.package.owner(paragraph._tree.xml)
        self._check_level(level)
        ident = self.id
        if paragraph.qname != (_W, 'p'): raise ValueError('Numbering requires a paragraph')
        if (ppr := _unique_child(paragraph, 'pPr')) is not None and (numpr := _unique_child(ppr, 'numPr')) is not None:
            _unique_child(numpr, 'ilvl')
            _unique_child(numpr, 'numId')
        numpr = _ensure_child(_ensure_child(paragraph, 'pPr'), 'numPr')
        for local, val in (('ilvl', str(level)), ('numId', str(ident))):
            el = _ensure_child(numpr, local)
            if el.attribute(_W, 'val') != val: el.set_attribute(_W, 'val', val)
        return paragraph
    def restart(self, start=1, level=0):
        "Create a new `NumberingInstance` sharing the same definition but restarting `level` at `start`."
        _check_int(start, 'start')
        self._check_level(level)
        copy = Tree(self.element.bytes()).root
        ov = _find_id(copy, 'lvlOverride', 'ilvl', level)
        if ov is None: ov = copy(e.lvlOverride(ilvl=level))
        so = _ensure_child(ov, 'startOverride')
        so.set_attribute(_W, 'val', str(start))
        root = self.element.parent
        _assign_number(root, copy, 'num')
        return NumberingInstance(self._doc, root(copy))
