"Anchor plain-text Word comments, nested replies, and resolution state (`Document.comments`)."
# - order: 11
# - title: Comments
from itertools import count
from ._dates import utc_timestamp
from .build import E, _W, _check_span, _children, _delete_marker, _end_pos, _int_val, _run_text, _story_parts, _unique, e
from .model import Tree, namespace_uris
from .text import Range, Story

__all__ = ['Comments', 'Comment']

_PART_NAMES = dict(comments='WordprocessingCommentsPart', ex='WordprocessingCommentsExPart',
    ids='WordprocessingCommentsIdsPart', ext='WordCommentsExtensiblePart')
_W14, _W15, _CID, _CEX, _MC = (namespace_uris[k] for k in ('w14', 'w15', 'w16cid', 'w16cex', 'mc'))
_E15, _ECID, _ECEX = E('w15', attr_ns='w15'), E('w16cid', attr_ns='w16cid'), E('w16cex', attr_ns='w16cex')
_ANCHORS = ('commentRangeStart', 'commentRangeEnd', 'commentReference')

def _last_p(el):
    ps = [d for d in el.elements() if d.qname == (_W, 'p')]
    return ps[-1] if ps else None

def _comment_key(el):
    p = _last_p(el)
    return (p.attribute(_W14, 'paraId') or '').upper() if p is not None else ''

def _is_done(val): return val in ('1', 'true', 'on')

def _anchored(el):
    if el.qname[0] != _W or el.qname[1] not in _ANCHORS: return None
    try: return _int_val(el.attribute(_W, 'id'), 'comment ID')
    except ValueError: return None

def _next_hex(values):
    used = set()
    for v in values:
        if '_' in v: raise ValueError('Invalid comment linkage ID')
        try: used.add(int(v, 16))
        except ValueError: raise ValueError('Invalid comment linkage ID') from None
    val = next(i for i in count(1) if i not in used)
    if val >= 0x80000000: raise ValueError('No available paragraph/durable ID')
    return f'{val:08X}'

def _set_para_id(p, value):
    prefix = p.set_attribute(_W14, 'paraId', value)
    ign = (p.attribute(_MC, 'Ignorable') or '').split()
    if prefix not in ign: p.set_attribute(_MC, 'Ignorable', ' '.join([*ign, prefix]))

def _comment_body(attrs, text, para_id):
    lines = text.split('\n')
    ps = [e.p(e.r(e.annotationRef()), _run_text(lines[0])), *(e.p(_run_text(line)) for line in lines[1:])]
    body = Tree(e.comment(*ps, **attrs)).root
    if para_id is not None: _set_para_id(body.children[-1], para_id)
    return body

class _Roots:
    def __init__(self, doc):
        self.doc = doc
        for attr, name in _PART_NAMES.items(): setattr(self, attr, p.xml if (p := doc.part(name)) is not None else None)
    def _values(self, trees, pairs):
        return [v for t in trees if t is not None for el in t.elements() for u, l in pairs if (v := el.attribute(u, l)) is not None]
    def para_ids(self):
        return self._values((self.comments, self.ex, self.ids, self.ext), ((_W14, 'paraId'), (_W15, 'paraId'), (_W15, 'paraIdParent'), (_CID, 'paraId')))
    def durable_ids(self): return self._values((self.ids, self.ext), ((_CID, 'durableId'), (_CEX, 'durableId')))
    def comment(self, key):
        if not key or self.comments is None: return None
        return _unique([c for c in _children(self.comments.root, 'comment') if _comment_key(c) == key], 'Ambiguous comment paragraph ID')
    def record(self, tree, uri, key, value):
        if not value or tree is None: return None
        target = value.upper()
        return _unique([c for c in tree.root.children if (c.attribute(uri, key) or '').upper() == target], f'Ambiguous {key}')
    def records(self, para_id):
        mapping = self.record(self.ids, _CID, 'paraId', para_id)
        if self.ids is not None:
            if mapping is None: raise ValueError('Comment has no durable-ID mapping')
            durable = mapping.attribute(_CID, 'durableId') or ''
        else: durable = ''
        self.record(self.ids, _CID, 'durableId', durable)
        ext = self.record(self.ext, _CEX, 'durableId', durable)
        if self.ext is not None and ext is None: raise ValueError('Comment has no extensible metadata record')
        return [rec for rec in (self.record(self.ex, _W15, 'paraId', para_id), mapping, ext) if rec is not None]
    def replies(self, key):
        if not key or self.ex is None: return []
        return [(c.attribute(_W15, 'paraId') or '').upper() for c in self.ex.root.children
            if (c.attribute(_W15, 'paraIdParent') or '').upper() == key]
    def append(self, attr, expr):
        if (tree := getattr(self, attr)) is None:
            tree = self.doc.part(_PART_NAMES[attr], create=True).xml
            setattr(self, attr, tree)
        return tree.root(expr)

