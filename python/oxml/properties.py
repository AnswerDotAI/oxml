"Core WordprocessingML document metadata (`Document.properties`), backed by the native package."
# - order: 15
# - title: Document properties
from collections.abc import MutableMapping
from datetime import datetime
from . import _core
from ._dates import lexical

__all__ = ['Properties']

class _NativeMapping(MutableMapping):
    def __init__(self, doc): self._native = self._native_type(doc.package._native)
    def __getitem__(self, name): return self._native.get(name)
    def __delitem__(self, name): self._native.remove(name)
    def __iter__(self): return iter(self._native.keys())
    def __len__(self): return len(self._native.keys())
    def __repr__(self): return f'{type(self).__name__}({dict(self)})'

class Properties(_NativeMapping):
    "Mutable mapping of core properties (`title`, `creator`, `lastModifiedBy`, `created`); creates the part on first write and requires timezone-aware datetimes."
    _native_type = _core.NativeProperties
    def __setitem__(self, name, value): self._native.set(name, lexical(value) if isinstance(value, datetime) else value)
