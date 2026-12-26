#!/usr/bin/env python3
"""Compacts the Open XML SDK's schema data (github.com/dotnet/Open-XML-SDK, data/, MIT licence) into
data/schema.json.gz, the tables the check reads: every element type of ECMA-376 Transitional and Microsoft's
extension namespaces, its attributes with their value rules, its content model, and each part's root.

Run: python3 tools/gen_schema.py <open-xml-sdk checkout> <sdk commit> <ISO/IEC 29500-4:2016 schema folder>
(writes data/schema.json.gz). The ISO Transitional schemas (the .xsd files ISO publishes with Part 4) fill what the
SDK's data leaves out (tools/iso_merge.py).

The check validates for the newest Office the data describes (Microsoft 365): every namespace and element the
SDK knows is understood, and where a value rule changed between Office versions the newest rule is the one used.
"""
import glob, gzip, json, os, sys

sdk, commit, iso_dir = sys.argv[1], sys.argv[2], sys.argv[3]
data = os.path.join(sdk, 'data')
out = os.path.join(os.path.dirname(__file__), '..', 'data', 'schema.json.gz')

VERSIONS = ['Office2007', 'Office2010', 'Office2013', 'Office2016', 'Office2019', 'Office2021', 'Microsoft365']
def vrank(v): return VERSIONS.index(v) if v in VERSIONS else 0

nss = json.load(open(os.path.join(data, 'namespaces.json')))
prefix_uri = {n['Prefix']: n['Uri'] for n in nss}
ns_version = {n['Prefix']: n.get('Version', '') for n in nss}
# [prefix, uri, 1 when a Microsoft extension namespace (Office 2010 or later)]
ns_list = [[p, u, 1 if ns_version.get(p) else 0] for p, u in prefix_uri.items() if p]
ns_index = {x[0]: i for i, x in enumerate(ns_list)}
prefix_cs = {n['Prefix']: n['Namespace'] for n in json.load(open(os.path.join(data, 'typed', 'namespaces.json')))}
uri_cs = {}
for p, u in prefix_uri.items():
    if p in prefix_cs: uri_cs.setdefault(u, set()).add(prefix_cs[p])

types, enums_by_cs, enums_by_st = {}, {}, {}
abstract = {}
for f in sorted(glob.glob(os.path.join(data, 'schemas', '*.json'))):
    d = json.load(open(f))
    uri = d['TargetNamespace']
    for e in d.get('Enums', []):
        vals = [fa['Value'] for fa in e['Facets']]
        for cs in uri_cs.get(uri, ()):
            enums_by_cs[(cs, e['Name'])] = vals
        enums_by_st[e['Type']] = vals
    for t in d.get('Types', []):
        types[t['Name']] = t
        if t['Name'].endswith('/'):
            abstract.setdefault(t['ClassName'], []).append(t)

sys.path.insert(0, os.path.dirname(__file__))
import iso_merge
ext_uris = {u for p, u, e in ns_list if e}
iso_log = []
iso_added, iso_switched, iso_made = iso_merge.merge(types, prefix_uri, ext_uris, iso_dir, iso_log)
if os.environ.get('ISO_LOG'):
    open(os.environ['ISO_LOG'], 'w').write('\n'.join(iso_log))

FRAMEWORK = {'OpenXmlCompositeElement', 'OpenXmlLeafElement', 'OpenXmlLeafTextElement', 'OpenXmlPartRootElement',
             'CustomXmlElement', 'SdtElement'}

def base_of(t):
    b = t['BaseClass']
    if b in FRAMEWORK: return None
    cands = abstract.get(b, [])
    if not cands: return None
    pre = t['Name'].split(':')[0]
    same = [c for c in cands if c['Name'].split(':')[0] == pre]
    return (same or cands)[0]

def chain(t):
    out = [t]
    b = base_of(t)
    while b is not None and b not in out:
        out.append(b); b = base_of(b)
    return out

def qname(q, default_prefix):
    # attribute ":rad" has no namespace; "w:val" is w's; "xml:space" the xml namespace
    p, l = q.split(':', 1)
    return [-1 if p == '' else (-2 if p == 'xml' else ns_index[p]), l]

# ---- value rules ----
INT = {'ByteValue': (0, 255), 'SByteValue': (-128, 127), 'Int16Value': (-32768, 32767), 'UInt16Value': (0, 65535),
       'Int32Value': (-2**31, 2**31 - 1), 'UInt32Value': (0, 2**32 - 1), 'Int64Value': (-2**63, 2**63 - 1),
       'UInt64Value': (0, 2**64 - 1), 'IntegerValue': (None, None)}
