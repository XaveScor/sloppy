"""Projection of the generated Sloppy AST. Positions and spelling never enter snapshots."""
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parent.parent
FIELDS = {tag: names for tag, *names in
          (line.split() for line in (ROOT / 'fields').read_text().splitlines())}
SECTIONS = ('constants', 'nominal', 'records', 'functions')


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


def parse(data, tests):
    raw = codec('encode', data, tests)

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
    for section in (*SECTIONS, 'imports'):
        file[section].sort(key=lambda item: item['name'])
    return file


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
    return ''.join('// ' + line + '\n' for line in item['documentation'])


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
    return head + (';' if n['external'] else ' ' + block(n['body']))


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
        parts.append(docs(header) + 'module ' + header['name'] + ';')
    parts.extend(docs(i) + 'import ' + i['name'] + ';' for i in file['imports'])
    parts.extend(declaration(n) for k in SECTIONS for n in file[k])
    source = '\n'.join(parts).encode('latin1')
    result = codec('format', source, tests)
    if parse(result, tests) != file:
        raise ValueError('projection changed the AST')
    return result
