"Flat WordprocessingML document settings (`Document.settings`) over `w:val` children of `w:settings`."
# - order: 16
# - title: Document settings
from .properties import _NativeMapping
from . import _core
from .model import Tree

__all__ = ['Settings']

class Settings(_NativeMapping):
    "Flat document settings by local name; schema-defined on/off values read as `bool`, others as `str`."
    _native_type = _core.NativeSettings
    @property
    def root(self):
        "Live `w:settings` element, created on first use, for settings with children of their own."
        return Tree(self._native.root).root
    def __setitem__(self, name, value): self._native.set(name, value if isinstance(value, bool) else str(value))
