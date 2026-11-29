"Native schema validation checks over live documents, modern comment metadata, and MS-DOCX extensions."
from pathlib import Path
from oxml import Document, Tree, e, w

FIXTURES = Path(__file__).parent/'fixtures'
W = 'http://schemas.openxmlformats.org/wordprocessingml/2006/main'

def test_live_document_schema_constraints_and_preservation():
    doc = Document.new()
    body = next(doc.main.xml.elements(w.Body))
    paragraph = body(e.p(e.pPr(e.ind(left='720')), e.r(e.t('Clause'))))
    original = doc.bytes()
    assert not doc.validate()['issues'] and doc.bytes() == original
    ind = next(doc.main.xml.elements(w.Indentation))
    ind.set_attribute(W, 'left', 'banana')
    assert any(i['node'] == ind.node_id and i['actual'] == 'banana' for i in doc.validate()['issues'])
    ind.set_attribute(W, 'left', '720')
    paragraph.append_xml(b'<w:bogusElement/>')
    assert any(i['rule_id'] == 'child-particle' for i in doc.validate()['issues'])

def test_modern_comment_metadata_validation():
    doc = Document.open(FIXTURES/'reviews/libreoffice/CommentReply.docx')
    original = doc.bytes()
    metadata = doc.part('WordprocessingCommentsExPart').xml
    assert not metadata.validate()['issues'] and doc.bytes() == original
    comment = metadata.root.children[0]
    comment.set_attribute(comment.qname[0], 'paraId', 'not-hex')
    assert any(i['actual'] == 'not-hex' for i in doc.validate()['issues'])

def test_mc_branch_selection_keeps_unknown_content():
    xml = (f'<w:document xmlns:w="{W}" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" '
           'xmlns:x="urn:unknown" mc:Ignorable="x"><w:body><mc:AlternateContent><mc:Choice Requires="x">'
           '<w:bogus/></mc:Choice><mc:Fallback><w:p/></mc:Fallback></mc:AlternateContent><x:keep/></w:body></w:document>').encode()
    tree = Tree(xml)
    assert not tree.validate()['issues'] and tree.bytes() == xml

def test_boolean_element_text_is_not_an_integer():
    tree = Tree(b'<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties"><SharedDoc>false</SharedDoc></Properties>')
    assert not tree.validate()['issues']
    tree.root.children[0].value = 'banana'
    assert tree.validate()['issues']

def test_modern_extension_validates_nested_w16cei_attributes():
    tree = Tree(b'<cex:commentsExtensible xmlns:cex="http://schemas.microsoft.com/office/word/2018/wordml/cex" '
                b'xmlns:w16="http://schemas.microsoft.com/office/word/2018/wordml" xmlns:cei="http://schemas.microsoft.com/office/word/2026/wordml/cei">'
                b'<cex:extLst><w16:ext w16:uri="urn:test"><cei:commentEntityInfo cei:entityType="-1"/></w16:ext></cex:extLst></cex:commentsExtensible>')
    assert any(i['actual'] == '-1' for i in tree.validate()['issues'])
    good = Tree(b'<cex:commentsExtensible xmlns:cex="http://schemas.microsoft.com/office/word/2018/wordml/cex" '
                b'xmlns:w16="http://schemas.microsoft.com/office/word/2018/wordml" xmlns:cei="http://schemas.microsoft.com/office/word/2026/wordml/cei">'
                b'<cex:extLst><w16:ext w16:uri="urn:test"><cei:commentEntityInfo cei:entityType="1"/></w16:ext></cex:extLst></cex:commentsExtensible>')
    assert not good.validate()['issues']
