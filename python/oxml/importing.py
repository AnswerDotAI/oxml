"Import paragraphs and tables from one Word document into another with their explicit dependencies."
# - order: 14
# - title: Importing content
from . import _core
from .model import Element

__all__ = ['import_content']

def import_content(source, elements, destination, parent, index=None):
    "Copy `elements` (paragraph/table or sequence) from `source` into `parent` in `destination` with styles, numbering, images, links, and complete bookmarks, returning the inserted live `Element`s; keeps destination defaults."
    if isinstance(elements, Element): elements = [elements]
    selected = [(element._tree.xml, element.node_id) for element in elements]
    ids = _core.import_content(source.package._native, selected, destination.package._native, parent._tree.xml, parent.node_id, index)
    return [parent._tree._element(node_id) for node_id in ids]
