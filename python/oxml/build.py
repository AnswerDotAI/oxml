"""Namespace-bound XML expression builders (`E`, `e`) and Word simple fields (`field`).

`e` is an `E('w', attr_ns='w')` factory that builds detached WordprocessingML `XML` expressions (`e.p(...)`, `e.tcW(type='dxa', w=2400)`). Instantiate `E('a')` or `E(ns=bindings)` for other namespaces.

```{python}
assert b'<w:jc w:val="center"' in e.p(e.pPr(e.jc(val='center')), e.r(e.t('Title'))).bytes()
```
"""
# - order: 3
# - title: Building XML and fields
import re
from functools import cache
from fastcore.xml import E as _E, XML as _XML
from . import _core
from .model import Element, Tree, namespace_uris

__all__ = ['XML', 'E', 'e', 'field']

_W = namespace_uris['w']
_STRICT_REL = 'http://purl.oclc.org/ooxml/officeDocument/relationships/'
_OFFICE_REL = 'http://schemas.openxmlformats.org/officeDocument/2006/relationships/'

def _bytes(value):
    if isinstance(value, (Element, _XML)): return value.bytes()
    raise TypeError('Expected an XML expression or Element')

def _unique(items, msg):
    if len(items) > 1: raise ValueError(msg)
    return items[0] if items else None

def _children(parent, local, uri=_W): return [c for c in parent.children if c.qname == (uri, local)]
def _unique_child(parent, local, uri=_W): return _unique(_children(parent, local, uri), f'Multiple {local} elements')
def _ensure_child(parent, local): return c if (c := _unique_child(parent, local)) is not None else parent(e(local))

def _int_val(val, label='ID'):
    if val is None or '_' in val: raise ValueError(f'Invalid {label}')
    try: return int(val.strip(' \t\n\r'))
    except ValueError: raise ValueError(f'Invalid {label}') from None

def _canonical_rel(kind): return _OFFICE_REL + kind[len(_STRICT_REL):] if kind.startswith(_STRICT_REL) else kind
def _story_parts(pkg): return list({p.uri: p for p, _ in _core.package_stories(pkg)}.values())

def _check_span(story_xml, span, root_id=None, anchor=False, msg='Range belongs to another XML tree'):
    if not story_xml.same_state(span._native.story.xml): raise ValueError(msg)
    span._native.check_edit(root_id, anchor)

def _end_pos(xml, runs, fallback): return xml.position(runs[-1])[1] + 1 if runs else fallback

def _delete_marker(el):
    parent, xml = el.parent, el._tree.xml
    if parent is not None and parent.qname == (_W, 'r') and not any(
        cid != el.node_id and not (xml.is_element(cid) and xml.qname(cid) == (_W, 'rPr')) for cid in xml.children(parent.node_id)):
        parent.delete()
    else: el.delete()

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

def _run_text(text, *prefix):
    if '\n' in text or '\r' in text: raise NotImplementedError('Paragraph insertion/joining is unsupported; use \\v for a line break')
    parts = list(prefix)
    for seg in re.split(r'(\t|\x0b)', text):
        if seg == '\t': parts.append(e.tab())
        elif seg == '\x0b': parts.append(e.br())
        elif seg: parts.append(e.t(seg, xml__space='preserve'))
    return e.r(*parts)

def field(instr, text, rpr=None):
    "Build a dirty Word simple field (`w:fldSimple`) with instruction `instr`, cached result `text`, and optional `w:rPr` `rpr`."
    props = ()
    if rpr is not None:
        parsed = Tree(_bytes(rpr)).root
        if parsed.qname != (_W, 'rPr'): raise ValueError('Field formatting requires w:rPr')
        props = (parsed,)
    return Tree(e.fldSimple(_run_text(text, *props), instr=f' {instr.strip()} ', dirty='true')).root
