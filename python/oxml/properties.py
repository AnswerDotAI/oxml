"Core WordprocessingML document metadata (`Document.properties`), backed by the native package."
# - order: 15
# - title: Document properties
from collections.abc import MutableMapping
from datetime import datetime
from . import _core
from ._dates import lexical

__all__ = ['Properties']

class Properties(MutableMapping):
    "Mutable mapping of core properties (`title`, `creator`, `lastModifiedBy`, `created`); creates the part on first write and requires timezone-aware datetimes."
    def __init__(self, doc): self._native = _core.NativeProperties(doc.package._native)
    def __getitem__(self, name): return self._native.get(name)
    def __setitem__(self, name, value): self._native.set(name, lexical(value) if isinstance(value, datetime) else value)
    def __delitem__(self, name): self._native.remove(name)
    def __iter__(self): return iter(self._native.keys())
    def __len__(self): return len(self._native.keys())
    def __repr__(self): return f'Properties({dict(self)})'
