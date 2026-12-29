"""Manage bookmarks and internal or external hyperlinks (`Document.bookmarks`, `Document.hyperlinks`).

`Hyperlinks.link` builds a detached `w:hyperlink` while allocating one relationship per external URL.
"""
# - order: 9
# - title: Bookmarks and hyperlinks
from collections.abc import Iterable
from itertools import count
from . import _core
from .build import XML, _W, _canonical_rel, _check_span, _end_pos, _int_val, _unique, e
from .model import Element, Tree, namespace_uris
from .text import Range

__all__ = ['Bookmarks', 'Bookmark', 'Hyperlinks', 'Hyperlink', 'bookmark_name']

_R = namespace_uris['r']
_HYPERLINK = 'http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink'

def bookmark_name(text):
    "Turn any text into a Word-legal bookmark name (letter-leading, alphanumeric/underscore, at most 40 chars)."
    prefix = '' if text[:1].isalpha() else 'B'
    return (prefix + ''.join(c if c == '_' or c.isalnum() else '_' for c in text))[:40]

def _check_name(name):
    if not name or any(c.isspace() for c in name): raise ValueError('Bookmark name requires a nonempty string without whitespace')

def _editable_story(story):
    if story.view != 'current': raise NotImplementedError('Original text view is read-only')

def _check_story_span(story, span, anchor):
    _editable_story(story)
    _check_span(story.element._tree.xml, span, story.element.node_id, anchor)

def _inside(xml, root_id, node_id):
    cur = node_id
    while cur is not None:
        if cur == root_id: return
        cur = xml.parent(cur)
    raise ValueError('Target is outside this story')

def _flatten(items):
    for x in items:
        if x is None: continue
        if isinstance(x, (Element, XML)): yield x
        elif isinstance(x, Iterable) and not isinstance(x, (str, bytes)): yield from _flatten(x)
        else: raise TypeError('Expected an XML expression or Element')

class Bookmarks:
    "Live bookmarks anchored in one `Story`, indexed by bookmark name."
    def __init__(self, story): self.story = story
    def _visible(self):
        xml, view = self.story.element._tree.xml, self.story.view
        hidden = (_W, 'del' if view == 'current' else 'ins')
        def ok(el):
            cur = el.node_id
            while cur is not None:
                if xml.qname(cur) == hidden: return False
                cur = xml.parent(cur)
            return True
        return [el for el in self.story.element.elements() if el.qname == (_W, 'bookmarkStart') and ok(el)]
    def __iter__(self): return (Bookmark(self, el) for el in self._visible())
    def find(self, name):
        "Return the `Bookmark` named `name`, or `None` if absent."
        el = _unique([el for el in self._visible() if el.attribute(_W, 'name') == name], 'Ambiguous bookmark name')
        return None if el is None else Bookmark(self, el)
    def __getitem__(self, name):
        bookmark = self.find(name)
        if bookmark is None: raise KeyError(name)
        return bookmark
    def add(self, span, name):
        "Wrap `Range` `span` in a new bookmark named `name`."
        _check_story_span(self.story, span, True)
        _check_name(name)
        used = set()
        for el in self.story.element._tree.elements():
            if el.qname not in ((_W, 'bookmarkStart'), (_W, 'bookmarkEnd')): continue
            if el.attribute(_W, 'name') == name: raise ValueError('Bookmark name already exists')
            used.add(_int_val(el.attribute(_W, 'id'), 'bookmark ID'))
        ident = next(i for i in count(0) if i not in used)
        start = Tree(e.bookmarkStart(id=ident, name=name)).root
        p_id, idx, stop, _ = span._native.isolate(True)
        p = self.story.element._tree._element(p_id)
        p(e.bookmarkEnd(id=ident), index=stop)
        return Bookmark(self, p(start, index=idx))

class Bookmark:
    "Live view of one `w:bookmarkStart`/`w:bookmarkEnd` pair."
    def __init__(self, bookmarks, element): self.bookmarks, self.element = bookmarks, element
    @property
    def name(self): return self.element.attribute(_W, 'name')
    @property
    def id(self): return _int_val(self.element.attribute(_W, 'id'), 'bookmark ID')
    def _end(self):
        ident, starts, ends = self.id, [], []
        for el in self.bookmarks.story.element.elements():
            if el.qname not in ((_W, 'bookmarkStart'), (_W, 'bookmarkEnd')): continue
            if _int_val(el.attribute(_W, 'id'), 'bookmark ID') != ident: continue
            (starts if el.qname[1] == 'bookmarkStart' else ends).append(el)
        if len(starts) != 1: raise ValueError('Ambiguous bookmark ID')
        end = _unique(ends, 'Ambiguous bookmark end')
        if end is None: raise ValueError('Bookmark end is missing from this story')
        return end
    @property
    def range(self):
        return Range._from_native(self.bookmarks.story._native.marker_range(self.element.node_id, self._end().node_id), self.bookmarks.story.part_uri)
    def remove(self):
        "Remove the bookmark markers while keeping the bookmarked content."
        _editable_story(self.bookmarks.story)
        end = self._end()
        self.bookmarks.story._native.marker_range(self.element.node_id, end.node_id)
        end.delete()
        self.element.delete()