XSD = {'xsd:boolean': {'t': 'bool'}, 'xsd:byte': {'t': 'i', 'lo': -128, 'hi': 127}, 'xsd:unsignedByte': {'t': 'i', 'lo': 0, 'hi': 255},
       'xsd:short': {'t': 'i', 'lo': -32768, 'hi': 32767}, 'xsd:unsignedShort': {'t': 'i', 'lo': 0, 'hi': 65535},
       'xsd:int': {'t': 'i', 'lo': -2**31, 'hi': 2**31 - 1}, 'xsd:unsignedInt': {'t': 'i', 'lo': 0, 'hi': 2**32 - 1},
       'xsd:long': {'t': 'i', 'lo': -2**63, 'hi': 2**63 - 1}, 'xsd:unsignedLong': {'t': 'i', 'lo': 0, 'hi': 2**64 - 1},
       'xsd:integer': {'t': 'i'}, 'xsd:nonNegativeInteger': {'t': 'i', 'lo': 0}, 'xsd:decimal': {'t': 'dec'},
       'xsd:double': {'t': 'f'}, 'xsd:float': {'t': 'f'}, 'xsd:dateTime': {'t': 'dt'}, 'xsd:base64Binary': {'t': 'b64'},
       'xsd:hexBinary': {'t': 'hex'}, 'xsd:string': {'t': 's'}}
# simple types the SDK names in its validators, by the ECMA-376 / [MS-*] definition of each
ST = {'a:ST_Angle': {'t': 'i', 'lo': -2**31, 'hi': 2**31 - 1},
      'a:ST_Coordinate': {'t': 'i', 'lo': -27273042329600, 'hi': 27273042316900},
      'a:ST_DrawingElementId': {'t': 'i', 'lo': 0, 'hi': 2**32 - 1},
      'a:ST_Percentage': {'t': 'i', 'lo': -2**31, 'hi': 2**31 - 1},
      'a:ST_PositiveFixedPercentage': {'t': 'i', 'lo': 0, 'hi': 100000},
      'a:ST_PositivePercentage': {'t': 'i', 'lo': 0, 'hi': 2**31 - 1},
      'ask:ST_LineSketchSeed': {'t': 'i', 'lo': 0, 'hi': 2**32 - 1},
      'cdr:ST_MarkerCoordinate': {'t': 'f', 'lo': 0, 'hi': 1},
      'cx:ST_AxisId': {'t': 'i', 'lo': 0, 'hi': 2**32 - 1},
      'msink:ST_Point': {'t': 'f'},
      'o:ST_TrueFalseBlank': {'t': 'tfb'},
      'w:ST_DecimalNumber': {'t': 'i'}, 'w:ST_HpsMeasure_O12': {'t': 'i', 'lo': 0, 'hi': 2**64 - 1},
      'w:ST_NonNegativeDecimalNumber': {'t': 'i', 'lo': 0}, 'w:ST_SignedDecimalNumberMax-1': {'t': 'i'},
      'w:ST_SignedDecimalNumberMax-2': {'t': 'i'}, 'w:ST_SignedHpsMeasure_O12': {'t': 'i'},
      'w:ST_SignedTwipsMeasure_O12': {'t': 'i'}, 'w:ST_TwipsMeasure_O12': {'t': 'i', 'lo': 0, 'hi': 2**64 - 1},
      'w:ST_UnsignedDecimalNumber': {'t': 'i', 'lo': 0, 'hi': 2**64 - 1}, 'w:ST_UnsignedDecimalNumberMin1': {'t': 'i', 'lo': 1, 'hi': 2**64 - 1},
      'wp:ST_PositionOffset': {'t': 'i', 'lo': -2**31, 'hi': 2**31 - 1}, 'xdr:ST_ColID': {'t': 'i', 'lo': 0, 'hi': 2**31 - 1},
      'xdr:ST_RowID': {'t': 'i', 'lo': 0, 'hi': 2**31 - 1}, 'xne:ST_Ref': {'t': 's'},
      'w:ST_HexColorRGB': {'t': 'hex'}, 'w:ST_StylePaneSortMethods_O12': {'t': 'hex'}}

