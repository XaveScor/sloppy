"""Project snapshots. Layout is the only part of the model containing paths."""
from collections import defaultdict
from . import sloppy
from .store import digest, encode


def identity(*parts):
    return digest(encode(parts))


def validate(path):
    if not path or '\0' in path or any(part.lower() in ('', '.', '..', '.git', '.astik')
                                      for part in path.split('/')):
        raise ValueError(f'invalid project path {path!r}')


def module(store, tree, previous):
    previous_key = previous
    previous = store.load('module', previous) if previous else {}
    result = {k: tree[k] for k in ('header', 'imports', 'tail') if k in tree}
    result['declarations'] = {}
    for section in sloppy.SECTIONS:
        for node in tree[section]:
            name = node['name']
            key = ('test:' if node.get('testing') else 'item:') + name
            if key in result['declarations']:
                raise ValueError('duplicate declaration ' + name)
            prior = previous.get('declarations', {}).get(key, {})
            signature = node.copy()
            docs = signature.pop('documentation')
            body = signature.pop('body', None)
            spelling = {k: signature.pop(k) for k in ('body_source', 'signature_source', 'prefix')
                        if k in signature}
            result['declarations'][key] = dict(
                **spelling,
                section=section,
                documentation=store.save('documentation', docs, prior.get('documentation')),
                signature=store.save('signature', signature, prior.get('signature')),
                body=store.save('body', body, prior.get('body')) if body is not None else None)
    return store.save('module', result, previous_key)


def tree(store, key):
    unit = store.load('module', key)
    result = dict(header=unit['header'], imports=unit['imports'], tag='File')
    if 'tail' in unit:
        result['tail'] = unit['tail']
    result.update({k: [] for k in sloppy.SECTIONS})
    for item in unit['declarations'].values():
        node = store.load('signature', item['signature'])
        for k in ('body_source', 'signature_source', 'prefix'):
            if k in item:
                node[k] = item[k]
        node['documentation'] = store.load('documentation', item['documentation'])
        if item['body']:
            node['body'] = store.load('body', item['body'])
        result[item['section']].append(node)
    for k in sloppy.SECTIONS:
        result[k].sort(key=lambda n: n['name'])
    return result


def manifest(store, rev):
    if not rev:
        return {}
    commit = store.load('commit', rev)
    return store.load('snapshot', commit['snapshot'])


def snapshot(store, rev):
    if not rev:
        return {}, {}
    snap = manifest(store, rev)
    return store.load('layout', snap['layout']), store.load('project', snap['project'])


def commit(store, parents, layout, project, message, **metadata):
    paths = set()
    if layout.keys() != project.keys():
        raise ValueError('incomplete layout')
    for path, mode in layout.values():
        validate(path)
        if path in paths or mode not in (0o644, 0o755):
            raise ValueError('invalid or duplicate layout entry ' + path)
        paths.add(path)
    for path in paths:
        parts = path.split('/')
        if any('/'.join(parts[:i]) in paths for i in range(1, len(parts))):
            raise ValueError('file shadows directory ' + path)
    base = store.load('commit', parents[0])['snapshot'] if parents else None
    previous = store.load('snapshot', base) if base else {}
    # Freeze the checked projection in the same transaction as the AST.
    # Historical exports need neither this parser nor this printer.
    sources = {}
    for oid, (kind, key) in project.items():
        path = layout[oid][0]
        if kind in ('module', 'tests'):
            sources[oid] = checked_source(store, path, kind, key)
        else:
            store.get(kind, key)
    snap = store.save('snapshot', dict(
        schema=sloppy.SCHEMA, sources=sources,
        layout=store.save('layout', layout, previous.get('layout')),
        project=store.save('project', project, previous.get('project'))))
    return store.save('commit', dict(parents=parents, snapshot=snap, message=message, **metadata))


def checked_source(store, path, kind, key):
    cache_key = identity(sloppy.codec_version(), kind, key)
    cached = store.db.execute('SELECT value FROM rendered WHERE key=?', (cache_key,)).fetchone()
    if cached:
        store.get('source', cached[0])
        return cached[0]
    try:
        data = sloppy.render(tree(store, key), kind == 'tests')
    except (ValueError, KeyError, IndexError, TypeError) as e:
        raise ValueError(f'{path}: cannot export module: {e}') from e
    source = store.put('source', data)
    store.db.execute('INSERT INTO rendered VALUES(?,?)', (cache_key, source))
    return source