class Comments:
    "Live comments indexed by numeric comment ID, not collection position."
    def __init__(self, doc): self.doc = doc
    def _anchors(self, ident):
        by_kind = {k: [] for k in _ANCHORS}
        for el in self.doc.main.xml.elements():
            if _anchored(el) == ident: by_kind[el.qname[1]].append(el)
        if any(len(v) != 1 for v in by_kind.values()): raise NotImplementedError('Reply needs one complete anchor in the main story')
        return by_kind['commentRangeStart'][0], by_kind['commentRangeEnd'][0]
    def _create(self, text, author, initials, date, parent=None):
        stamp = utc_timestamp(date)
        roots = _Roots(self.doc)
        if roots.ext is not None and roots.ids is None: raise ValueError('commentsExtensible is missing its commentsIds linkage')
        ids = {n for el in self.doc.main.xml.elements() if (n := _anchored(el)) is not None}
        if roots.comments is not None:
            for c in _children(roots.comments.root, 'comment'): ids.add(_int_val(c.attribute(_W, 'id'), 'comment ID'))
        ident = str(next(i for i in count(0) if i not in ids))
        parent_p = parent_pid = para_id = None
        assign_parent = False
        if parent is not None or any((roots.ex, roots.ids, roots.ext)):
            used = roots.para_ids()
            if parent is not None:
                parent_p, parent_pid, assign_parent = parent._linkage(roots, used)
                if not assign_parent: roots.records(parent_pid)
            para_id = _next_hex(used)
        body = _comment_body(dict(id=ident, author=author, initials=initials, date=stamp), text, para_id)
        pending = [('comments', body)]
        if para_id is not None:
            if parent is not None or roots.ex is not None:
                pending.append(('ex', _E15.commentEx(paraId=para_id, **({'paraIdParent': parent_pid} if parent_pid else {}))))
            if roots.ids is not None:
                durable = _next_hex(roots.durable_ids())
                pending.append(('ids', _ECID.commentId(paraId=para_id, durableId=durable)))
                if roots.ext is not None: pending.append(('ext', _ECEX.commentExtensible(durableId=durable, dateUtc=stamp)))
        if assign_parent: _set_para_id(parent_p, parent_pid)
        added = [roots.append(attr, expr) for attr, expr in pending]
        return Comment(self, added[0])
    def __iter__(self):
        part = self.doc.part(_PART_NAMES['comments'])
        return iter(()) if part is None else (Comment(self, c) for c in _children(part.xml.root, 'comment'))
    def __getitem__(self, ident):
        ident = int(ident)
        part = self.doc.part(_PART_NAMES['comments'])
        if part is None: raise KeyError(str(ident))
        el = _unique([c for c in _children(part.xml.root, 'comment') if _int_val(c.attribute(_W, 'id'), 'comment ID') == ident], 'Ambiguous comment ID')
        if el is None: raise KeyError(str(ident))
        return Comment(self, el)
    def add(self, range, text, author, *, initials='', date=None):
        "Anchor a new plain-text comment on main-story `range` (`date` must be timezone-aware if given)."
        main = self.doc.main.xml
        _check_span(main.xml, range, msg='Comment range must belong to this document main story')
        comment = self._create(text, author, initials, date)
        ident = str(comment.id)
        p_id, idx, _, runs = range._native.isolate(False)
        p = main._element(p_id)
        p(e.commentRangeStart(id=ident), index=idx)
        end_idx = _end_pos(main.xml, runs, idx + 1)
        p(e.commentRangeEnd(id=ident), index=end_idx)
        p(e.r(e.commentReference(id=ident)), index=end_idx + 1)
        return comment

