"""Command line for mixed projects. Keep adapters out of the object store."""
import argparse
import sqlite3
import sys
import zlib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from project import fs, model
from project.git import Git
from project.store import Store


def arguments():
    p = argparse.ArgumentParser(prog='astik project')
    p.add_argument('-C', '--root', default='.', help='directory containing .astik')
    p.add_argument('-b', '--branch', default='main')
    sub = p.add_subparsers(dest='op', required=True)
    for op in ('import', 'status'):
        cmd = sub.add_parser(op)
        cmd.add_argument('directory')
        cmd.add_argument('--exclude', action='append', default=[], help='exact project-relative path')
        if op == 'import':
            cmd.add_argument('-m', '--message', required=True)
    cmd = sub.add_parser('export')
    cmd.add_argument('directory')
    cmd.add_argument('--rev')
    cmd = sub.add_parser('git-import')
    cmd.add_argument('repo')
    cmd.add_argument('ref', nargs='?', default='HEAD')
    cmd.add_argument('--archive-legacy', action='store_true',
                     help='allow unparseable Sloppy as bytes in ancestors only')
    cmd = sub.add_parser('git-export')
    cmd.add_argument('repo')
    cmd.add_argument('ref', help='local branch name (fast-forward only)')
    for op in ('branch', 'merge'):
        sub.add_parser(op).add_argument('name')
    for op in ('log', 'pack', 'verify'):
        sub.add_parser(op)
    return p.parse_args()


def run(s, a):
    tip = s.ref(a.branch)
    if a.op == 'pack':
        print(s.compact())
        return
    if a.op == 'verify':
        count = 0
        for key, in s.db.execute('SELECT id FROM objects'):
            s.raw(key)
            count += 1
        print(count, 'objects verified')
        return
    if a.op == 'git-import':
        rev = Git(s, a.repo).read(a.ref, a.archive_legacy)
        if tip and tip not in model.history(s, rev):
            raise ValueError('divergent history, import into another branch and merge')
        count = s.db.execute('SELECT count(*) FROM objects').fetchone()[0]
        print(count, 'objects')
    elif a.op in ('import', 'status'):
        files = fs.scan(a.directory, a.exclude)
        rev = model.ingest(s, files, [tip] if tip else [], getattr(a, 'message', 'status'))
        before, after = model.snapshot(s, tip), model.snapshot(s, rev)
        if tip and before == after and (a.op == 'status' or
                model.manifest(s, tip).get('schema') == model.manifest(s, rev)['schema']):
            print('clean')
            return
        if a.op == 'status':
            for key in sorted(before[0].keys() | after[0].keys()):
                if any(b.get(key) != c.get(key) for b, c in zip(before, after)):
                    print((after[0].get(key) or before[0][key])[0])
            return
    elif not tip:
        raise ValueError('unknown branch ' + a.branch)
    elif a.op == 'export':
        fs.export(s, (s.ref(a.rev) or a.rev) if a.rev else tip, a.directory)
        return
    elif a.op == 'git-export':
        print(Git(s, a.repo).publish(tip, a.ref))
        return
    elif a.op == 'branch':
        if s.ref(a.name):
            raise ValueError('branch exists')
        s.update(a.name, tip)
        return
    elif a.op == 'merge':
        other = s.ref(a.name)
        if not other:
            raise ValueError('unknown branch ' + a.name)
        rev = model.merge(s, tip, other)
    elif a.op == 'log':
        for key in model.history(s, tip):
            print(key, s.load('commit', key)['message'].split('\n')[0])
        return
    else:
        raise ValueError('unsupported operation')
    s.update(a.branch, rev)
    print(rev)


def main():
    args = arguments()
    root = Path(args.root) / '.astik'
    if args.op not in ('import', 'git-import') and not (root / 'index.sqlite').is_file():
        raise ValueError('no project store')
    store = Store(root)
    try:
        run(store, args)
    except BaseException:
        store.close(False)
        raise
    store.close(args.op != 'status')


if __name__ == '__main__':
    try:
        main()
    except (ValueError, OSError, sqlite3.Error, zlib.error) as error:
        sys.exit(f'astik: {error}')