def resource(data):
    try:
        data.decode()
        return 'blob' if b'\0' in data else 'text'
    except UnicodeDecodeError:
        return 'blob'


def combine(store, keys):
    if len(keys) == 1:
        return keys[0]
    declarations, imports = {}, {}
    header = None
    tail = []
    for key in keys:
        fragment = store.load('module', key)
        tail.extend(fragment.get('tail', []))
        h = fragment['header']
        if header is not None and h.get('name') != header.get('name'):
            raise ValueError('conflicting module headers')
        if header is None:
            header = h
        else:
            for field in ('documentation', 'prefix', 'signature_source'):
                if h.get(field):
                    if header.get(field) and header[field] != h[field]:
                        raise ValueError('conflicting module comments')
                    header[field] = h[field]
        for item in fragment['imports']:
            name = item['name']
            if name in imports and imports[name] != item:
                raise ValueError('conflicting import ' + name)
            imports[name] = item
        for name, decl in fragment['declarations'].items():
            if name in declarations:
                raise ValueError('duplicate declaration ' + name)
            declarations[name] = decl
    unit = dict(header=header, imports=[imports[k] for k in sorted(imports)], declarations=declarations)
    if tail:
        unit['tail'] = tail
    return store.save('module', unit)


def reconcile(store, previous, current):
    """Local declaration IDs survive moves and unambiguous name-only changes."""
    if not previous or current == previous:
        return current
    old = store.load('module', previous)['declarations']
    unit = store.load('module', current)
    fresh = unit['declarations']
    existing = {}
    removed, added = defaultdict(list), defaultdict(list)

    def describe(item):
        sig = store.load('signature', item['signature'])
        name = ('test:' if sig.get('testing') else 'item:') + sig.pop('name')
        return name, identity(sig, item['body'])

    for key, item in old.items():
        name, shape = describe(item)
        existing[name] = key
        if name not in fresh:
            removed[shape].append(key)
    for name, item in fresh.items():
        if name not in existing:
            added[describe(item)[1]].append(name)
    for shape, names in added.items():
        if len(names) == len(removed[shape]) == 1:
            existing[names[0]] = removed[shape][0]
    stable = {}
    for name, item in fresh.items():
        key = existing.get(name, identity(previous, name) if name in old else name)
        if key in stable:
            raise ValueError('duplicate declaration identity')
        stable[key] = item
    if stable == fresh:
        return current
    unit['declarations'] = stable
    return store.save('module', unit, previous)


def project_units(store, files, prior, archive):
    """Lower input fragments into logical modules before assigning any identities."""
    store.db.execute('CREATE TABLE IF NOT EXISTS parsed (key TEXT PRIMARY KEY, value TEXT)')
    units, fragments, aliases = {}, defaultdict(list), {}
    for path, (mode, data) in sorted(files.items()):
        validate(path)
        old_kind, old_key = prior.get(path, (None, None))
        kind = resource(data)
        if path.endswith('.sloppy'):
            tests = path.endswith('.test.sloppy')
            kind = 'tests' if tests else 'module'
            cache_key = identity(sloppy.codec_version(), kind, digest(data))
            cached = store.db.execute('SELECT value FROM parsed WHERE key=?', (cache_key,)).fetchone()
            if cached:
                key = cached[0]
            else:
                try:
                    parsed = sloppy.parse(data, tests)
                except sloppy.ParseError as error:
                    if not archive:
                        raise ValueError(f'{path}: {error}') from error
                    kind = 'archive'
                except ValueError as error:
                    raise ValueError(f'{path}: {error}') from error
                else:
                    key = module(store, parsed, old_key if old_kind == kind else None)
                    store.db.execute('INSERT INTO parsed VALUES(?,?)', (cache_key, key))
            if kind in ('module', 'tests'):
                target = path
                if not tests:
                    header = store.load('module', key)['header']
                    if header['tag'] == 'Header':
                        folder, slash, _ = path.rpartition('/')
                        target = folder + slash + header['name'] + '.sloppy'
                        aliases[path[:-7] + '.test.sloppy'] = target[:-7] + '.test.sloppy'
                fragments[kind, target].append((mode, key))
                continue
        units[path] = (mode, kind, store.put(kind, data, old_key if old_kind == kind else None))

    groups = defaultdict(list)
    for (kind, target), items in fragments.items():
        groups[kind, aliases.get(target, target)].extend(items)
    for (kind, target), items in groups.items():
        modes = {mode for mode, _ in items}
        if len(modes) > 1 or target in units:
            raise ValueError('conflicting output ' + target)
        key = combine(store, [k for _, k in items])
        old_kind, previous = prior.get(target, (None, None))
        if old_kind == kind:
            key = reconcile(store, previous, key)
        units[target] = (modes.pop(), kind, key)
    return units


