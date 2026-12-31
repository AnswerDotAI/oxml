"""Comparison endpoints for text, paragraph, formatting, table, field, hyperlink and bookmark changes.

Unlike upstream PowerTools' compare-again sanity checks, endpoint expectations use independent XML.
"""
from datetime import datetime, timezone
from pathlib import Path
import xml.etree.ElementTree as ET
import pytest
from oxml import Document, e, field, Story, compare, namespace_uris, w
from oxml.links import Bookmarks
from corpus_helpers import parts

W = f"{{{namespace_uris['w']}}}"
DATE = datetime(2026, 1, 2, tzinfo=timezone.utc)

def checked_compare(before, after, **kwargs):
    result = compare(before, after, author='Reviewer', **kwargs)
    assert Story(result.main.xml.root, view='original').text == before.story.text
    assert result.story.text == after.story.text
    return result

def paragraph(*runs, align='left'):
    return e.p(e.pPr(e.jc(val=align)),
               (e.r(e.rPr(e(style)) if style else None, e.t(text)) for text, style in runs))

def document(*children):
    doc = Document.new()
    body = next(doc.main.xml.elements(w.Body))
    for child in children: body(child)
    return doc

def endpoint(doc):
    controls = {W+'tab':'\t', W+'br':'\v'}
    def run_chars(run):
        fmt = tuple((c.tag, tuple(sorted(c.attrib.items()))) for c in run.findall(W+'rPr/*'))
        for node in run:
            text = (node.text or '') if node.tag==W+'t' else controls.get(node.tag, '')
            for char in text: yield char, fmt
    def para(p):
        chars = tuple(x for run in p.findall(W+'r') for x in run_chars(run))
        jc = p.find(W+'pPr/'+W+'jc')
        return chars, None if jc is None else jc.get(W+'val')
    return [para(p) for p in ET.fromstring(doc.main.read_bytes()).findall(W+'body/'+W+'p')]

def check_endpoint(result, before, after, accept):
    if accept: result.revisions.accept_all()
    else: result.revisions.reject_all()
    assert endpoint(result) == endpoint(after if accept else before)
    assert not list(result.revisions)

@pytest.mark.parametrize('accept', [False, True])
def test_text_and_formatting_endpoints_preserve_equal_and_opaque_regions(accept):
    table = e.tbl(e.tr(e.tc(e.p(e.r(e.t('Opaque table'))))))
    before = document(paragraph(('Préavis: ', ''), ('four', 'b'), ('teen', 'i'), (' days.', '')), table,
                      paragraph(('A unchanged Z', '')))
    after = document(paragraph(('Préavis: ', 'i'), ('thir', 'b'), ('ty', 'i'), (' days!', ''), align='right'), table,
                     paragraph(('B unchanged Y', '')))
    original, revised = parts(before), parts(after)
    result = checked_compare(before, after, date=DATE)
    first = ET.fromstring(result.main.read_bytes()).find(W+'body/'+W+'p')
    assert [''.join(r.itertext()) for r in first.findall(W+'del')] == ['fourteen', '.']
    assert [''.join(r.itertext()) for r in first.findall(W+'ins')] == ['thirty', '!']
    changes = list(result.revisions)
    assert {'ins', 'del', 'rPrChange', 'pPrChange'} <= {r.kind for r in changes}
    assert all(r.author == 'Reviewer' and r.date == '2026-01-02T00:00:00Z' for r in changes)
    assert parts(before) == original and parts(after) == revised
    assert {n: p for n, p in parts(result).items() if n != 'word/document.xml'} == {
        n: p for n, p in original.items() if n != 'word/document.xml'}
    result = Document.from_bytes(result.bytes())
    check_endpoint(result, before, after, accept)
    root = ET.fromstring(result.main.read_bytes())
    assert ET.tostring(root.find(W+'body/'+W+'tbl')) == ET.tostring(ET.fromstring(original['word/document.xml']).find(W+'body/'+W+'tbl'))
    assert any(t.text == ' unchanged ' for t in root.iter(W+'t'))

@pytest.mark.parametrize('lines', [(['abc def'], ['abc', 'new', ' def']), (['abc ', 'def'], ['abc def']),
                                 (['', 'z'], ['z']), ([''], ['a', 'b'])])
@pytest.mark.parametrize('accept', [False, True])
def test_paragraph_split_join_insert_and_delete_endpoints(lines, accept):
    before, after = [document(*(paragraph((text, 'b')) for text in values)) for values in lines]
    result = checked_compare(before, after)
    if ''.join(lines[0]) == ''.join(lines[1]): assert all(r.is_boundary for r in result.revisions)
    check_endpoint(result, before, after, accept)

