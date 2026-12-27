"""Namespace-bound XML expression builders (`E`, `e`) and Word simple fields (`field`).

`e` is an `E('w', attr_ns='w')` factory that builds detached WordprocessingML `XML` expressions (`e.p(...)`, `e.tcW(type='dxa', w=2400)`). Instantiate `E('a')` or `E(ns=bindings)` for other namespaces.

```{python}
assert b'<w:jc w:val="center"' in e.p(e.pPr(e.jc(val='center')), e.r(e.t('Title'))).bytes()
```
"""
# - order: 3
# - title: Building XML and fields
from functools import cache
from fastcore.xml import E as _E, XML as _XML
from . import _core
from .model import Element, Tree, namespace_uris

__all__ = ['XML', 'E', 'e', 'field']

def _bytes(value):
    if isinstance(value, (Element, _XML)): return value.bytes()
    raise TypeError('Expected an XML expression or Element')

class _Snapshot(_XML):
    def __init__(self, element):
        self.children = ()
        self._data = str(element)
    def _render(self, inherited, output): output.append(self._data)

class XML(_XML):
    "Detached XML expression that accepts snapshots of live `Element` instances as children."
    def _child(self, child): return _Snapshot(child) if isinstance(child, Element) else super()._child(child)
    @property
    def qname(self):
        "The same (namespace URI, local name) pair as on a live element."
        prefix,_,name = self.tag.rpartition(':')
        return self.ns[prefix],name
    def bytes(self):
        "Serialize to UTF-8 XML bytes for insertion into a live tree, declaring every namespace binding."
        return self.render({}).encode('utf-8')

@cache
def _onoff(): return set(_core.on_off_attributes())

class E(_E):
    "Namespace-aware XML factory with SDK prefixes; on/off-only `val` attributes take booleans as `'on'`/`'off'`."
    _node_cls = XML
    def _namespace(self, prefix):
        if prefix not in self._ns and prefix in namespace_uris: return namespace_uris[prefix]
        return super()._namespace(prefix)
    def attr_value(self, tag, name, value):
        if isinstance(value, bool) and (tag, name) in _onoff(): return 'on' if value else 'off'
        return super().attr_value(tag, name, value)

e = E('w', attr_ns='w')

def field(instr, text, rpr=None):
    "Build a dirty Word simple field (`w:fldSimple`) with instruction `instr`, cached result `text`, and optional `w:rPr` `rpr`."
    return Tree(_core.field(instr, text, None if rpr is None else _bytes(rpr))).root
