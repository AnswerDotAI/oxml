"Compare two Word documents and produce a redlined document with tracked changes."
# - order: 13
# - title: Document comparison
from . import _core
from ._dates import lexical
from .document import Document, Package

__all__ = ['compare']

def compare(original, revised, *, author, date=None):
    "Return a new redlined `Document` marking body-text and direct-formatting diffs as tracked changes without modifying either input (`date` must be timezone-aware if given); changed opaque content raises `ValueError`."
    native = _core.compare(original.package._native, revised.package._native, author, lexical(date))
    return Document(Package._from_native(native))
