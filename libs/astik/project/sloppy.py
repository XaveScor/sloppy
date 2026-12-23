"""Checked projection of the generated Sloppy AST and its comments."""
from pathlib import Path
import subprocess
import tempfile
from functools import cache

from .store import digest, encode

ROOT = Path(__file__).resolve().parent.parent
FIELDS = {tag: names for tag, *names in
          (line.split() for line in (ROOT / 'fields').read_text().splitlines())}
# The generated visitor covers union variants as well as record fields.
SCHEMA = digest(encode(['astik-project-v2', digest((ROOT / 'fields').read_bytes()),
                        digest((ROOT / 'tree.sloppy').read_bytes())]))
SECTIONS = ('constants', 'nominal', 'records', 'functions')


@cache
def codec_version():
    # A grammar or formatter change can affect parsing without changing the schema.
    files = (ROOT / 'astik-local', Path(__file__), Path(__file__).with_name('model.py'))
    return digest(encode([SCHEMA, *(digest(path.read_bytes()) for path in files)]))


class ParseError(ValueError):
    pass


def codec(op, data, tests):
    with tempfile.NamedTemporaryFile() as f:
        f.write(data)
        f.flush()
        p = subprocess.run([ROOT / 'astik', op, 'tests' if tests else 'source', f.name],
                           capture_output=True)
        if p.returncode:
            message = p.stderr.decode(errors='replace').strip()
            if op == 'encode' and p.returncode == 1 and message.startswith(f.name + ':'):
                raise ParseError(message[len(f.name) + 1:])
            raise ValueError(message or 'Sloppy codec failed')
        return p.stdout


def decode(data, tests):
    starts, marks, raw = codec('encode', data, tests).split(b'\n', 2)

    def nodes(pos, end, parent):
        while pos < end:
            sep = raw.index(b':', pos)
            stop = sep + 1 + int(raw[pos:sep])
            name = raw.index(b':', sep + 1, stop)
            tag = raw[sep + 1:name].decode()
            start = name + 1
            if tag.startswith('['):
                yield list(nodes(start, stop, tag))
            elif tag in FIELDS:
                yield dict(zip(FIELDS[tag], nodes(start, stop, tag), strict=True), tag=tag)
            else:
                # Latin-1 is a reversible byte mapping, including non-UTF8 literals.
                value = raw[start:stop].decode('latin1')
                if parent == 'Expr':
                    yield dict(tag=tag, value=value)
                elif tag == 'bool':
                    yield value == '1'
                else:
                    yield value
            pos = stop
        if pos != end:
            raise ValueError('invalid AST record length')

    file, = nodes(0, len(raw), '')
    return file, starts, marks


def parse(data, tests, *, formatted=False):
    file, starts, marks = decode(data, tests)
    if b':' in marks:
        # Normalize whitespace before retaining commented fragments. Never let
        # formatting change which comments the parser treats as documentation.
        if not formatted:
            normalized = codec('format', data, tests)
            if normalized != data:
                other, starts, marks = decode(normalized, tests)
                if other != file:
                    raise ValueError('formatter changed the AST')
                data = normalized
        attach_comments(file, starts, marks, data.decode('latin1'))
    for section in (*SECTIONS, 'imports'):
        file[section].sort(key=lambda item: item['name'])
    return file


def attach_comments(file, starts, marks, source):
    """Keep detached lines and only those formatted fragments that need spelling."""
    items = [file['header']] if file['header']['tag'] == 'Header' else []
    for section in ('imports', *SECTIONS):
        items.extend(file[section])
    ordered = sorted(zip(map(int, starts.split()), items, strict=True), key=lambda pair: pair[0])
    positions = [tuple(map(int, mark.split(b':'))) for mark in marks.split()]

    def detached(end, owner, key):
        # Only consume comments separated from the boundary by whitespace.
        lines = []
        while positions and len(positions[-1]) == 2:
            pos, stop = positions[-1]
            if source[stop:end].strip():
                break
            lines.append(source[pos:stop])
            positions.pop()
            end = pos
        if lines:
            owner[key] = list(reversed(lines))
        return end

    end = detached(len(source), file, 'tail')
    for start, item in reversed(ordered):
        inside = []
        block_start = None
        while positions and positions[-1][0] >= start:
            mark = positions.pop()
            if len(mark) == 1:
                if block_start is None:
                    block_start = mark[0]
            else:
                inside.append(mark[0])
        if item['tag'] == 'Function' and not item['external']:
            if block_start is None:
                raise ValueError('missing function block')
            if any(pos > block_start for pos in inside):
                item['body_source'] = source[block_start:end].rstrip()
            inside = [pos for pos in inside if pos < block_start]
            end = block_start
        # Field documentation already lives in the record AST.
        if item['tag'] == 'Record' and len(inside) == sum(len(f['documentation']) for f in item['fields']):
            inside = []
        if inside:
            item['signature_source'] = source[start:end].rstrip()
        end = start
        for _ in item['documentation']:
            if not positions or len(positions[-1]) != 2:
                raise ValueError('missing documentation span')
            end, _ = positions.pop()
        end = detached(end, item, 'prefix')
    if positions:
        raise ValueError('unattached comment')


