"""Live XML trees, typed schema element views, namespace registries, and validation reports.

Query live nodes with `Tree.elements`, `Tree.count`, `Element.elements`, and `Element.child` using typed classes from `w` or `namespaces`. Calling a live `Element` (`body(e.p(...))`) attaches an expression or copies a live `Element` in Open XML schema order (pass `index=n` for an explicit slot). Invalid XML, stale node IDs, or bad indices raise `ValueError`.
"""
# - order: 2
# - title: XML trees and elements
import json, keyword
from collections import Counter
from enum import Enum
from functools import cache
from types import MappingProxyType
from fastcore.basics import camel2snake
from fastcore.xml import XML as _Expression
from . import _core

__all__ = ['Element', 'Tree', 'Report', 'w', 'namespaces', 'namespace_uris']

class _Namespace:
    def __init__(self, prefix): self._prefix = prefix
    def __getattr__(self, name):
        if name.startswith('_') or not (hit := _core.facade_lookup(self._prefix, name)):
            raise AttributeError(f'Namespace {self._prefix!r} has no attribute {name!r}')
        cls = _get_type(hit[1]) if hit[0] else _get_enum(hit[1])
        setattr(self, name, cls)
        return cls
    def __dir__(self): return _core.facade_names(self._prefix)
    def __repr__(self): return f'namespace({self._prefix!r})'

namespace_uris = _core.namespace_bindings()
namespaces = {prefix: _Namespace(prefix) for prefix in namespace_uris}
w = namespaces['w']

def _attr_name(name):
    key = camel2snake(name)
    return key+'_' if keyword.iskeyword(key) or key in vars(Element) else key

def _freeze(value):
    if isinstance(value, dict): return MappingProxyType({k: _freeze(v) for k, v in value.items()})
    if isinstance(value, list): return tuple(_freeze(v) for v in value)
    return value

class Element:
    "Live nominal view of one native XML element; all views share the owning tree's state."
    __slots__ = ('_tree', '_id')
    type_id = None

    def __init__(self, tree, node_id): self._tree, self._id = tree, node_id

    @property
    def node_id(self):
        _core.check_element_type(self._tree.xml, self._id, self.type_id)
        return self._id
    @property
    def _ref(self): return self._tree.xml, self.node_id
    @property
    def raw(self):
        "Immutable snapshot of this element's native JSON representation."
        return _freeze(json.loads(self._tree.xml.node(self.node_id)))
    @property
    def qname(self):
        "`(namespace_uri, local_name)` tuple for this element."
        return self._tree.xml.qname(self.node_id)
    @property
    def children(self): return [self._tree._element(i) for i in self._tree.xml.element_children(self.node_id)]
    @property
    def parent(self):
        parent = self._tree.xml.parent(self.node_id)
        return None if parent is None else self._tree._element(parent)
    @property
    def text(self): return self._tree.xml.text(self.node_id)
    @property
    def index(self):
        "0-based child index of this element within its parent."
        return self._tree.xml.position(self.node_id)[1]

    def attribute(self, uri, local): return self._tree.xml.attribute(self.node_id, uri, local)

    def set_attribute(self, uri, local, value, prefix=None):
        "Set an attribute; an unbound `uri` is declared with `prefix`, or else with the SDK's prefix for it."
        if prefix or not uri: return self._tree.xml.set_attribute(self.node_id, uri, local, value, prefix)
        self._tree.xml.set_attribute_ns(self.node_id, uri, local, value)

    def remove_attribute(self, uri, local): self._tree.xml.remove_attribute(self.node_id, uri, local)
    def insert_xml(self, index, data):
        "Parse raw XML `data` and insert the resulting elements at child `index`, returning their live views."
        return self._tree._elements(self._tree.xml.insert_xml(self.node_id, index, data))
    def append_xml(self, data): return self.insert_xml(self._tree.xml.child_count(self.node_id), data)

    def __call__(self, expression, *, index=None):
        "Attach an expression or copy an element; uses schema order unless `index` is explicit."
        if not isinstance(expression, (_Expression, Element)): raise TypeError('Expected an XML expression or Element')
        if isinstance(expression, Element): ident = self._tree.xml.attach_element(self.node_id, *expression._ref, index)
        else: ident = self._tree.xml.attach_xml(self.node_id, expression.bytes(), index)
        return self._tree._element(ident)

    def elements(self, cls=None):
        "Yield strict descendant elements in document order, filtered to typed class `cls` when given."
        return (self._tree._element(i) for i in _core.elements_of_type(self._tree.xml, cls and cls.type_id, self.node_id))

    def child(self, cls):
        "Return the single direct child of type `cls`, or `None`; raises `ValueError` if more than one exists."
        ident = _core.child_of_type(*self._ref, cls.type_id)
        return None if ident is None else self._tree._element(ident)

    def reorder(self, deep=False):
        "Sort direct children (and every rankable descendant when `deep=True`) into Open XML schema order."
        _core.reorder_children(*self._ref, deep)

    def replace(self, data):
        "Replace this element in its parent with parsed XML `data`, returning the new live elements."
        return self._tree._elements(self._tree.xml.replace_node(self.node_id, data))

    def copy_to(self, parent, index=None):
        "Copy this XML subtree into `parent` without remapping package relationships or document-wide IDs."
        if index is None: index = parent._tree.xml.child_count(parent.node_id)
        return parent._tree._element(self._tree.xml.copy_to(self.node_id, *parent._ref, index))

    def move_to(self, parent, index):
        "Move this element to child `index` of `parent`."
        self._tree.xml.move_to(self.node_id, *parent._ref, index)
    def delete(self): self._tree.xml.delete(self.node_id)
    def bytes(self): return self._tree.xml.subtree_bytes(self.node_id)
    def __str__(self): return self.bytes().decode()
    def __repr__(self): return f'{type(self).__name__}(node_id={self.node_id})'

