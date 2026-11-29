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
"""## Documents and XML"""
from .document import Document, Package, Part
from .model import Tree, Element, w, namespaces, namespace_uris
from .build import E, XML, e, field
from .units import twips, half_points, eighth_points, emu
"""## Text, styles, and tables"""
from .text import Story, Range
from .paragraphs import split_paragraph, join_paragraphs
from .styles import Styles, Style
from .numbering import Numbering, NumberingInstance, Level
from .tables import Table
from .links import Bookmarks, Bookmark, Hyperlinks, Hyperlink, bookmark_name
from .footnotes import Footnotes, Footnote
"""## Comments, revisions, and comparison"""
from .comments import Comments, Comment
from .revisions import Revisions, Revision
from .compare import compare
from .importing import import_content

__all__ = ["__version__", "Document", "Package", "Part", "Tree", "Element", "w", "namespaces", "namespace_uris", "E", "XML", "e", "field",
           "twips", "half_points", "eighth_points", "emu", "Story", "Range", "split_paragraph", "join_paragraphs", "Styles", "Style",
           "Numbering", "NumberingInstance", "Level", "Table", "Bookmarks", "Bookmark", "Hyperlinks", "Hyperlink", "bookmark_name",
           "Footnotes", "Footnote", "Comments", "Comment", "Revisions", "Revision", "compare", "import_content"]