def base_rule(type_str):
    """The value rule of an attribute's SDK type (StringValue, EnumValue<…>, ListValue<…> …)."""
    if type_str.startswith('ListValue<'):
        return {'t': 'list', 'of': base_rule(type_str[len('ListValue<'):-1])}
    if type_str.startswith('EnumValue<'):
        full = type_str[len('EnumValue<'):-1]
        cs, name = full.rsplit('.', 1)
        return {'t': 'e', 'v': enums_by_cs[(cs, name)]}
    if type_str in INT:
        lo, hi = INT[type_str]
        r = {'t': 'i'}
        if lo is not None: r['lo'] = lo
        if hi is not None: r['hi'] = hi
        return r
    return {'StringValue': {'t': 's'}, 'BooleanValue': {'t': 'bool'}, 'OnOffValue': {'t': 'onoff'}, 'TrueFalseValue': {'t': 'tf'},
            'TrueFalseBlankValue': {'t': 'tfb'}, 'DoubleValue': {'t': 'f'}, 'SingleValue': {'t': 'f'}, 'DecimalValue': {'t': 'dec'},
            'DateTimeValue': {'t': 'dt'}, 'HexBinaryValue': {'t': 'hex'}, 'Base64BinaryValue': {'t': 'b64'}}[type_str]

ARG = {'MinLength': 'minlen', 'MaxLength': 'maxlen', 'Length': 'len', 'Pattern': 'pat', 'IsToken': 'tok', 'IsNcName': 'nc',
       'IsQName': 'qn', 'IsId': 'id', 'IsUri': 'uri', 'MinInclusive': 'min', 'MaxInclusive': 'max', 'MinExclusive': 'xmin',
       'MaxExclusive': 'xmax', 'IsPositive': 'pos', 'IsNonNegative': 'nonneg'}
def arg_value(a):
    v = a['Value']
    if a.get('Type') == 'Boolean': return v == 'True'
    if a.get('Type') in ('Long', 'Integer'): return int(v)
    if a.get('Type') == 'Double': return float(v)
    return v

def newest(validators):
    """The rules of the newest Office version that states any (unversioned = every version): the required rule on
    its own, the value rules together (a newer union replaces the older one whole)."""
    keep = []
    for role in (lambda v: v['Name'] == 'RequiredValidator', lambda v: v['Name'] != 'RequiredValidator'):
        vs = [v for v in validators if role(v)]
        versioned = [v for v in vs if 'Version' in v]
        if versioned:
            top = max(vrank(v['Version']) for v in versioned)
            keep += [v for v in vs if 'Version' not in v or vrank(v['Version']) == top]
        else:
            keep += vs
    return keep

def alt_of(v, base):
    """One validator as one alternative: the kind it parses its value as, and its checks."""
    if v['Name'] == 'EnumValidator':
        a = {'t': 'e', 'v': enums_by_st[v['Type']]}
    elif 'Type' in v:
        a = dict(XSD.get(v['Type']) or ST[v['Type']])
    else:
        a = dict(base) if base['t'] != 'list' else dict(base['of'])
    for arg in v.get('Arguments', []):
        if arg.get('Name') in ARG:
            a[ARG[arg['Name']]] = arg_value(arg)
    if v.get('IsList'): a = {'t': 'list', 'of': a}
    return a

def value_rule(type_str, validators):
    """{t, …, g: [[alternative, …], …]}: the base kind, then groups that must each pass by one alternative."""
    base = base_rule(type_str) if type_str else {'t': 's'}
    required = False
    groups, unions = [], {}
    for v in newest(validators):
        n = v['Name']
        if n == 'OfficeVersionValidator': continue
        if n == 'RequiredValidator':
            req = True
            for arg in v.get('Arguments', []):
                if arg.get('Name') == 'IsRequired': req = arg['Value'] == 'True'
            required = required or req
            continue
        a = alt_of(v, base)
        if 'UnionId' in v:
            unions.setdefault(v['UnionId'], []).append(a)
        else:
            groups.append([a])
    groups += [unions[k] for k in sorted(unions)]
    # a union states every kind the value may take; the attribute's own type then says nothing more
    rule = {'t': 's'} if unions else dict(base)
    if groups: rule['g'] = groups
    return rule, required

rules, rule_ids = [], {}
def rule_id(r):
    k = json.dumps(r, sort_keys=True)
    if k not in rule_ids:
        rule_ids[k] = len(rules); rules.append(r)
    return rule_ids[k]

# ---- types ----
concrete = [n for n in types if not n.endswith('/')]
tindex = {n: i for i, n in enumerate(concrete)}