@pytest.mark.parametrize('accept', [False, True])
def test_block_alignment_around_tables_and_container_ends(accept):
    table = e.tbl(e.tr(e.tc(e.p(e.r(e.t('Opaque table'))))))
    before = document(paragraph(('Heading', 'b'), align='center'), paragraph(('alpha', '')), table,
        paragraph(('beta', '')), paragraph(('gamma', 'i')), paragraph(('delta', '')))
    after = document(paragraph(('Heading', 'b'), align='center'), paragraph(('alpha', '')), paragraph(('inserted', 'i')), table,
        paragraph(('beta changed', '')), paragraph(('delta', '')), paragraph(('epsilon', ''), align='right'))
    result = checked_compare(before, after)
    texts = [r.text for r in result.revisions if r.kind in ('ins', 'del') and not r.is_boundary]
    assert {'inserted', 'epsilon'} <= set(texts) and not {'Heading', 'alpha', 'delta'} & set(texts)
    check_endpoint(result, before, after, accept)
    # Identical paragraphs separated by a table align per segment rather than across barriers.
    pair_before = document(paragraph(('a', '')), paragraph(('a', '')), table, paragraph(('b', '')))
    pair_after = document(paragraph(('a', '')), table, paragraph(('a', '')), paragraph(('b', '')))
    check_endpoint(checked_compare(pair_before, pair_after), pair_before, pair_after, accept)
    with pytest.raises(NotImplementedError, match='neighbouring paragraph'): compare(document(paragraph(('a', '')), table), document(table), author='Reviewer')

@pytest.mark.parametrize('accept', [False, True])
def test_table_cells_compare_locally_beside_changed_paragraphs(accept):
    def table(*cells, bold=False):
        return e.tbl(e.tblPr(e.tblW(type='auto', w=0)), e.tblGrid(*(e.gridCol(w=2000) for _ in cells)),
            e.tr(*(e.tc(e.tcPr(e.tcW(type='dxa', w=2000)), e.p(e.r(e.rPr(e.b()) if bold and i == 0 else None, e.t(cell))))
                for i, cell in enumerate(cells))))
    before = document(paragraph(('Fees', '')), table('Remote desk', '4 hours'), paragraph(('after', '')))
    after = document(paragraph(('Fees and levels', '')), table('Remote desk', '2 hours', bold=True), paragraph(('after', '')))
    result = checked_compare(before, after)
    assert [r.text for r in result.revisions if r.kind in ('ins', 'del') and not r.is_boundary] == [' and levels', '4', '2']
    result.revisions.accept_all() if accept else result.revisions.reject_all()
    assert result.story.text == (after if accept else before).story.text
    first = ET.fromstring(result.main.read_bytes()).find(W+'body/'+W+'tbl/'+W+'tr/'+W+'tc/'+W+'p/'+W+'r')
    assert (first.find(W+'rPr/'+W+'b') is not None) == accept
    assert not result.validate()['issues']
    swapped_before, swapped_after = document(table('one'), table('two')), document(table('two'), table('one'))
    swapped = checked_compare(swapped_before, swapped_after)
    swapped.revisions.accept_all() if accept else swapped.revisions.reject_all()
    assert swapped.story.text == (swapped_after if accept else swapped_before).story.text and not swapped.validate()['issues']

