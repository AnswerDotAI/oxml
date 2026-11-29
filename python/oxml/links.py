"""Manage bookmarks, cross-reference `REF` fields, and internal or external hyperlinks (`Document.bookmarks`, `Document.hyperlinks`).

`Bookmarks.ref` and `Bookmark.ref` emit detached dirty Word `REF` fields, and `Hyperlinks.link` builds a detached `w:hyperlink` while allocating one relationship per external URL.
"""
# - order: 9
# - title: Bookmarks and hyperlinks
from fastcore.xml import _xml_flatten
from . import _core
from .build import _bytes
from .model import Tree
from .text import Range

__all__ = ['Bookmarks', 'Bookmark', 'Hyperlinks', 'Hyperlink', 'bookmark_name']

class Bookmarks:
    "Live bookmarks anchored in one `Story`, indexed by bookmark name."
    def __init__(self, story): self.story, self._native = story, _core.NativeBookmarks(story._native)
    def __iter__(self): return (Bookmark(self, native) for native in self._native.items())
    def find(self, name):
        "Return the `Bookmark` named `name`, or `None` if absent."
        native = self._native.find(name)
        return None if native is None else Bookmark(self, native)
    def __getitem__(self, name):
        bookmark = self.find(name)
        if bookmark is None: raise KeyError(name)
        return bookmark
    def add(self, span, name):
        "Wrap `Range` `span` in a new bookmark named `name`."
        return Bookmark(self, self._native.add(span._native, name))
    def ref(self, name, text=None, switches=''):
        "Build a detached dirty `REF` field for bookmark `name`, which need not exist yet when `text` supplies the cached result."
        return Tree._from_native(self._native.reference(name, text, switches)).root

class Bookmark:
    "Live view of one `w:bookmarkStart`/`w:bookmarkEnd` pair."
    def __init__(self, bookmarks, native): self.bookmarks, self._native = bookmarks, native
    @property
    def element(self): return Tree._from_native(self._native.xml)._element(self._native.element_id)
    @property
    def name(self): return self._native.name
    @property
    def id(self): return self._native.id
    @property
    def range(self): return Range._from_native(self._native.range, self.bookmarks.story.part_uri)
    def remove(self):
        "Remove the bookmark markers while keeping the bookmarked content."
        self._native.remove()
    def ref(self, text=None, switches=''):
        r"Build a detached dirty `REF` field showing `text` (default: bookmarked text) with optional switches such as `\w \h`."
        return Tree._from_native(self._native.reference(text, switches)).root

class Hyperlinks:
    "Live hyperlinks in one `Story`, managing external link relationships automatically."
    def __init__(self, package, story):
        self.package, self.story = package, story
        self._native = _core.NativeHyperlinks(package._native, story._native, story.part_uri)
    def __iter__(self): return (Hyperlink(self, native) for native in self._native.items())
    def add(self, span, target):
        "Wrap `Range` `span` in a hyperlink to `#bookmark` or external URL `target`."
        return Hyperlink(self, self._native.add(span._native, target))
    def link(self, target, *children, part_uri=None):
        "Build a detached `w:hyperlink` around `children`: a `#bookmark` anchor, or a URL whose relationship is allocated once per part."
        return Tree._from_native(self._native.build(target, [_bytes(c) for c in _xml_flatten(children)], part_uri)).root

class Hyperlink:
    "Live view of one `w:hyperlink` element."
    def __init__(self, hyperlinks, native): self.hyperlinks, self._native = hyperlinks, native
    @property
    def element(self): return Tree._from_native(self._native.xml)._element(self._native.element_id)
    @property
    def anchor(self):
        "Target bookmark name (without `#`) for internal links, or `None` for external links."
        return self._native.anchor
    @property
    def text(self): return self._native.text
    @property
    def target(self):
        "Link target (`#bookmark` for internal links, or external URL); assigning retargets the link."
        return self._native.target
    @target.setter
    def target(self, value): self._native.target = value
    def remove(self):
        "Unwrap this hyperlink element while keeping its inner content."
        self._native.remove()

"""## Helpers"""
from ._core import bookmark_name  # noqa: E402