class Comment:
    "Live handle to one Word comment or reply."
    def __init__(self, comments, element): self.comments, self.element = comments, element
    def _linkage(self, roots, used):
        p = _last_p(self.element)
        if p is None: raise NotImplementedError('Comment has no paragraph for modern linkage')
        if (pid := p.attribute(_W14, 'paraId')) is not None:
            roots.comment(pid.upper())
            return p, pid, False
        if roots.ids is not None: raise ValueError('Comment has incomplete paragraph/durable-ID linkage')
        pid = _next_hex(used)
        used.append(pid)
        return p, pid, True
    def _extended(self, roots):
        key = _comment_key(self.element)
        roots.comment(key)
        return roots.record(roots.ex, _W15, 'paraId', key)
    @property
    def id(self): return _int_val(self.element.attribute(_W, 'id'), 'comment ID')
    @property
    def author(self): return self.element.attribute(_W, 'author')
    @property
    def text(self): return Story(self.element).text
    @property
    def range(self):
        start, end = self.comments._anchors(self.id)
        return Range._from_native(self.comments.doc.story._native.marker_range(start.node_id, end.node_id), self.comments.doc.main.uri)
    @property
    def parent(self):
        roots = _Roots(self.comments.doc)
        rec = self._extended(roots)
        if rec is None or (key := rec.attribute(_W15, 'paraIdParent')) is None: return None
        el = roots.comment(key.upper())
        if el is None: raise ValueError('Comment parent paragraph does not exist')
        return Comment(self.comments, el)
    @property
    def replies(self):
        keys = set(_Roots(self.comments.doc).replies(_comment_key(self.element)))
        if not keys: return []
        return [Comment(self.comments, c) for c in _children(self.element._tree.root, 'comment') if _comment_key(c) in keys]
    @property
    def resolved(self):
        rec = self._extended(_Roots(self.comments.doc))
        return _is_done(rec.attribute(_W15, 'done')) if rec is not None else False
    def resolve(self, value=True):
        "Set resolved state to `value` and return `self`."
        roots = _Roots(self.comments.doc)
        rec = self._extended(roots)
        if bool(value) == (_is_done(rec.attribute(_W15, 'done')) if rec is not None else False): return self
        if rec is None:
            p, pid, assigned = self._linkage(roots, roots.para_ids())
            if assigned: _set_para_id(p, pid)
            rec = roots.append('ex', _E15.commentEx(paraId=pid))
        rec.set_attribute(_W15, 'done', '1' if value else '0')
        return self
    def reply(self, text, author, *, initials='', date=None):
        "Add a nested plain-text reply to this comment (`date` must be timezone-aware if given)."
        start, end = self.comments._anchors(self.id)
        reply = self.comments._create(text, author, initials, date, parent=self)
        rid = str(reply.id)
        start.parent(e.commentRangeStart(id=rid), index=start.index + 1)
        ep, ei = end.parent, end.index
        ep(e.commentRangeEnd(id=rid), index=ei)
        ep(e.r(e.commentReference(id=rid)), index=ei + 1)
        return reply
    def delete(self):
        "Delete this comment and its reply subtree, returning how many comments were removed."
        roots = _Roots(self.comments.doc)
        deleted, queue, to_delete = set(), [self.element], []
        for el in queue:
            ident, key = _int_val(el.attribute(_W, 'id'), 'comment ID'), _comment_key(el)
            if ident in deleted: raise ValueError('Cyclic or duplicate comment reply linkage')
            deleted.add(ident)
            roots.comment(key)
            for child_key in roots.replies(key):
                if (child := roots.comment(child_key)) is None: raise ValueError('Reply metadata has no comment body')
                queue.append(child)
            to_delete.extend([el, *roots.records(key)])
        main = self.comments.doc.main.xml
        for part in _story_parts(self.comments.doc.package):
            if part.xml.xml.same_state(main.xml): continue
            if any(_anchored(el) in deleted for el in part.xml.elements()):
                raise NotImplementedError('Comment anchors outside the main part are unsupported')
        for el in [el for el in main.elements() if _anchored(el) in deleted]: _delete_marker(el)
        for rec in to_delete: rec.delete()
        return len(deleted)
    def delete_thread(self):
        "Delete the entire thread containing this comment, returning how many comments were removed."
        cur, seen = self, set()
        while True:
            ident = cur.id
            if ident in seen: raise ValueError('Cyclic comment reply linkage')
            seen.add(ident)
            if (parent := cur.parent) is None: return cur.delete()
            cur = parent
