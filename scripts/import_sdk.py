"""Import the pinned SDK declarations used by oxml, without .NET or a separate audit pipeline."""

import argparse, io, json, re, subprocess, tarfile
from graphlib import TopologicalSorter
from pathlib import Path


REPO = 'https://github.com/dotnet/Open-XML-SDK'
HEAD = '431ab05cf160248cc3885a4a766026d4f8243792'
VERSIONS = 'None Office2007 Office2010 Office2013 Office2016 Office2019 Office2021 Microsoft365'.split()
KEYS = {k:set(v.split()) for k,v in {
    'schema': 'TargetNamespace Types Enums',
    'type': 'Name ClassName Summary Part CompositeType BaseClass IsAbstract IsDerived IsLeafText IsLeafElement Version Attributes Children AdditionalElements Validators Particle',
    'attribute': 'QName PropertyName Type Version PropertyComments Validators',
    'child': 'Name PropertyName PropertyComments',
    'particle': 'Name Kind Namespace Occurs InitialVersion Items RequireFilter',
    'occurrence': 'Min Max IncludeVersion Version',
    'validator': 'Arguments Type IsList Name Version UnionId IsInitialVersion',
    'argument': 'Type Name Value',
    'enum': 'Type Name Summary Facets Version',
    'facet': 'Version Comments Value Name',
    'part': 'Name Base ContentType RelationshipType Target Version Root RootElement Extension Paths Children',
    'part_child': 'MinOccursIsNonZero MaxOccursGreatThanOne IsDataPartReference ApiName Name HasFixedContent IsSpecialEmbeddedPart',
    'paths': 'General Word Excel PowerPoint',
    'namespace': 'Prefix Uri Version',
    'typed_namespace': 'Prefix Namespace',
    'typed': 'Name ClassName PartClassName',
    'semantic': 'Context Test Version App',
}.items()}
NESTED = {
    'schema': {'Types': 'type', 'Enums': 'enum'},
    'type': {'Attributes': 'attribute', 'Children': 'child', 'Validators': 'validator', 'Particle': 'particle'},
    'attribute': {'Validators': 'validator'}, 'particle': {'Occurs': 'occurrence', 'Items': 'particle'},
    'validator': {'Arguments': 'argument'}, 'enum': {'Facets': 'facet'},
    'part': {'Paths': 'paths', 'Children': 'part_child'},
}
VALUES = {
    ('particle', 'Kind'): 'Element Any Choice Sequence All Group'.split(),
    ('type', 'CompositeType'): 'Other OneSequence OneChoice OneAll'.split(),
    ('validator', 'Name'): 'EnumValidator NumberValidator OfficeVersionValidator RequiredValidator StringValidator'.split(),
    ('argument', 'Type'): 'None Type Integer Version Long Double Boolean String'.split(),
    ('argument', 'Name'): 'IsId IsNcName IsNonNegative IsPositive IsQName IsRequired IsToken IsUri Length MaxExclusive MaxInclusive MaxLength MinExclusive MinInclusive MinLength Pattern'.split(),
    ('semantic', 'App'): 'All Word Excel PowerPoint'.split(),
}
SIMPLE_TYPES = set('EnumValue ListValue Base64BinaryValue BooleanValue ByteValue DateTimeValue DecimalValue DoubleValue HexBinaryValue Int16Value Int32Value Int64Value IntegerValue OnOffValue SingleValue StringValue TrueFalseValue TrueFalseBlankValue UInt16Value UInt32Value UInt64Value SByteValue'.split())
ENGINE_BASES = set('OpenXmlElement OpenXmlCompositeElement OpenXmlLeafElement OpenXmlLeafTextElement OpenXmlPartRootElement'.split())
SIMPLE_SOURCE = 'gen/DocumentFormat.OpenXml.Generator.Models/Generators/Elements/SimpleTypeExtensions.cs'
# Literal attributes in src/DocumentFormat.OpenXml/Schema/Wordprocessing/CustomXmlElement.cs, ConfigureMetadata.
# Other inherited base knowledge remains explicitly unresolved; this is not a C# metadata extractor.
CUSTOM_XML_ATTRIBUTES = [
    {'QName': ':uri', 'PropertyName': 'Uri', 'Type': 'StringValue'},
    {'QName': 'w:element', 'PropertyName': 'Element', 'Type': 'StringValue',
     'Validators': [{'Name': 'StringValidator', 'Arguments': [{'Name': 'IsNcName', 'Type': 'Boolean', 'Value': 'True'}]}]},
]


def git(repo, *args, binary=False):
    return subprocess.check_output(['git', '-C', str(repo), *args], text=not binary, timeout=60)


