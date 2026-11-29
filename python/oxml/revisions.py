"""Record, inspect, accept, and reject Word tracked changes (`Document.revisions`, `Revisions(story)`).

Bulk `accept_all` and `reject_all` refuse unsupported revision families rather than silently skipping them.

```{python}
from oxml import Document, e, w
doc = Document.new()
next(doc.main.xml.elements(w.Body))(e.p(e.r(e.t('fourteen days'))))
doc.revisions.replace(doc.story.find('fourteen days'), 'twenty-one days', author='Drafter')
doc.revisions.reject_all()
assert doc.story.text == 'fourteen days'
```
"""
# - order: 12
# - title: Tracked changes
from . import _core
from ._dates import lexical
from .build import _bytes
from .model import namespace_uris
from .text import Range, Story

__all__ = ['Revisions', 'Revision']
_W = namespace_uris['w']

class Revisions:
    "Inspect and edit tracked changes in one `Story`; unsupported revision families are refused."
    def __init__(self, story):
        if not isinstance(story, Story): raise TypeError('Revisions requires a Story')
        self.story = story
    def __iter__(self):
        tree = self.story.element._tree
        return (Revision(tree._element(id)) for id in _core.revision_ids(self.story._native))
    def replace(self, span, text, *, author, date=None):
        "Record a tracked text replacement over `span` (`date` must be timezone-aware if given)."
        if not isinstance(span, Range): raise TypeError('Expected a text Range')
        ids = _core.revisions_replace(self.story._native, span._native, text, author, lexical(date))
        return tuple(Revision(self.story.element._tree._element(id)) for id in ids)
    def format(self, target, properties, *, author, date=None):
        "Apply direct `w:rPr`/`w:pPr` `properties` to `target` while recording previous properties as a tracked change."
        if not self.story.element._tree.xml.same_state(target._tree.xml): raise ValueError('Target is outside this story')
        id = _core.revisions_format(self.story._native, target.node_id, _bytes(properties), author, lexical(date))
        return Revision(target._tree._element(id))
    def accept_all(self):
        "Accept all tracked changes in the story and return the count applied; refuses unsupported revision families."
        return _core.revisions_apply(self.story._native, True)
    def reject_all(self):
        "Reject all tracked changes in the story and return the count applied; refuses unsupported revision families."
        return _core.revisions_apply(self.story._native, False)

class Revision:
    "Live view of one tracked change (`w:ins`, `w:del`, `w:rPrChange`, `w:pPrChange`); accepting or rejecting consumes its element."
    def __init__(self, element): self.element = element
    @property
    def kind(self): return self.element.qname[1]
    @property
    def id(self): return self.element.attribute(_W, 'id')
    @property
    def author(self): return self.element.attribute(_W, 'author')
    @property
    def date(self): return self.element.attribute(_W, 'date')
    @property
    def text(self): return _core.revision_info(self.element._tree.xml, self.element.node_id)[0]
    @property
    def is_boundary(self):
        r"True when this revision records a tracked paragraph-break insertion or deletion (`text == '\n'`)."
        return _core.revision_info(self.element._tree.xml, self.element.node_id)[1]
    @property
    def previous(self):
        "Previous `w:rPr` or `w:pPr` element recorded on a property-change revision."
        ids = _core.revision_properties(self.element._tree.xml, self.element.node_id)
        return self.element._tree._element(ids[1])
    @property
    def current(self):
        "Current `w:rPr` or `w:pPr` element for a property-change revision."
        ids = _core.revision_properties(self.element._tree.xml, self.element.node_id)
        return self.element._tree._element(ids[0])
    def accept(self):
        "Accept this revision in place, consuming its element."
        _core.revision_apply(self.element._tree.xml, self.element.node_id, True)
    def reject(self):
        "Reject this revision in place, consuming its element."
        _core.revision_apply(self.element._tree.xml, self.element.node_id, False)
