"Flat WordprocessingML document settings (`Document.settings`) over `w:val` children of `w:settings`."
# - order: 16
# - title: Document settings
from collections.abc import MutableMapping
from . import _core
from .build import _W, _ensure_child, _unique_child

__all__ = ['Settings']

def _is_flat(name):
    try:
        _core.check_setting(name)
        return True
    except (KeyError, NotImplementedError): return False

class Settings(MutableMapping):
    "Flat document settings by local name; schema-defined on/off values read as `bool`, others as `str`."
    def __init__(self, doc): self.doc = doc
    def _part(self, create=False): return self.doc.part('DocumentSettingsPart', create=create)
    def _get(self, name):
        kind = _core.check_setting(name)
        part = self._part()
        if part is None or (child := _unique_child(part.xml.root, name)) is None: raise KeyError(name)
        return kind, child
    def _keys(self):
        part = self._part()
        if part is None: return []
        return [c.qname[1] for c in part.xml.root.children if c.qname[0] == _W and _is_flat(c.qname[1])]
    @property
    def root(self):
        "Live `w:settings` element, created on first use, for settings with children of their own."
        return self._part(True).xml.root
    def __getitem__(self, name):
        kind, child = self._get(name)
        val = child.attribute(_W, 'val')
        if val is None:
            if kind == 'OnOffValue': return True
            raise ValueError(f'Missing {name}/@w:val')
        _core.check_setting(name, val, False)
        if kind == 'OnOffValue': return val in ('true', '1', 'on')
        if kind == 'BooleanValue': return val.strip(' \t\n\r') in ('true', '1')
        return val
    def __setitem__(self, name, value):
        kind = _core.check_setting(name)
        if isinstance(value, bool):
            if kind not in ('OnOffValue', 'BooleanValue'): raise ValueError(f'{name} is not an on/off setting')
            bare, text = value and kind == 'OnOffValue', 'true' if value else 'false'
        else: bare, text = False, str(value)
        _core.check_setting(name, text, True)
        child = _ensure_child(self.root, name)
        if bare: child.remove_attribute(_W, 'val')
        else: child.set_attribute(_W, 'val', text)
    def __delitem__(self, name): self._get(name)[1].delete()
    def __iter__(self): return iter(self._keys())
    def __len__(self): return len(self._keys())
    def __repr__(self): return f'Settings({dict(self)})'