@pytest.mark.parametrize('accept', [False, True])
def test_hyperlink_targets_and_field_instructions_replace_whole_spans(accept):
    def linked(target, switches, text, anchor):
        doc = document(paragraph(('see the ', ''), ('policy', ''), (' now', '')), paragraph(('read the ', ''), (text, '')))
        doc.hyperlinks.add(doc.story.find('policy'), f'https://example.com/{target}')
        doc.hyperlinks.add(doc.story.find(text), 'https://example.com/guide')
        next(doc.main.xml.elements(w.Body))(e.p(field(f'REF Cap {switches}', '1.1')))
        next(doc.main.xml.elements(w.Body))(paragraph(('keep ', ''), ('link', '')))
        doc.hyperlinks.add(doc.story.find('link'), 'https://example.com/keep')
        next(doc.main.xml.elements(w.Body))(paragraph(('go ', ''), ('sec', '')))
        doc.hyperlinks.add(doc.story.find('sec'), 'https://example.com/doc').element.set_attribute(namespace_uris['w'], 'anchor', anchor)
        return doc
    before = linked('v1', r'\w \h', 'guide', 's1')
    after = linked('v2', r'\r \h', 'guides', 's2')
    result = checked_compare(before, after)
    assert result.main.xml.count(w.Hyperlink) == 1  # An unchanged linked paragraph is retained as it was.
    assert [r.text for r in result.revisions if not r.is_boundary] == ['policy', 'policy', 'guide', 'guides', '1.1', '1.1', 'sec', 'sec']
    assert [f.value for f in result.main.xml.elements(w.FieldCode)] == [
        ' HYPERLINK "https://example.com/v2" ', ' HYPERLINK "https://example.com/guide" ', r' REF Cap \r \h ', ' HYPERLINK "https://example.com/doc" \\l "s2" ']
    assert [f.value for f in result.main.xml.elements(w.DeletedFieldCode)] == [
        ' HYPERLINK "https://example.com/v1" ', r' REF Cap \w \h ', ' HYPERLINK "https://example.com/doc" \\l "s1" ']
    result.revisions.accept_all() if accept else result.revisions.reject_all()
    assert result.story.text == (after if accept else before).story.text
    assert [f.value for f in result.main.xml.elements(w.FieldCode)] == (
        [' HYPERLINK "https://example.com/v2" ', ' HYPERLINK "https://example.com/guide" ', r' REF Cap \r \h ', ' HYPERLINK "https://example.com/doc" \\l "s2" '] if accept else
        [' HYPERLINK "https://example.com/v1" ', ' HYPERLINK "https://example.com/guide" ', r' REF Cap \w \h ', ' HYPERLINK "https://example.com/doc" \\l "s1" '])
    assert result.main.xml.count(w.DeletedFieldCode) == 0 and not result.validate()['issues']

@pytest.mark.parametrize('accept', [False, True])
def test_moved_bookmarked_paragraph_keeps_one_bookmark(accept):
    before = document(paragraph(('cap', '')), paragraph(('first', '')), paragraph(('last', '')))
    after = document(paragraph(('first', '')), paragraph(('last', '')), paragraph(('cap', '')))
    for doc in (before, after): doc.bookmarks.add(doc.story.find('cap'), 'Cap')
    next(after.main.xml.elements(w.BookmarkEnd)).set_attribute(namespace_uris['w'], 'id', f"{after.bookmarks['Cap'].id:03}")
    result = checked_compare(before, after)
    result = Document.from_bytes(result.bytes())
    for view, expected in [('current', after), ('original', before)]:
        bookmarks = Bookmarks(Story(result.main.xml.root, view=view))
        span = expected.story.find('cap')
        assert [(b.name, b.range.start, b.range.end, b.range.text) for b in bookmarks] == [('Cap', span.start, span.end, 'cap')]
        assert bookmarks['Cap'].range.start == span.start
    root = ET.fromstring(result.main.read_bytes())
    ids = {s.get(W+'id') for s in root.iter(W+'bookmarkStart')}
    assert len(ids) == 2 and ids == {s.get(W+'id') for s in root.iter(W+'bookmarkEnd')}
    assert not result.validate()['issues']
    if accept:
        for change in list(result.revisions): change.accept()
    else: result.revisions.reject_all()
    result = Document.from_bytes(result.bytes())
    expected = after if accept else before
    span = expected.story.find('cap')
    assert result.story.text == expected.story.text
    assert [(b.name, b.range.start, b.range.end, b.range.text) for b in result.bookmarks] == [('Cap', span.start, span.end, 'cap')]
    root = ET.fromstring(result.main.read_bytes())
    starts, ends = list(root.iter(W+'bookmarkStart')), list(root.iter(W+'bookmarkEnd'))
    assert len(starts) == len(ends) == 1 and starts[0].get(W+'id') == ends[0].get(W+'id')
    assert not result.validate()['issues']

def test_real_docx_noop_metadata_noise_and_changed_dependency_refusal():
    path = Path(__file__).parent/'fixtures/body/inline_formatting.docx'
    before = Document.open(path)
    assert compare(before, before, author='Reviewer').bytes() == path.read_bytes()
    after = Document.from_bytes(before.bytes())
    after.story.find('Regular').replace('Ordinary')
    core = next(n for n in after.package.part_names() if n.endswith('/core.xml'))
    after.package.replace_part(core, after.package.read_part(core).replace(b'</cp:coreProperties>',
        b'<cp:keywords>Changed metadata</cp:keywords></cp:coreProperties>'))
    assert after.package.read_part(core) != before.package.read_part(core)
    style = next(n for n in after.package.part_names() if n.endswith('/styles.xml'))
    after.package.replace_part(style, after.package.read_part(style).replace(b'><', b'>\n<'))
    settings = after.part('DocumentSettingsPart').xml.root
    for child in settings.children:
        if child.qname == (namespace_uris['w'], 'rsids'): child.delete()
    settings(e.rsids(e.rsid(val='01020304')))
    result = compare(before, after, author='Reviewer')
    assert result.package.read_part(core) == before.package.read_part(core)
    result.revisions.accept_all()
    assert endpoint(result) == endpoint(after)
    after.package.replace_part(style, after.package.read_part(style).replace(b'<w:styles', b'<w:styles test="changed"', 1))
    with pytest.raises(NotImplementedError, match='dependencies'): compare(before, after, author='Reviewer')
    linked = Document.open(Path(__file__).parent/'fixtures/crosspart/footer-contain-hyperlink.docx')
    linked_after = Document.from_bytes(linked.bytes())
    rel = next(r for r in linked_after.package.relationships('/word/footer1.xml') if r['type'].endswith('/hyperlink'))
    linked_after.package.remove_relationship('/word/footer1.xml', rel['id'])
    linked_after.package.add_relationship('/word/footer1.xml', rel['type'], 'https://example.org/', 'External', rel['id'])
    with pytest.raises(NotImplementedError, match='dependencies'): compare(linked, linked_after, author='Reviewer')