def quoted(value, quote='"'):
    escapes = {'\n': r'\n', '\r': r'\r', '\t': r'\t', '\0': r'\0',
               '\\': r'\\', quote: '\\' + quote}
    return quote + ''.join(escapes.get(c, c if ' ' <= c <= '~' else f'\\x{ord(c):02x}')
                           for c in value) + quote


def join(items, sep=', '):
    return sep.join(write(i) for i in items)


def angles(items):
    return '<' + join(items) + '>' if items else ''


def block(items):
    return '{ ' + join(items, ' ') + ' }'


def docs(item):
    prefix = ''.join(line + '\n\n' for line in item.get('prefix', []))
    return prefix + ''.join('// ' + line + '\n' for line in item['documentation'])


def conditions(item):
    return ''.join(' satisfies ' + write(e) for e in item['conditions'])


def signature(n):
    out = write(n['output'])
    labels = n.get('outputs', [])
    if len(labels) == 1:
        out = labels[0] + ': ' + out
    elif labels:
        args = n['output']['arguments_list']
        out = '(' + ', '.join(k + ': ' + write(v) for k, v in zip(labels, args, strict=True)) + ')'
    if n['failures']:
        out = 'Result<' + out + ', ' + join(n['failures'], ' | ') + '>'
    return '(' + join(n['params']) + ') -> ' + out


def declaration(n):
    if 'signature_source' in n:
        head = docs(n) + n['signature_source']
        if n['tag'] != 'Function' or n['external']:
            return head
        return head + '\n' + (n.get('body_source') or block(n['body']))
    head = docs(n) + ('pub ' if n.get('public') else '')
    name = n['name'] + angles(n.get('generics', []))
    if n['tag'] == 'Constant':
        return head + 'const ' + name + ': ' + n['base'] + ' = ' + write(n['value']) + ';'
    if n['tag'] == 'Nominal':
        bind = n['binder'] + ': ' if n['binder'] else ''
        return head + 'type ' + name + ' = ' + bind + join(n['variants'], ' | ') + conditions(n) + ';'
    if n['tag'] == 'Record':
        head += ('resource ' if n['linear'] else 'struct ') + name
        if n['cleanup_fn']:
            head += ' cleanup ' + n['cleanup_fn']
        fields = []
        for field in n['fields']:
            private = 'private ' if field['hidden'] and not n['linear'] else ''
            fields.append(docs(field) + private + write(field))
        return head + ' {\n' + ',\n'.join(fields) + ' }'
    if n['external']:
        head += 'extern "C" '
    if n['asynchronous']:
        head += 'async '
    if n['is_pure']:
        head += 'pure '
    if n['testing']:
        head += 'test ' + name
        if n['failures']:
            head += ' -> Result<void, ' + join(n['failures'], ' | ') + '>'
    else:
        head += 'fn ' + name + signature(n)
    head += ''.join(' satisfies ' + write(e) for e in n['pre'])
    return head + (';' if n['external'] else ' ' + (n.get('body_source') or block(n['body'])))


PRECEDENCE = {op: rank for rank, group in enumerate(
    ['||', '&&', 'satisfies', '== !=', '< > <= >=', '|', '^', '&', '<< >>', '+ -', '* / %'], 1)
    for op in group.split()}


