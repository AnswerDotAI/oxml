"""Create and structurally edit rectangular Word tables (`Table.add`, `Table(element)`).

Row and column indices are 0-based, column widths are positive integer twips, and `Story(cell)` reads or replaces text inside individual `w:tc` cells.
"""
# - order: 8
# - title: Tables
from . import _core
from .build import _W, _children, _run_text, e
from .model import Element, Tree, namespace_uris

__all__ = ['Table']

_W14 = namespace_uris['w14']
_CONTAINERS = {'body', 'hdr', 'ftr', 'footnote', 'endnote', 'comment', 'tc'}
_MERGED = {'gridSpan', 'vMerge', 'hMerge', 'gridBefore', 'gridAfter'}
_MARKERS = {'bookmarkStart', 'bookmarkEnd', 'commentRangeStart', 'commentRangeEnd', 'commentReference'}

def _cell_expr(template, value):
    tc_prs = _children(template, 'tcPr') if template is not None else []
    p_tpl = next(iter(_children(template, 'p')), None) if template is not None else None
    p_prs = _children(p_tpl, 'pPr') if p_tpl is not None else []
    r_tpl = next(iter(_children(p_tpl, 'r')), None) if p_tpl is not None else None
    r_prs = _children(r_tpl, 'rPr') if r_tpl is not None else []
    return e.tc(*tc_prs, *(e.p(*p_prs, _run_text(line, *r_prs)) for line in value.split('\n')))

def _check_removal(elements):
    for el in elements:
        if any(d.qname[0] == _W and d.qname[1] in _MARKERS for d in el.elements()):
            raise NotImplementedError('Remove or relocate bookmarks/comments before deleting their table cells')

class Table:
    "Live structural view over a rectangular `w:tbl` element; column edits affect every row."
    def __init__(self, element):
        if not isinstance(element, Element) or element.qname != (_W, 'tbl'): raise ValueError('Table requires a live w:tbl Element')
        self.element = element
    @classmethod
    def add(cls, parent, values, widths, index=None):
        "Insert a rectangular text table into `parent`; `widths` are positive integer twips."
        values, widths = [list(r) for r in values], list(widths)
        if not widths or any(isinstance(w, bool) or not isinstance(w, int) or w <= 0 for w in widths):
            raise ValueError('Widths require positive integer twips')
        if not values or any(len(r) != len(widths) for r in values): raise ValueError('Rows must match the nonempty column grid')
        if parent.qname[0] != _W or parent.qname[1] not in _CONTAINERS: raise ValueError('Expected a block-content container')
        tbl = e.tbl(e.tblPr(), e.tblGrid(*(e.gridCol(w=w) for w in widths)), *(e.tr(*(_cell_expr(None, v) for v in row)) for row in values))
        if index is None and parent.qname == (_W, 'tc') and parent.children and parent.children[-1].qname == (_W, 'p'):
            index = parent.children[-1].index
        return cls(parent(tbl, index=index))
    def _grid(self):
        el = self.element
        children = el.children
        grids, rows = [c for c in children if c.qname == (_W, 'tblGrid')], [c for c in children if c.qname == (_W, 'tr')]
        if len(grids) != 1 or not rows: raise NotImplementedError('Table needs one grid and at least one row')
        cols = grids[0].children
        if not cols or any(c.qname != (_W, 'gridCol') for c in cols): raise NotImplementedError('Unsupported table grid')
        if any(c.qname[0] != _W or c.qname[1] not in ('tblPr', 'tblGrid', 'tr') for c in children):
            raise NotImplementedError('Table contains unsupported structural children')
        for row in rows:
            rc = row.children
            cells = [c for c in rc if c.qname == (_W, 'tc')]
            if len(cells) != len(cols) or any(c.qname[0] != _W or c.qname[1] not in ('trPr', 'tc') for c in rc):
                raise NotImplementedError('Only rectangular tables are supported')
            props = [c for c in rc if c.qname == (_W, 'trPr')] + [p for c in cells for p in _children(c, 'tcPr')]
            if any(d.qname[0] == _W and d.qname[1] in _MERGED for p in props for d in p.children):
                raise NotImplementedError('Merged or offset cells require explicit grid editing')
        if _core.has_revisions(*el._ref): raise NotImplementedError('Revised tables require explicit acceptance/rejection first')
        return grids[0], cols, rows
    @property
    def rows(self): return _children(self.element, 'tr')
    def cells(self, row):
        "Return the live `w:tc` cell elements of 0-based `row`."
        return _children(self.rows[row], 'tc')
    def insert_row(self, index, values=None):
        "Insert a row at 0-based `index` (optional cell strings `values`) and return its `w:tr` element."
        _, _, rows = self._grid()
        if index < 0 or index > len(rows): raise IndexError(str(index))
        tpl = rows[min(index, len(rows) - 1)]
        cells = _children(tpl, 'tc')
        values = [''] * len(cells) if values is None else list(values)
        if len(values) != len(cells): raise ValueError('Row values must match the column grid')
        row = Tree(e.tr(*_children(tpl, 'trPr'), *(_cell_expr(c, v) for c, v in zip(cells, values)))).root
        raw = tpl.raw
        for (uri, local, val), prefix in zip(raw['attributes'], raw['attribute_prefixes']):
            if (uri, local) not in ((_W14, 'paraId'), (_W14, 'textId')): row.set_attribute(uri, local, val, prefix or None)
        return self.element(row, index=tpl.index + int(index == len(rows)))
    def delete_row(self, index):
        "Delete the row at 0-based `index`."
        _, _, rows = self._grid()
        if len(rows) == 1: raise ValueError('Delete the table element to remove its last row')
        row = rows[index]
        _check_removal([row])
        row.delete()
    def insert_column(self, index):
        "Insert a column at 0-based `index` across every row and return its new `w:tc` cells."
        grid, cols, rows = self._grid()
        if index < 0 or index > len(cols): raise IndexError(str(index))
        adj, after = min(index, len(cols) - 1), int(index == len(cols))
        tpl_cells = [_children(r, 'tc')[adj] for r in rows]
        new_cells = [Tree(_cell_expr(c, '')).root for c in tpl_cells]
        cols[adj].copy_to(grid, cols[adj].index + after)
        return [r(nc, index=c.index + after) for r, c, nc in zip(rows, tpl_cells, new_cells)]
    def delete_column(self, index):
        "Delete the column at 0-based `index` across every row."
        _, cols, rows = self._grid()
        if len(cols) == 1: raise ValueError('Delete the table element to remove its last column')
        col = cols[index]
        cells = [_children(r, 'tc')[index] for r in rows]
        _check_removal(cells)
        for c in cells: c.delete()
        col.delete()
