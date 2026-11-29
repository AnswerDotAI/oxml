"""Create and structurally edit rectangular Word tables (`Table.add`, `Table(element)`).

Row and column indices are 0-based, column widths are positive integer twips, and `Story(cell)` reads or replaces text inside individual `w:tc` cells.
"""
# - order: 8
# - title: Tables
from . import _core
from .model import Tree

__all__ = ['Table']

class Table:
    "Live structural view over a rectangular `w:tbl` element; column edits affect every row."
    def __init__(self, element): self._native = _core.Table(element._tree.xml, element.node_id)
    @classmethod
    def add(cls, parent, values, widths, index=None):
        "Insert a rectangular text table into `parent`; `widths` are positive integer twips."
        result = cls.__new__(cls)
        result._native = _core.Table.add(parent._tree.xml, parent.node_id, [list(r) for r in values], list(widths), index)
        return result
    def _element(self, ident): return Tree._from_native(self._native.xml)._element(ident)
    @property
    def element(self): return self._element(self._native.node_id)
    @property
    def rows(self): return [self._element(i) for i in self._native.rows]
    def cells(self, row):
        "Return the live `w:tc` cell elements of 0-based `row`."
        return [self._element(i) for i in self._native.cells(row)]
    def insert_row(self, index, values=None):
        "Insert a row at 0-based `index` (optional cell strings `values`) and return its `w:tr` element."
        return self._element(self._native.insert_row(index, None if values is None else list(values)))
    def delete_row(self, index):
        "Delete the row at 0-based `index`."
        self._native.delete_row(index)
    def insert_column(self, index):
        "Insert a column at 0-based `index` across every row and return its new `w:tc` cells."
        return [self._element(i) for i in self._native.insert_column(index)]
    def delete_column(self, index):
        "Delete the column at 0-based `index` across every row."
        self._native.delete_column(index)