def write(n, rank=0):
    if isinstance(n, list):
        return '[' + join(n) + ']'
    t = n['tag']
    name = n.get('name', '')
    def field(key, prec=0):
        return write(n[key], prec)

    if t in ('Expr', 'Stmt'):
        return field('kind', rank)
    if t == 'Absent':
        return ''
    if t == 'Integer':
        return ('-' if n['negative'] else '') + n['magnitude']
    if t == 'bool':
        return 'true' if n['value'] == '1' else 'false'
    if t == 'byte':
        return quoted(chr(int(n['value'])), "'")
    if t in ('bytes', 'str'):
        return ('b' if t == 'bytes' else '') + quoted(n['value'])
    if t in ('Variable', 'Primitive'):
        return name
    if t == 'Named':
        args = n['arguments_list']
        return '(' + join(args) + ')' if name == '$tuple' else name + angles(args)
    if t == 'List':
        return '[' + (n['binder'] + ': ' if n['binder'] else '') + field('item') + conditions(n) + ']'
    if t == 'Loan':
        return 'borrow ' + field('target')
    if t in ('Binding', 'ErrorType'):
        return (name + ': ' if name else '') + field('ty')
    if t == 'Generic':
        return name + (': fn' + signature(n['callback']) if n['callback']['tag'] != 'Absent' else '')
    if t == 'Arg':
        label = n['label']
        if label:
            value = n['value']['kind']
            prefix = ''
            if isinstance(value, dict) and value['tag'] in ('Borrow', 'Move'):
                prefix = value['tag'].lower() + ' '
                value = value['value']['kind']
            if value == dict(tag='Variable', name=label):
                return prefix + '.' + label
        return (label + ': ' if label else '') + field('value')
    if t == 'Construct':
        return 'new ' + field('ty') + ' { ' + join(n['fields']) + ' }'
    if t == 'Call':
        prefix = ('try ' if n['propagate'] else '') + ('await ' if n['awaited'] else '')
        return prefix + ('' if name == '$tuple' else name) + angles(n['types']) + '(' + join(n['arguments_list']) + ')'
    if t == 'Binary':
        prec = PRECEDENCE[n['op']]
        value = field('left', prec) + ' ' + n['op'] + ' ' + field('right', prec + 1)
        return '(' + value + ')' if prec < rank else value
    if t in ('Unary', 'Borrow', 'Move'):
        op = n.get('op', t.lower())
        value = op + ' ' + field('value', 12)
        if op == '-' and isinstance(n['value']['kind'], dict) and n['value']['kind']['tag'] == 'Integer':
            value = '-(' + field('value') + ')'
        return '(' + value + ')' if rank > 12 else value
    if t == 'Field':
        return field('base', 13) + '.' + name
    if t == 'Subscript':
        return field('base', 13) + '[' + field('index') + ']'
    if t in ('Slice', 'Pattern'):
        span = field('start')
        if t == 'Slice' or field('end'):
            span += ('..=' if n['inclusive'] else '..') + field('end')
        return field('base', 13) + '[' + span + ']' if t == 'Slice' else span
    if t == 'Choice':
        value = n['value']['kind']
        if isinstance(value, dict) and value.get('name') == '$try':
            args = value['arguments_list']
            start = write(args[0]) if len(args) == 1 else 'try (' + join(args) + ')'
            if not n['cases']:
                return start
            start += ' match'
        else:
            start = 'match ' + field('value')
        return start + ' { ' + join(n['cases']) + ' }'
    if t == 'Case':
        act = n['action']
        return selector(n['selector']) + ' => ' + (block(act) if isinstance(act, list) else write(act))
    if t == 'Bind':
        return ('var ' if n['mutable'] else 'let ') + name + ': ' + field('ty') + conditions(n) + ' = ' + field('value') + ';'
    if t == 'Guard':
        return 'let ' + field('binding') + conditions(n) + ' = ' + field('value') + ' else ' + block(n['failure'])
    if t == 'Unpack':
        names = n['names']
        return 'let ' + (names[0] if len(names) == 1 else '(' + ', '.join(names) + ')') + ' = ' + field('value') + ';'
    if t == 'Assign':
        return field('target') + ' ' + n['op'] + ' ' + field('value') + ';'
    if t == 'Push':
        return 'push(' + field('target') + ', ' + field('item') + ');'
    if t == 'Invoke':
        return field('value') + ';'
    if t in ('If', 'IfLet'):
        yes = n['yes']
        if t == 'IfLet':
            condition = 'let ' + yes['name'] + ': ' + write(yes['ty']) + ' = ' + field('value')
            yes = yes['body']
        else:
            condition = field('condition')
        return 'if ' + condition + ' ' + block(yes) + (' else ' + block(n['no']) if n['no'] else '')
    if t == 'While':
        return 'while ' + field('condition') + ' ' + block(n['body'])
    if t == 'For':
        bounds = field('value')
        if field('end'):
            bounds += ('..=' if n['inclusive'] else '..') + field('end')
        return 'for ' + (n['index'] + ', ' if n['index'] else '') + name + ' in ' + bounds + ' ' + block(n['body'])
    if t == 'ReturnError':
        return 'return err(' + field('value') + ');'
    if t == 'Return':
        return 'return ' + field('value') + ';'
    if t in ('Break', 'Continue'):
        return t.lower() + ';'
    raise ValueError('unsupported node ' + t)


def selector(n):
    if isinstance(n, list):
        return join(n) or 'else'
    if n['tag'] == 'Product':
        return '(' + ', '.join(selector(i) for i in n['items']) + ')'
    return '(' + write(n) + ')'


def render(file, tests):
    parts = []
    header = file['header']
    if header['tag'] == 'Header':
        parts.append(docs(header) + header.get('signature_source', 'module ' + header['name'] + ';'))
    parts.extend(docs(i) + i.get('signature_source', 'import ' + i['name'] + ';') for i in file['imports'])
    parts.extend(declaration(n) for k in SECTIONS for n in file[k])
    parts.extend(file.get('tail', []))
    source = '\n'.join(parts).encode('latin1')
    result = codec('format', source, tests)
    if parse(result, tests, formatted=True) != file:
        raise ValueError('projection changed the AST')
    return result
