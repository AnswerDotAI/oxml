"Create, inspect, and delete Word footnotes and reference marks (`Document.footnotes`); owns IDs, separators, and cleanup."
# - order: 10
# - title: Footnotes
from .build import _W, _check_span, _children, _delete_marker, _end_pos, _ensure_child, _int_val, _story_parts, _unique_child, e
from .model import Tree
from .text import Story

__all__ = ['Footnotes', 'Footnote']

_FN_TEXT = ('FootnoteText', 'footnote text', 'paragraph', 'Normal',
    (e.pPr(e.spacing(after=0, line=240, lineRule='auto')), e.rPr(e.sz(val=20), e.szCs(val=20))))
_FN_REF = ('FootnoteReference', 'footnote reference', 'character', 'DefaultParagraphFont', (e.rPr(e.vertAlign(val='superscript')),))
_DEFAULT_STYLES = (_FN_TEXT, _FN_REF)

def _style_paragraph(p, first):
    ppr = _ensure_child(p, 'pPr')
    if _unique_child(ppr, 'pStyle') is None: ppr(e.pStyle(val='FootnoteText'))
    if first:
        idx = ppr.index + 1
        p(e.r(e.rPr(e.rStyle(val='FootnoteReference')), e.footnoteRef()), index=idx)
        p(e.r(e.t(' ', xml__space='preserve')), index=idx + 1)

class Footnotes:
    "Live footnotes indexed by numeric ID; `add` references live text and `create` builds a note for a detached reference run."
    def __init__(self, doc): self.doc = doc
    def _ensure_styles(self):
        have = {s.id for s in self.doc.styles}
        for sid, display, kind, base, body in _DEFAULT_STYLES:
            if sid in have: continue
            based_on = e.basedOn(val=base) if base in have else None
            root = self.doc.part('StyleDefinitionsPart', create=True).xml.root
            root(e.style(e.name(val=display), based_on, *body, type=kind, styleId=sid))
            have.add(sid)
    def _part(self, create=False):
        part = self.doc.part('FootnotesPart', create=create)
        if part is None: return None
        if create:
            root = part.xml.root
            for kind, sid in (('separator', -1), ('continuationSeparator', 0)):
                if not any(c.attribute(_W, 'type') == kind for c in _children(root, 'footnote')):
                    root(e.footnote(e.p(e.pPr(e.spacing(after=0, line=240, lineRule='auto')), e.r(e(kind))), type=kind, id=sid))
        return part
    def __iter__(self):
        part = self._part()
        if part is None: return iter(())
        return (Footnote(self, c) for c in _children(part.xml.root, 'footnote') if c.attribute(_W, 'type') in (None, 'normal'))
    def __getitem__(self, ident):
        ident = int(ident)
        for note in self:
            if note.id == ident: return note
        raise KeyError(f'No footnote with id {ident}')
    def create(self, content):
        "Create a footnote holding `content` (plain string or block expressions); attach `note.reference()` where its mark belongs."
        if isinstance(content, str): content = [e.p(e.r(e.t(content, xml__space='preserve')))]
        note = Tree(e.footnote()).root
        for i, block in enumerate(content): note(block, index=i)
        if not note.children or note.children[0].qname != (_W, 'p'): note(e.p(), index=0)
        for i, block in enumerate(note.children):
            if block.qname == (_W, 'p'): _style_paragraph(block, i == 0)
        self._ensure_styles()
        root = self._part(True).xml.root
        ids = [0]
        for c in _children(root, 'footnote'):
            try: ids.append(_int_val(c.attribute(_W, 'id'), 'footnote ID'))
            except ValueError: pass
        note.set_attribute(_W, 'id', str(max(ids) + 1))
        return Footnote(self, root(note))
    def add(self, span, content):
        "Create a footnote holding `content` and insert its reference mark immediately after live `Range` `span`."
        main = self.doc.main.xml
        _check_span(main.xml, span, msg='Footnote references belong in the main document story')
        note = self.create(content)
        ref = note.reference()
        p_id, idx, _, runs = span._native.isolate(False)
        main._element(p_id)(ref, index=_end_pos(main.xml, runs, idx))
        return note

class Footnote:
    "Live handle to one footnote in `footnotes.xml`."
    def __init__(self, footnotes, element): self.footnotes, self.element = footnotes, element
    @property
    def id(self): return _int_val(self.element.attribute(_W, 'id'), 'footnote ID')
    @property
    def text(self):
        t = Story(self.element).text
        return t[1:] if t.startswith(' ') else t
    def reference(self):
        "Return a detached `w:r` run carrying this footnote's reference mark."
        return Tree(e.r(e.rPr(e.rStyle(val='FootnoteReference')), e.footnoteReference(id=self.id))).root
    def delete(self):
        "Remove the footnote and every run referencing it, returning how many references were removed."
        ident, removed = str(self.id), 0
        for part in _story_parts(self.footnotes.doc.package):
            refs = [el for el in part.xml.elements() if el.qname == (_W, 'footnoteReference') and el.attribute(_W, 'id') == ident]
            for ref in refs: _delete_marker(ref)
            removed += len(refs)
        self.element.delete()
        return removed