def test_empty_field_insertion_and_existing_revision_refusal():
    before = document(paragraph(('abc', '')))
    for build, expected in [(lambda _: e.fldSimple(instr='DATE'), 'DATE'),
                            (lambda d: d.hyperlinks.link('https://example.com/empty'), ' HYPERLINK "https://example.com/empty" ')]:
        after = Document.from_bytes(before.bytes())
        next(after.main.xml.elements(w.Paragraph))(build(after))
        result = compare(before, after, author='Reviewer')
        assert result.story.text == 'abc￼' and [f.value for f in result.main.xml.elements(w.FieldCode)] == [expected]
        result.revisions.reject_all()
        assert result.story.text == 'abc' and not result.validate()['issues']
    before.revisions.replace(before.story.find('b'), 'B', author='Other')
    with pytest.raises(NotImplementedError, match='existing revisions'): compare(before, before, author='Reviewer')

def test_break_metadata_and_foreign_xml_whitespace_are_not_silently_discarded():
    before = document(paragraph(('abc', 'b'), align='right'), e.tbl(e.tblPr(e.tblStyle(val='a')), e.tblGrid(e.gridCol(w=2000)), e.tr(e.tc(e.p(e.r(e.t('x')))))))
    after = Document.from_bytes(before.bytes())
    next(after.main.xml.elements(w.Paragraph)).paragraph_id = '0000000A'
    after.main.xml.xml.declare_namespace(after.main.xml.root.node_id, 'a', namespace_uris['a'])
    assert not list(checked_compare(before, after).revisions)
    next(after.main.xml.elements(w.Run))(e.br(clear='all'))
    result = compare(before, after, author='Reviewer')
    assert next(result.main.xml.elements(w.Break)).attribute(namespace_uris['w'], 'clear') == 'all'
    for part, make in [('/customXml/item.xml', lambda v: f'<x:root xmlns:x="urn:custom" xml:space="preserve"><x:item/>{v}</x:root>'),
                       ('/customXml/mc.xml', lambda v: f'<r xmlns:mc="{namespace_uris["mc"]}" xmlns:x="{v}" mc:Ignorable="x"/>')]:
        left, right = Document.from_bytes(before.bytes()), Document.from_bytes(before.bytes())
        for doc, val in [(left, ' ' if 'item' in part else 'urn:a'), (right, '  ' if 'item' in part else 'urn:b')]:
            doc.package.add_part(part, 'application/xml', make(val).encode())
        with pytest.raises(NotImplementedError, match='dependencies'): compare(left, right, author='Reviewer')
    def sec(rsid, txt): return document(e.p(e.pPr(e.sectPr(rsidR=rsid)), e.r(e.t(txt))), paragraph(('tail', '')))
    assert [r.kind for r in checked_compare(sec('00010203', 'first'), sec('00040506', 'second')).revisions] == ['del', 'ins']
    def internal_link(target, mode='Internal', text='doc'):
        d = document(e.p(e.hyperlink(e.r(e.t(text)), r__id='rId9')), paragraph(('tail', '')))
        d.package.add_part('/word/target.xml', 'application/xml', b'<x/>')
        d.package.add_relationship(d.main.uri, 'http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink', target, mode, 'rId9')
        return d
    base = internal_link('target.xml')
    assert not list(checked_compare(base, internal_link('/word/target.xml')).revisions)
    with pytest.raises(NotImplementedError, match='dependencies'): compare(base, internal_link('target.xml', 'External'), author='Reviewer')
    with pytest.raises(NotImplementedError, match='Internal hyperlink'): compare(base, internal_link('target.xml', text='doc2'), author='Reviewer')
