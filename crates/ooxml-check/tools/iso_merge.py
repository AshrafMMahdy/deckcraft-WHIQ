"""Adds to the Open XML SDK's types what ISO/IEC 29500-4 (Transitional, the schemas Office implements) allows and the
SDK's data leaves out, so the check never refuses what the standard and Office accept:

1. an element the ISO content model of a type names and the SDK's does not (Word's smart tags and settings such as
   w:doNotEmbedSmartTags, which Word 2007 and 2010 write; m:oMath directly in a body; w:cnfStyle in a style's
   paragraph properties …), placed where ISO places it: after the element ISO puts before it;
2. a content model ISO makes a repeated choice where the SDK fixes one order (x:font, x:rPr: Excel reads their
   children in any order);
3. the types of elements the SDK does not know at all (w:smartTag), read from the ISO schemas.

It works on the SDK's JSON types before the generator compacts them. Elements in Microsoft's extension namespaces
are the SDK's alone (ISO has none); an element ISO names in another namespace than the SDK (x:from / xdr:from) is
left as the SDK has it.
"""
import glob, os
import xml.etree.ElementTree as ET

XS = '{http://www.w3.org/2001/XMLSchema}'


def load_iso(iso_dir):
    schemas = {}
    for f in sorted(glob.glob(os.path.join(iso_dir, '*.xsd'))):
        root = ET.parse(f).getroot()
        tns = root.get('targetNamespace')
        # prefix map of this file (ElementTree drops the declarations)
        pm = {}
        for ev, (p, u) in ET.iterparse(f, events=['start-ns']):
            pm.setdefault(p, u)
        s = schemas.setdefault(tns, {'ct': {}, 'grp': {}, 'el': {}, 'attqual': root.get('attributeFormDefault') == 'qualified'})
        for c in root:
            name = c.get('name')
            if c.tag == XS + 'complexType':
                s['ct'][name] = (c, pm, tns)
            elif c.tag == XS + 'group':
                s['grp'][name] = (c, pm, tns)
            elif c.tag == XS + 'element':
                s['el'][name] = (c, pm, tns)
    return schemas


def res(q, pm, tns):
    """A QName of the schema file: its namespace (the default one when it has no prefix) and local name."""
    if ':' in q:
        p, l = q.split(':', 1)
        return pm.get(p, p), l
    return pm.get('', tns), q


