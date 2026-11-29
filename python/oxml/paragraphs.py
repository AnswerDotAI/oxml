"Split and join adjacent Word paragraphs within one immediate container."
# - order: 5
# - title: Paragraph editing
from . import _core

__all__ = ['split_paragraph', 'join_paragraphs']

def split_paragraph(paragraph, offset):
    "Split `paragraph` at Unicode code-point `offset`, returning `(new_left, original_right)`."
    ids = _core.split(paragraph._tree.xml, paragraph.node_id, offset)
    return tuple(paragraph._tree._element(id) for id in ids)

def join_paragraphs(first, second):
    "Join adjacent paragraphs `first` and `second`, retaining `second` and its paragraph properties."
    if not first._tree.xml.same_state(second._tree.xml): raise ValueError('Paragraphs belong to different XML trees')
    return first._tree._element(_core.join_pair(first._tree.xml, first.node_id, second.node_id))
