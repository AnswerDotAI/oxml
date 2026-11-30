r"""Create, edit, validate, and save Word `.docx` files from Python without .NET or Microsoft Office.

`oxml` wraps a Rust Open XML core behind thin Python views. Unchanged saves return the original package bytes verbatim, and edited saves retain untouched parts; call `doc.validate()` after editing to check relationships, part roots, and Open XML schema constraints.

```{python}
doc = Document.new()
body = next(doc.main.xml.elements(w.Body))
body(e.p(e.r(e.t('Hello, Word.'))))(e.pPr(e.jc(val='center')))
assert not doc.validate()['issues']
```
"""
from ._core import __version__
from .document import *
from .model import *
from .build import *
from .units import *
from .text import *
from .paragraphs import *
from .styles import *
from .numbering import *
from .tables import *
from .links import *
from .footnotes import *
from .comments import *
from .revisions import *
from .compare import *
from .importing import *