def merge(types, prefix_uri, ext_uris, iso_dir, log):
    iso = load_iso(iso_dir)
    uri_prefix = {}
    for p, u in prefix_uri.items():
        uri_prefix.setdefault(u, p)
    by_elem = {}
    for n in types:
        if '/' in n and not n.endswith('/'):
            by_elem.setdefault(n.split('/', 1)[1], []).append(n)
    abstract = {}
    for n, t in types.items():
        if n.endswith('/'):
            abstract.setdefault(t['ClassName'], []).append(t)

    def pfx(uri):
        return uri_prefix.get(uri)

    def occurs(node):
        lo = int(node.get('minOccurs', '1'))
        mx = node.get('maxOccurs', '1')
        hi = 0 if mx == 'unbounded' else int(mx)
        if (lo, hi) == (1, 1):
            return None
        return [{'Min': lo, 'Max': hi}] if hi else [{'Min': lo}]

    def sdk_type_for(uri, local, type_q):
        """The SDK type of element (uri, local) whose ISO type is type_q ((ns, CT name)) — or one made from ISO."""
        ep = pfx(uri)
        if ep is None:
            return None
        if type_q is not None:
            tp = pfx(type_q[0])
            key = f'{tp}:{type_q[1]}/{ep}:{local}'
            if key in types:
                return key
        cands = by_elem.get(f'{ep}:{local}', [])
        if cands:
            same = [c for c in cands if type_q and c.split('/')[0].endswith(':' + type_q[1])]
            return (same or cands)[0]
        return synth(uri, local, type_q)

    made = {}

    def synth(uri, local, type_q):
        ep = pfx(uri)
        tname = type_q[1] if type_q else 'CT_Any'
        tp = pfx(type_q[0]) if type_q else ep
        key = f'{tp}:{tname}/{ep}:{local}'
        if key in types or key in made:
            return key
        made[key] = True
        t = {'Name': key, 'ClassName': 'Iso_' + tname + '_' + local, 'BaseClass': 'OpenXmlCompositeElement', 'Attributes': [], 'IsoMade': True}
        ct = iso.get(type_q[0], {}).get('ct', {}).get(type_q[1]) if type_q else None
        if type_q and ct is None:
            # a simple type: the element holds text
            t['BaseClass'] = 'OpenXmlLeafTextElement'
        elif ct is not None:
            fill(t, ct)
        types[key] = t
        by_elem.setdefault(f'{ep}:{local}', []).append(key)
        log.append(f'made from ISO: {key}')
        return key

    def attrs_of(node, pm, tns, out):
        qual = iso.get(tns, {}).get('attqual')
        for c in node:
            if c.tag == XS + 'attribute':
                if c.get('ref'):
                    u, l = res(c.get('ref'), pm, tns)
                    q = f'{pfx(u) or ""}:{l}' if u != 'http://www.w3.org/XML/1998/namespace' else f'xml:{l}'
                else:
                    q = f'{pfx(tns)}:{c.get("name")}' if qual else f':{c.get("name")}'
                a = {'QName': q, 'Type': 'StringValue'}
                if c.get('use') == 'required':
                    a['Validators'] = [{'Name': 'RequiredValidator'}]
                out.append(a)
            elif c.tag == XS + 'attributeGroup' and c.get('ref'):
                u, l = res(c.get('ref'), pm, tns)
                grp = attr_groups.get((u, l))
                if grp is not None:
                    attrs_of(grp[0], grp[1], grp[2], out)
            elif c.tag in (XS + 'complexContent', XS + 'simpleContent', XS + 'extension', XS + 'restriction'):
                if c.get('base'):
                    u, l = res(c.get('base'), pm, tns)
                    b = iso.get(u, {}).get('ct', {}).get(l)
                    if b is not None:
                        attrs_of(b[0], b[1], b[2], out)
                attrs_of(c, pm, tns, out)

    def particle_of(node, pm, tns):
        """The SDK-shaped particle of an ISO content model (or None for empty content)."""
        for c in node:
            if c.tag in (XS + 'sequence', XS + 'choice', XS + 'all', XS + 'group'):
                return conv(c, pm, tns)
            if c.tag == XS + 'complexContent':
                for e in c:
                    if e.tag in (XS + 'extension', XS + 'restriction'):
                        base = None
                        if e.tag == XS + 'extension' and e.get('base'):
                            u, l = res(e.get('base'), pm, tns)
                            b = iso.get(u, {}).get('ct', {}).get(l)
                            if b is not None:
                                base = particle_of(b[0], b[1], b[2])
                        own = particle_of(e, pm, tns)
                        items = [x for x in (base, own) if x is not None]
                        if not items:
                            return None
                        return items[0] if len(items) == 1 else {'Kind': 'Sequence', 'Items': items}
        return None

    def conv(c, pm, tns):
        o = occurs(c)
        if c.tag == XS + 'element':
            if c.get('ref'):
                u, l = res(c.get('ref'), pm, tns)
                g = iso.get(u, {}).get('el', {}).get(l)
                tq = res(g[0].get('type'), g[1], g[2]) if g is not None and g[0].get('type') else None
            else:
                u, l = tns, c.get('name')
                tq = res(c.get('type'), pm, tns) if c.get('type') else None
            if u in ext_uris:
                return None
            n = sdk_type_for(u, l, tq)
            if n is None:
                return None
            p = {'Name': n}
        elif c.tag == XS + 'any':
            p = {'Kind': 'Any', 'Namespace': c.get('namespace', '##any')}
        elif c.tag == XS + 'group':
            u, l = res(c.get('ref'), pm, tns)
            g = iso.get(u, {}).get('grp', {}).get(l)
            if g is None:
                return None
            inner = [conv(x, g[1], g[2]) for x in g[0] if x.tag in (XS + 'sequence', XS + 'choice', XS + 'all')]
            inner = [x for x in inner if x is not None]
            p = {'Kind': 'Group', 'Items': inner}
        else:
            kind = {'sequence': 'Sequence', 'choice': 'Choice', 'all': 'All'}[c.tag[len(XS):]]
            items = [conv(x, pm, tns) for x in c if x.tag in (XS + 'element', XS + 'sequence', XS + 'choice', XS + 'group', XS + 'any', XS + 'all')]
            p = {'Kind': kind, 'Items': [x for x in items if x is not None]}
        if o:
            p['Occurs'] = o
        return p

    def fill(t, ct):
        node, pm, tns = ct
        attrs = []
        attrs_of(node, pm, tns, attrs)
        t['Attributes'] = attrs
        simple = any(c.tag == XS + 'simpleContent' for c in node)
        if simple:
            t['BaseClass'] = 'OpenXmlLeafTextElement'
            return
        p = particle_of(node, pm, tns)
        if p is None:
            t['BaseClass'] = 'OpenXmlLeafElement'
        else:
            t['Particle'] = p

    attr_groups = {}
    for f in sorted(glob.glob(os.path.join(iso_dir, '*.xsd'))):
        root = ET.parse(f).getroot()
        tns = root.get('targetNamespace')
        pm = {}
        for ev, (p, u) in ET.iterparse(f, events=['start-ns']):
            pm.setdefault(p, u)
        for c in root:
            if c.tag == XS + 'attributeGroup':
                attr_groups[(tns, c.get('name'))] = (c, pm, tns)

    # ---- the ISO order of a type's elements, and the names in an SDK particle ----
    def iso_order(node, pm, tns, out, open_=()):
        # a group or base type already being expanded on this path is a cycle: not expanded again
        for c in node:
            if c.tag == XS + 'element':
                if c.get('ref'):
                    u, l = res(c.get('ref'), pm, tns)
                    g = iso.get(u, {}).get('el', {}).get(l)
                    tq = res(g[0].get('type'), g[1], g[2]) if g is not None and g[0].get('type') else None
                else:
                    u, l = tns, c.get('name')
                    tq = res(c.get('type'), pm, tns) if c.get('type') else None
                out.append((u, l, tq, c))
            elif c.tag in (XS + 'sequence', XS + 'choice', XS + 'all'):
                iso_order(c, pm, tns, out, open_)
            elif c.tag == XS + 'group':
                u, l = res(c.get('ref'), pm, tns)
                g = iso.get(u, {}).get('grp', {}).get(l)
                if g is not None and ('g', u, l) not in open_:
                    iso_order(g[0], g[1], g[2], out, open_ + (('g', u, l),))
            elif c.tag in (XS + 'complexContent', XS + 'extension', XS + 'restriction'):
                if c.get('base'):
                    u, l = res(c.get('base'), pm, tns)
                    b = iso.get(u, {}).get('ct', {}).get(l)
                    if b is not None and ('t', u, l) not in open_:
                        iso_order(b[0], b[1], b[2], out, open_ + (('t', u, l),))
                iso_order(c, pm, tns, out, open_)

    def elem_of(item):
        n = item['Name'].split('/', 1)[1]
        p, l = n.split(':', 1)
        return prefix_uri.get(p), l

    def sdk_names(p, out):
        if p.get('Kind', 'Element') == 'Element':
            out.append(elem_of(p))
        for i in p.get('Items', []):
            sdk_names(i, out)

    def find_container(p, name):
        """The Items list holding the element `name`, and its index."""
        for i, it in enumerate(p.get('Items', [])):
            if it.get('Kind', 'Element') == 'Element' and elem_of(it) == name:
                return p, i
            r = find_container(it, name)
            if r:
                return r
        return None

    def part_holder(t):
        seen = set()
        while t is not None and t['Name'] not in seen:
            if 'Particle' in t:
                return t
            seen.add(t['Name'])
            c = abstract.get(t['BaseClass'], [])
            t = c[0] if c else None
        return None

    added = switched = 0
    for n in list(types):
        t = types[n]
        if n.endswith('/') or t.get('IsoMade') or '/' not in n:
            continue
        tp, ctname = n.split('/')[0].split(':', 1)
        ct = iso.get(prefix_uri.get(tp), {}).get('ct', {}).get(ctname)
        if ct is None:
            continue
        holder = part_holder(t)
        if holder is None:
            continue
        order = []
        iso_order(ct[0], ct[1], ct[2], order)
        have = []
        sdk_names(holder['Particle'], have)
        locals_have = {l for u, l in have}
        names = [(u, l) for u, l, _, _ in order]
        for k, (u, l, tq, enode) in enumerate(order):
            if (u, l) in have or l in locals_have or u in ext_uris:
                continue
            sn = sdk_type_for(u, l, tq)
            if sn is None:
                continue
            lo = int(enode.get('minOccurs', '1'))
            mx = enode.get('maxOccurs', '1')
            item = {'Name': sn, 'Occurs': [{'Min': 0, 'Max': 0 if mx == 'unbounded' else int(mx)}] if mx != 'unbounded' else [{'Min': 0}]}
            spot = None
            for j in range(k - 1, -1, -1):
                if names[j] in have:
                    spot = find_container(holder['Particle'], names[j])
                    if spot:
                        spot = (spot[0], spot[1] + 1)
                        break
            if spot is None:
                for j in range(k + 1, len(names)):
                    if names[j] in have:
                        spot = find_container(holder['Particle'], names[j])
                        if spot:
                            break
            if spot is None:
                log.append(f'no place for {l} in {n}')
                continue
            spot[0]['Items'].insert(spot[1], item)
            have.append((u, l))
            locals_have.add(l)
            added += 1
            log.append(f'{n}: + {sn}')
        # a repeated choice in ISO where the SDK fixes one order of the same elements
        top = next((c for c in ct[0] if c.tag in (XS + 'sequence', XS + 'choice', XS + 'all')), None)
        sp = holder['Particle']
        if (top is not None and top.tag == XS + 'choice' and top.get('maxOccurs') == 'unbounded' and sp.get('Kind') == 'Sequence'
                and all(it.get('Kind', 'Element') == 'Element' for it in sp.get('Items', []))):
            holder['Particle'] = {'Kind': 'Choice', 'Items': sp['Items'], 'Occurs': [{'Min': 0}]}
            switched += 1
            log.append(f'{n}: any order (ISO: a repeated choice)')
    return added, switched, len(made)