def particle(p):
    occ = p.get('Occurs')
    if occ:
        o = max(occ, key=lambda x: vrank(x.get('Version', 'Office2007')))
        lo, hi = o.get('Min', 0), o.get('Max', 0)
    else:
        lo, hi = 1, 1
    k = p.get('Kind', 'Element')
    if k == 'Element':
        return ['e', tindex[p['Name']], lo, hi]
    if k == 'Any':
        return ['any', p.get('Namespace', '##any'), lo, hi]
    return [{'Sequence': 'seq', 'Choice': 'cho', 'All': 'all', 'Group': 'grp'}[k], [particle(i) for i in p.get('Items', [])], lo, hi]

out_types = []
for n in concrete:
    t = types[n]
    ch = chain(t)
    elem = n.split('/', 1)[1]
    pre, local = elem.split(':', 1)
    attrs, seen = [], set()
    for c in ch:
        for a in c.get('Attributes', []):
            if a['QName'] in seen: continue
            seen.add(a['QName'])
            r, req = value_rule(a['Type'], a.get('Validators', []))
            attrs.append(qname(a['QName'], pre) + [rule_id(r), 1 if req else 0])
    part = next((c['Particle'] for c in ch if 'Particle' in c), None)
    leaf_text = any(c.get('IsLeafText') or c['BaseClass'] == 'OpenXmlLeafTextElement' for c in ch)
    leaf = any(c.get('IsLeafElement') or c['BaseClass'] == 'OpenXmlLeafElement' for c in ch)
    text = None
    if leaf_text:
        tv = next((c['Validators'] for c in ch if 'Validators' in c), [])
        r, _ = value_rule('', tv)
        text = rule_id(r)
    kind = 'text' if leaf_text else ('leaf' if leaf and part is None else 'node')
    extra = [tindex[x] for c in ch for x in c.get('AdditionalElements', []) if x in tindex]
    row = [ns_index[pre], local, kind, attrs, particle(part) if part else None, text]
    if extra: row.append(extra)
    out_types.append(row)

# The package's main parts name no content type in the SDK's data (one per file kind): the ones of the files the
# engines write (documents, templates, slide shows; the macro-enabled kinds are refused before any check).
MAIN = {'MainDocumentPart': ['application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml',
                             'application/vnd.openxmlformats-officedocument.wordprocessingml.template.main+xml'],
        'PresentationPart': ['application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml',
                             'application/vnd.openxmlformats-officedocument.presentationml.slideshow.main+xml',
                             'application/vnd.openxmlformats-officedocument.presentationml.template.main+xml'],
        'WorkbookPart': ['application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml',
                         'application/vnd.openxmlformats-officedocument.spreadsheetml.template.main+xml']}
by_elem = {}
for n in concrete:
    by_elem.setdefault(n.split('/', 1)[1], []).append(n)
parts = []
for f in sorted(glob.glob(os.path.join(data, 'parts', '*.json'))):
    p = json.load(open(f))
    root, re_ = p.get('Root'), p.get('RootElement')
    if not re_: continue
    if root:
        name = f"{root}/{root.split(':')[0]}:{re_}"
    else:
        # a root named by its element only (Word's styles): the one type of that element in the part's namespace
        cands = [n for e, ns_ in by_elem.items() if e.split(':', 1)[1] == re_ for n in ns_]
        name = cands[0] if len(cands) == 1 else None
        if name is None and re_ == 'styles':
            name = 'w:CT_Styles/w:styles'
    if name not in tindex: continue
    for ct in ([p['ContentType']] if p.get('ContentType') else MAIN.get(p['Name'], [])):
        parts.append([ct, tindex[name], p['Name']])
# a content type several kinds of part share (application/xml: custom XML, ribbon, mappings) names no one root
roots_of = {}
for ct, t, _ in parts:
    roots_of.setdefault(ct, set()).add(t)
parts = [x for x in parts if len(roots_of[x[0]]) == 1]

doc = {'src': f'dotnet/Open-XML-SDK {commit} data/ (MIT), with ISO/IEC 29500-4:2016 Transitional', 'ns': ns_list, 'types': out_types, 'rules': rules, 'parts': parts}
raw = json.dumps(doc, separators=(',', ':')).encode()
with gzip.GzipFile(out, 'wb', 9, mtime=0) as fh:  # the same tables give the same bytes
    fh.write(raw)
print(f'ISO: {iso_added} elements placed, {iso_switched} content models in any order, {iso_made} types made')
print(f'{len(out_types)} types, {len(rules)} value rules, {len(parts)} parts, {len(ns_list)} namespaces; '
      f'{len(raw)//1024} KB json, {os.path.getsize(out)//1024} KB gz')