def _value_property():
    def get(self): return self.text
    def set(self, value): self._tree.xml.set_text(self.node_id, value)
    return property(get, set)

def _property(name, value_type):
    def get(self):
        value = _core.typed_attribute(self._tree.xml, self._id, self.type_id, name)
        if value is None: return None
        return value == 'true' if value_type is bool else value_type(value)
    def set(self, value):
        if not isinstance(value, value_type) or value_type is int and isinstance(value, bool): raise TypeError(f'expected {value_type.__name__}')
        lexical = value.value if isinstance(value, Enum) else ('true' if value else 'false') if value_type is bool else str(value)
        _core.set_typed_attribute(self._tree.xml, self._id, self.type_id, name, lexical)
    return property(get, set)

def _attribute_type(kind):
    if kind in ('BooleanValue', 'OnOffValue'): return bool
    if kind in ('Int16Value', 'Int32Value', 'Int64Value', 'IntegerValue', 'UInt16Value', 'UInt32Value', 'UInt64Value', 'ByteValue', 'SByteValue'): return int
    if kind.startswith('EnumValue<'): return _get_enum(kind[len('EnumValue<'):-1])
    return str

@cache
def _get_enum(full_name):
    name, members = _core.facade_enum(full_name)
    return Enum(name, dict(members), type=str)

@cache
def _get_type(type_id):
    info = type_id and _core.facade_type(type_id)
    if not info: return Element
    name, is_text, props = info
    attrs = {_attr_name(n): _property(n, _attribute_type(k)) for n, k in props}
    attrs.update(type_id=type_id, __module__=__name__, __slots__=())
    if is_text: attrs['value'] = _value_property()
    return type(name, (Element,), attrs)

class _Definition:
    def __init__(self, native): self._native = native
    @property
    def element(self): return Tree(self._native.xml)._element(self._native.node_id)
    @property
    def id(self): return self._native.id

class Tree:
    "Live Python view of one native XML tree, standalone or owned by a package part."
    def __init__(self, data):
        if isinstance(data, _Expression): data = data.bytes()
        self.xml = data if isinstance(data, _core.Xml) else _core.Xml(data)

    def _element(self, index): return _get_type(_core.element_type(self.xml, index))(self, index)
    def _elements(self, ids): return [self._element(i) for i in ids if self.xml.is_element(i)]
    @property
    def root(self): return self._element(self.xml.root)

    def elements(self, cls=Element):
        "Yield elements in document order (including the root), filtered to typed class `cls`."
        ids = self.xml.element_ids() if cls is Element else _core.elements_of_type(self.xml, cls.type_id)
        return (self._element(i) for i in ids)

    def count(self, cls=Element):
        "Count matching elements (including the root) without constructing Python views."
        return _core.count_elements(self.xml, cls.type_id)

    def validate(
        self,
        target:str='Microsoft365',        # Office version target for schema rules
        dependencies:dict=None,           # Auxiliary named trees (e.g. styles or numbering)
        part_uri:str='',                  # Part URI recorded on reported issues
        *,
        relationships=None,               # Optional relationship list for cross-part checks
        complete_dependencies:bool=False, # Treat `dependencies` as exhaustive?
    ):
        "Validate this standalone XML tree against Open XML schema rules."
        native = {name: tree.xml for name, tree in (dependencies or {}).items()}
        report = json.loads(_core.analyze(self.xml, target, native, relationships, complete_dependencies))
        for issue in report['issues']: issue.update(part_uri=part_uri, target=target)
        return Report(report)

    def bytes(self): return self.xml.bytes()

class Report(dict):
    "Validation report keyed like the native JSON (`'issues'`, `'coverage'`); its repr leads with the issue count and tallies gaps by family."
    def __repr__(self):
        def tally(items, key): return ', '.join(f'{k} {n}' for k, n in Counter(map(key, items)).most_common())
        issues, coverage = self['issues'], self['coverage']
        gaps = coverage['gaps']
        parts = [f"{len(issues)} issues" + (f" ({tally(issues, lambda i: i['category'])})" if issues else '')]
        parts.append(f"{len(gaps)} gaps" + (f" ({tally(gaps, lambda g: g.split(':')[0])})" if gaps else ''))
        parts.append(f"{coverage['schema_nodes_checked']} schema nodes and {coverage['semantic_checks']} semantic checks")
        if coverage['skipped_regions']: parts.append(f"{len(coverage['skipped_regions'])} skipped regions")
        return 'Report: ' + '; '.join(parts)