def ingest(store, files, parents, message, *, archive=False, **metadata):
    old_layout, old = snapshot(store, parents[0] if parents else None)
    by_path = {path: key for key, (path, _) in old_layout.items()}
    prior = {path: old[key] for path, key in by_path.items()}
    if parents and manifest(store, parents[0]).get('schema') != sloppy.SCHEMA:
        prior = {}
    units = project_units(store, files, prior, archive)
    layout, project = {}, {}
    # Reuse identities for unambiguous moves, including across directories.
    missing, added = defaultdict(list), defaultdict(list)
    for path, oid in by_path.items():
        if path not in units:
            missing[tuple(old[oid])].append(oid)
    for path, (mode, kind, value) in units.items():
        oid = by_path.get(path, identity(parents, path))
        layout[oid] = [path, mode]
        project[oid] = [kind, value]
        if path not in by_path:
            added[kind, value].append(oid)
    for item, candidates in added.items():
        if len(candidates) == len(missing[item]) == 1:
            new, original = candidates[0], missing[item][0]
            layout[original] = layout.pop(new)
            project[original] = project.pop(new)
    return commit(store, parents, layout, project, message, **metadata)


def materialize(store, rev):
    snap = manifest(store, rev)
    layout, project = snapshot(store, rev)
    for oid, (path, mode) in layout.items():
        validate(path)
        kind, value = project[oid]
        if kind in ('module', 'tests') and 'schema' in snap:
            if oid not in snap.get('sources', {}):
                raise ValueError(f'{path}: missing saved source')
            data = store.get('source', snap['sources'][oid])
        elif kind in ('module', 'tests'):
            # Snapshots written before versioning have no saved projection.
            try:
                data = sloppy.render(tree(store, value), kind == 'tests')
            except ValueError as e:
                raise ValueError(f'{path}: {e}') from e
        else:
            data = store.get(kind, value)
        yield path, mode, data


def history(store, rev):
    pending, seen = [rev], set()
    while pending:
        key = pending.pop()
        if key not in seen:
            seen.add(key)
            yield key
            pending.extend(reversed(store.load('commit', key)['parents']))


def merge_value(base, left, right):
    if left == right or right == base:
        return left
    if left == base:
        return right
    if all(isinstance(v, dict) for v in (base, left, right)):
        result = {}
        absent = object()
        for key in base.keys() | left.keys() | right.keys():
            value = merge_value(*(v.get(key, absent) for v in (base, left, right)))
            if value is not absent:
                result[key] = value
        return result
    raise ValueError('merge conflict')


def merge(store, left, right):
    ancestors = set(history(store, left))
    common = next((k for k in history(store, right) if k in ancestors), None)
    if common in (left, right):
        return right if common == left else left
    for rev in (common, left, right):
        if rev and manifest(store, rev).get('schema') != sloppy.SCHEMA:
            raise ValueError('incompatible AST schema for merge')
    snapshots = [snapshot(store, rev) for rev in (common, left, right)]
    layouts, projects = zip(*snapshots)
    for project in projects:
        for oid, (kind, key) in project.items():
            if kind in ('module', 'tests'):
                project[oid] = dict(kind=kind, unit=store.load('module', key))
    merged = merge_value(*projects)
    for oid, entry in merged.items():
        if isinstance(entry, dict):
            names = set()
            for item in entry['unit']['declarations'].values():
                sig = store.load('signature', item['signature'])
                name = (sig.get('testing', False), sig['name'])
                if name in names:
                    raise ValueError('merge conflict: duplicate declaration ' + name[1])
                names.add(name)
            merged[oid] = [entry['kind'], store.save('module', entry['unit'])]
    return commit(store, [left, right], merge_value(*layouts), merged, 'merge ' + right)
