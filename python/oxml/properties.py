"Core WordprocessingML document metadata (`Document.properties`), backed by the package."
# - order: 15
# - title: Document properties
from collections.abc import MutableMapping
from datetime import datetime
from . import _core
from ._dates import lexical
from .build import E, _unique_child
from .model import Tree, namespace_uris

__all__ = ['Properties']

_XSI = 'http://www.w3.org/2001/XMLSchema-instance'
_PREFIX = {k: p for p, ks in (('dc', 'title subject creator description identifier language'),
    ('cp', 'keywords category contentStatus contentType lastModifiedBy lastPrinted revision version'),
    ('dcterms', 'created modified')) for k in ks.split()}

def _prefix(name):
    if name not in _PREFIX: raise KeyError(f'Unknown core property {name}')
    return _PREFIX[name]

class Properties(MutableMapping):
    "Mutable mapping of core properties (`title`, `creator`, `lastModifiedBy`, `created`); creates the part on first write and requires timezone-aware datetimes."
    def __init__(self, doc): self.doc = doc
    def _part(self, create=False): return _core.declared_part(self.doc.package, 'CoreFilePropertiesPart', create, '/')
    def _get(self, name):
        uri = namespace_uris[_prefix(name)]
        part = self._part()
        if part is None or (child := _unique_child(part.xml.root, name, uri)) is None: raise KeyError(name)
        return child
    def _keys(self):
        part = self._part()
        if part is None: return []
        return [c.qname[1] for c in part.xml.root.children
            if (p := _PREFIX.get(c.qname[1])) and c.qname[0] == namespace_uris[p]]
    def __getitem__(self, name): return self._get(name).text
    def __setitem__(self, name, value):
        prefix = _prefix(name)
        uri = namespace_uris[prefix]
        if isinstance(value, datetime): value = lexical(value)
        if not isinstance(value, str): raise TypeError('Property value must be str or datetime')
        part = self._part()
        if part is not None and (child := _unique_child(part.xml.root, name, uri)) is not None:
            child._tree.xml.set_text(child.node_id, value)
            if prefix == 'dcterms':
                child._tree.xml.declare_namespace(child.node_id, 'dcterms', uri)
                child.set_attribute(_XSI, 'type', 'dcterms:W3CDTF', 'xsi')
            return
        attrs = {'xsi__type': 'dcterms:W3CDTF'} if prefix == 'dcterms' else {}
        data = Tree(E(prefix, ns={'xsi': _XSI})(name, value, **attrs)).bytes()
        (part or self._part(True)).xml.root.append_xml(data)
    def __delitem__(self, name): self._get(name).delete()
    def __iter__(self): return iter(self._keys())
    def __len__(self): return len(self._keys())
    def __repr__(self): return f'Properties({dict(self)})'