class Hyperlinks:
    "Live hyperlinks in one `Story`, managing external link relationships automatically."
    def __init__(self, package, story): self.package, self.story = package, story
    def _owner(self):
        uri = self.package.owner(self.story.element._tree.xml)
        if self.story.part_uri is not None and self.package.resolve_part(self.story.part_uri) != uri:
            raise ValueError('Story does not belong to the claimed package part')
        return uri
    def _find_external(self, uri, target):
        return next((r['id'] for r in self.package.relationships(uri)
            if _canonical_rel(r['type']) == _HYPERLINK and r['target_mode'] == 'External' and r['target'] == target), None)
    def _external_rel(self, uri, target):
        return self._find_external(uri, target) or self.package.add_relationship(uri, _HYPERLINK, target, 'External')
    def _references(self, ident): return self.story.element._tree.xml.count_attribute_value(ident)
    def _release(self, uri, rel):
        if rel is not None and _canonical_rel(rel['type']) == _HYPERLINK and self._references(rel['id']) == 0:
            self.package.remove_relationship(uri, rel['id'])
    def _shell(self, target, part_uri=None):
        if not target: raise ValueError('Hyperlink target requires a nonempty string')
        if target.startswith('#'):
            _check_name(target[1:])
            return e.hyperlink(anchor=target[1:])
        uri = self.package.resolve_part(part_uri) if part_uri is not None else self._owner()
        return e.hyperlink(r__id=self._external_rel(uri, target))
    def __iter__(self):
        self._owner()
        return (Hyperlink(self, el) for el in self.story.element.elements() if el.qname == (_W, 'hyperlink'))
    def add(self, span, target):
        "Wrap `Range` `span` in a hyperlink to `#bookmark` or external URL `target`."
        _check_story_span(self.story, span, False)
        if span.start == span.end: raise ValueError('A hyperlink requires a nonempty text range')
        self._owner()
        link_expr = self._shell(target)
        p_id, idx, _, runs = span._native.isolate(False)
        xml = self.story.element._tree.xml
        selected = xml.children(p_id)[idx:_end_pos(xml, runs, idx)]
        link_id = xml.attach_xml(p_id, link_expr.bytes(), idx)
        for i, cid in enumerate(selected): xml.move_node(cid, link_id, i)
        return Hyperlink(self, self.story.element._tree._element(link_id))
    def link(self, target, *children, part_uri=None):
        "Build a detached `w:hyperlink` around `children`: a `#bookmark` anchor, or a URL whose relationship is allocated once per part."
        root = Tree(e.hyperlink()).root
        for i, child in enumerate(_flatten(children)): root(child, index=i)
        if not target: raise ValueError('Hyperlink target requires a nonempty string')
        if target.startswith('#'):
            _check_name(target[1:])
            root.set_attribute(_W, 'anchor', target[1:])
        else:
            uri = self.package.resolve_part(part_uri) if part_uri is not None else self._owner()
            root.set_attribute(_R, 'id', self._external_rel(uri, target))
        return root

class Hyperlink:
    "Live view of one `w:hyperlink` element."
    def __init__(self, hyperlinks, element): self.hyperlinks, self.element = hyperlinks, element
    def _rel(self):
        rid = self.element.attribute(_R, 'id')
        if rid is None: return None
        uri = self.hyperlinks._owner()
        return next((r for r in self.hyperlinks.package.relationships(uri) if r['id'] == rid), None)
    @property
    def anchor(self):
        "Target bookmark name (without `#`) for internal links, or `None` for external links."
        return self.element.attribute(_W, 'anchor')
    @property
    def text(self): return self.hyperlinks.story._native.element_text(self.element.node_id)
    @property
    def target(self):
        "Link target (`#bookmark` for internal links, or external URL); assigning retargets the link."
        rel = self._rel()
        if rel is None:
            if self.element.attribute(_R, 'id') is not None: raise KeyError('Hyperlink relationship is missing')
            return None if (a := self.anchor) is None else f'#{a}'
        if _canonical_rel(rel['type']) != _HYPERLINK: raise ValueError('Hyperlink ID references a different relationship type')
        if rel['target_mode'] == 'External': return rel['target']
        base = self.hyperlinks.package.relationship_target(self.hyperlinks._owner(), rel['target'])
        _, sep, frag = rel['target'].partition('#')
        return f'{base}#{frag}' if sep else base
    @target.setter
    def target(self, value):
        _editable_story(self.hyperlinks.story)
        if not value: raise ValueError('Hyperlink target requires a nonempty string')
        uri = self.hyperlinks._owner()
        prev = self._rel()
        if value.startswith('#'):
            _check_name(value[1:])
            self.element.set_attribute(_W, 'anchor', value[1:])
            self.element.remove_attribute(_R, 'id')
        else:
            rid = self.hyperlinks._find_external(uri, value)
            if rid is None:
                if prev is not None and _canonical_rel(prev['type']) == _HYPERLINK and prev['target_mode'] == 'External' and self.hyperlinks._references(prev['id']) == 1:
                    if any(c.isspace() for c in value): raise ValueError('Invalid relationship type or target')
                    Tree(e.hyperlink(val=value))
                    self.hyperlinks.package.remove_relationship(uri, prev['id'])
                    rid = self.hyperlinks.package.add_relationship(uri, prev['type'], value, 'External', prev['id'])
                else: rid = self.hyperlinks._external_rel(uri, value)
            self.element.set_attribute(_R, 'id', rid)
            self.element.remove_attribute(_W, 'anchor')
        self.hyperlinks._release(uri, prev)
    def remove(self):
        "Unwrap this hyperlink element while keeping its inner content."
        _editable_story(self.hyperlinks.story)
        uri = self.hyperlinks._owner()
        rel = self._rel()
        xml = self.element._tree.xml
        _inside(xml, self.hyperlinks.story.element.node_id, self.element.node_id)
        parent = self.element.parent
        if parent is None or parent.qname != (_W, 'p'): raise NotImplementedError('Only direct paragraph hyperlinks can be unwrapped')
        _core.check_context(*parent._ref)
        idx = self.element.index
        for offset, cid in enumerate(xml.children(self.element.node_id)): xml.move_node(cid, parent.node_id, idx + offset)
        self.element.delete()
        self.hyperlinks._release(uri, rel)