def snapshot(repo, revision):
    """Read committed files, never the checkout, and never alter the reference repo."""
    commit, date, subject = git(repo, 'show', '-s', '--format=%H%n%cs%n%s', revision).strip().split('\n', 2)
    archive = git(repo, 'archive', commit, 'data', SIMPLE_SOURCE, 'LICENSE', binary=True)
    with tarfile.open(fileobj=io.BytesIO(archive)) as tar:
        files = {m.name: tar.extractfile(m).read() for m in tar if m.isfile() and (m.name.endswith(('.json', '.cs')) or m.name == 'LICENSE')}
    return {'commit': commit, 'date': date, 'subject': subject, 'repo': REPO, 'license': 'MIT'}, files


def unknown(source, construct, value):
    raise ValueError(f'{source}: {construct}: {value!r}')


def check(value, kind, source):
    if isinstance(value, list):
        for i, obj in enumerate(value): _check_object(obj, kind, f'{source}/{i}')
    else: _check_object(value, kind, source)
    return value


def _check_object(obj, kind, source):
    if not isinstance(obj, dict): unknown(source, kind + ':expected_object', obj)
    for key, value in obj.items():
        loc = f'{source}/{key}'
        if key not in KEYS[kind]: unknown(loc, kind + ':unknown_field', value)
        allowed = VERSIONS if key in ('Version', 'InitialVersion') else VALUES.get((kind, key))
        if allowed:
            values = value.split(', ') if (kind, key) == ('semantic', 'App') else [value]
            if any(v not in allowed for v in values): unknown(loc, kind + ':unknown_value', value)
        if (kind, key) == ('attribute', 'Type') and value.partition('<')[0] not in SIMPLE_TYPES:
            unknown(loc, 'unknown_simple_type', value)
        if nested := NESTED.get(kind, {}).get(key): check(value, nested, loc)


def particles(particle):
    if particle:
        yield particle
        for item in particle.get('Items', []): yield from particles(item)


def simple_types(content):
    """The SDK's primitive map is a literal table in C#, not in its JSON files."""
    text, result = content.decode('utf-8-sig'), {}
    constants = dict(re.findall(r'private const string (\w+) = "([^"]+)";', text))
    table = text.split('_mapping = new Dictionary<string, string>()', 1)[1].split('};', 1)[0]
    for line in table.splitlines():
        if line.strip() in ('', '{'): continue
        match = re.fullmatch(r'\s*\{ "([^"]+)", (\w+|"[^"]+") \},\s*', line)
        if not match:
            unknown(SIMPLE_SOURCE, 'unknown_primitive_mapping_syntax', line)
        name, value = match.groups()
        if value.startswith('"'): result[name] = value.strip('"')
        elif value in constants: result[name] = constants[value]
        else: unknown(SIMPLE_SOURCE, 'unknown_primitive_mapping_constant', value)
    return result


def _enums(schemas, namespaces, typed_ns):
    enums, prefix = {}, {}
    for p,uri in namespaces.items(): prefix.setdefault(uri, p)
    for path, schema in schemas.items():
        for obj in schema.get('Enums', []):
            name, uri = obj['Type'], schema['TargetNamespace']
            if name in enums: unknown(path, 'duplicate_enum', name)
            ns = typed_ns[prefix[uri]]
            enums[name] = dict(obj, namespace=ns, full_name=f"{ns}.{obj['Name']}", source=dict(path=path, target_namespace=uri))
    return enums


def _inherit(typ, obj, parent):
    attrs = {a['QName']: a for a in parent.get('attributes', [])}
    if (obj.get('BaseClass') or '').rpartition('.')[2] == 'CustomXmlElement': attrs.update({a['QName']: a for a in CUSTOM_XML_ATTRIBUTES})
    for a in obj.get('Attributes', []):
        local = a['QName'].rpartition(':')[2]
        attrs[a['QName']] = {'PropertyName': local[:1].upper() + local[1:], **a}
    children = set(parent.get('children', [])) | set(obj.get('AdditionalElements', []))
    children.update(c['Name'] for c in obj.get('Children', []))
    children.update(p['Name'] for p in particles(obj.get('Particle')) if p.get('Name'))
    text = obj.get('IsLeafText', parent.get('is_text', False))
    typ.update(attributes=list(attrs.values()), children=sorted(children), particle=obj.get('Particle', parent.get('particle')),
        is_leaf=obj.get('IsLeafElement', parent.get('is_leaf', False)) or text, is_text=text)


def _check_references(typ, obj, types, simple):
    for child in typ['children']:
        if child not in types: unknown(typ['source'], 'unresolved_child', child)
    for item in [obj, *obj.get('Attributes', [])]:
        for validator in item.get('Validators', []):
            if (kind := validator.get('Type')) and kind not in simple: unknown(typ['source'], 'unknown_validator_simple_type', kind)

def _types(schemas, typed_ns, typed, simple):
    raw, types, local, classes = {}, {}, {}, {}
    for path, schema in schemas.items():
        for i, obj in enumerate(schema.get('Types', [])):
            name = obj['Name']
            location = dict(path=path, pointer=f'/Types/{i}')
            if name in raw and raw[name]!=obj: unknown(location, 'conflicting_contextual_type', name)
            raw[name] = obj
            local[path, obj.get('ClassName')] = name
            tag, qname = name.split('/', 1)
            ns = typed_ns.get((qname or tag).partition(':')[0])
            cls = typed.get(name, {}).get('ClassName', obj.get('ClassName'))
            classes[ns, cls] = name
            types[name] = dict(class_name=cls, namespace=ns, qname=qname, source=location,
                is_abstract=obj.get('IsAbstract', False), version=obj.get('Version', 'Office2007'), validators=obj.get('Validators', []))

    order = TopologicalSorter()
    for name, typ in types.items():
        base = raw[name].get('BaseClass')
        key = tuple(base.rsplit('.', 1)) if base and '.' in base else (typ['namespace'], base)
        parent = local.get((typ['source']['path'], base)) or classes.get(key)
        typ.update(base=parent, unresolved_base=base if not parent and base not in ENGINE_BASES else None)
        if parent: order.add(name, parent)
        else: order.add(name)
    for name in order.static_order():
        typ = types[name]
        _inherit(typ, raw[name], types.get(typ['base'], {}))
        _check_references(typ, raw[name], types, simple)
    return types

def _comment_types(types):
    def add(name, cls, child, occurs, attrs):
        types.setdefault(name, dict(
            class_name=cls, namespace='DocumentFormat.OpenXml.Office2026.Word.CommentsExt',
            qname=name.partition('/')[2], base=None, unresolved_base=None, is_abstract=False, is_leaf=False,
            is_text=False, version='Microsoft365', attributes=attrs, children=[child], validators=[],
            particle=dict(Kind='Sequence', Items=[dict(InitialVersion='Microsoft365', Name=child, Occurs=[occurs])]),
            source=dict(path='MS-DOCX/w16cei.xsd', pointer='/Types/0')))
    ext = 'w16cur:CT_ExtensionList/w16cei:extLst'
    add(ext, 'ExtensionList', 'w16cur:CT_Extension/w16cur:ext', {}, [])
    add('w16cei:CT_CommentEntityInfo/w16cei:commentEntityInfo', 'CommentEntityInfo', ext, {'Max': 1},
        [dict(PropertyName='EntityType', QName='w16cei:entityType', Type='UInt32Value', Version='Microsoft365')])


def import_snapshot(source, files):
    namespaces, typed_ns, typed, schemas, parts, semantics = {}, {}, {}, {}, {}, []
    for path, content in sorted(files.items()):
        if not path.startswith('data/') or not path.endswith('.json'): continue
        def read(kind): return check(json.loads(content), kind, path + '#')
        if path == 'data/namespaces.json': namespaces = {n['Prefix']: n['Uri'] for n in read('namespace')}
        elif path == 'data/typed/namespaces.json': typed_ns = {n['Prefix']: n['Namespace'] for n in read('typed_namespace')}
        elif path.startswith('data/typed/'): typed.update((obj['Name'], obj) for obj in read('typed'))
        elif path.startswith('data/schemas/'): schemas[path] = read('schema')
        elif path.startswith('data/parts/'):
            part = read('part')
            parts[part['Name']] = part
        elif path == 'data/schematrons.json': semantics = read('semantic')
        else: unknown(path, 'unknown_input_file', None)
    primitives = simple_types(files[SIMPLE_SOURCE])
    enums = _enums(schemas, namespaces, typed_ns)
    types = _types(schemas, typed_ns, typed, primitives.keys() | enums.keys())
    # MS-DOCX 2026 comment-entity extension (post-dates pinned SDK commit).
    namespaces.setdefault('w16cei', 'http://schemas.microsoft.com/office/word/2026/wordml/cei')
    _comment_types(types)
    return {'source': source, 'namespaces': namespaces, 'types': types, 'enums': enums,
            'parts': parts, 'semantics': semantics, 'simple_types': primitives}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--sdk', type=Path, default=Path('links/Open-XML-SDK'))
    parser.add_argument('--revision', default=HEAD)
    parser.add_argument('--output', type=Path, default=Path('schema/metadata.json'))
    args = parser.parse_args()
    source, files = snapshot(args.sdk, args.revision)
    descriptor = import_snapshot(source, files)
    args.output.write_text(json.dumps(descriptor, sort_keys=True, ensure_ascii=False, separators=(',', ':')) + '\n')
    print(f"Wrote {args.output}: {len(descriptor['types'])} types from SDK {source['commit']}")


if __name__ == '__main__': main()
