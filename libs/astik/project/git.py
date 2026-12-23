"""Local Git transport. Read commits without checking out or changing the index."""
import os
import subprocess
from . import model


class Git:
    def __init__(self, store, repo):
        self.store = store
        self.repo = repo
        store.db.execute('CREATE TABLE IF NOT EXISTS git_map (git_id TEXT PRIMARY KEY, rev TEXT)')
        self.blobs = {}
        self.written = {}

    def run(self, *args, data=None, env=None):
        result = subprocess.run(['git', '-C', self.repo, *args], input=data,
                                capture_output=True, env=env)
        if result.returncode:
            raise ValueError(result.stderr.decode(errors='replace'))
        return result.stdout

    def mapped(self, key):
        row = self.store.db.execute('SELECT rev FROM git_map WHERE git_id=?', (key,)).fetchone()
        return row[0] if row else None

    def remember(self, key, rev):
        self.store.db.execute('INSERT INTO git_map VALUES (?,?)', (key, rev))

    def files(self, key):
        entries = {}
        for row in self.run('ls-tree', '-rz', key).split(b'\0'):
            if not row:
                continue
            meta, path = row.split(b'\t', 1)
            mode, kind, sha = meta.decode().split()
            if mode not in ('100644', '100755') or kind != 'blob':
                raise ValueError('only regular files are supported: ' + repr(path))
            entries[path.decode()] = (int(mode[3:], 8), sha)
        missing = sorted({sha for _, sha in entries.values()} - self.blobs.keys())
        if missing:
            raw = self.run('cat-file', '--batch', data=('\n'.join(missing) + '\n').encode())
            pos = 0
            for sha in missing:
                end = raw.index(b'\n', pos)
                size = int(raw[pos:end].split()[-1])
                self.blobs[sha] = raw[end + 1:end + 1 + size]
                pos = end + size + 2
        return {path: (mode, self.blobs[sha]) for path, (mode, sha) in entries.items()}

    def read(self, ref, archive):
        tip = self.run('rev-parse', '--verify', '--end-of-options', ref + '^{commit}').decode().strip()
        for line in self.run('rev-list', '--reverse', '--topo-order', '--parents', tip).decode().splitlines():
            key, *parents = line.split()
            if self.mapped(key):
                continue
            meta = self.run('show', '-s', '--format=%an%x00%ae%x00%aI%x00%B', key)
            author, email, date, message = meta.decode().split('\0', 3)
            rev = model.ingest(self.store, self.files(key), [self.mapped(p) for p in parents],
                               message.removesuffix('\n'), archive=archive and key != tip,
                               author=author, email=email, date=date)
            self.remember(key, rev)
        rev = self.mapped(tip)
        if any(kind == 'archive' for kind, _ in model.snapshot(self.store, rev)[1].values()):
            raise ValueError('legacy Sloppy at branch tip')
        return rev

    def write_tree(self, entries):
        rows = []
        for name, entry in entries.items():
            if isinstance(entry, dict):
                record = '040000 tree ' + self.write_tree(entry)
            else:
                mode, data = entry
                if data not in self.written:
                    self.written[data] = self.run('hash-object', '-w', '--stdin', data=data).decode().strip()
                blob = self.written[data]
                record = f'100{mode:o} blob {blob}'
            rows.append(record.encode() + b'\t' + name.encode() + b'\0')
        return self.run('mktree', '-z', data=b''.join(rows)).decode().strip()

    def write(self, rev):
        for key, in self.store.db.execute('SELECT git_id FROM git_map WHERE rev=?', (rev,)):
            if self.run('cat-file', '--batch-check', data=(key+'\n').encode()).split()[1] == b'commit':
                return key
        c = self.store.load('commit', rev)
        args = []
        for parent in c['parents']:
            args.extend(['-p', self.write(parent)])
        root = {}
        for path, mode, data in model.materialize(self.store, rev):
            *parts, name = path.split('/')
            folder = root
            for part in parts:
                folder = folder.setdefault(part, {})
            folder[name] = (mode, data)
        env = os.environ.copy()
        if 'author' in c:
            env.update(GIT_AUTHOR_NAME=c['author'], GIT_AUTHOR_EMAIL=c['email'], GIT_AUTHOR_DATE=c['date'])
        key = self.run('commit-tree', self.write_tree(root), *args, env=env,
                       data=c['message'].encode()).decode().strip()
        if not self.mapped(key):
            self.remember(key, rev)
        return key

    def publish(self, rev, branch):
        ref = 'refs/heads/' + branch
        self.run('check-ref-format', ref)
        if 'branch ' + ref in self.run('worktree', 'list', '--porcelain').decode().splitlines():
            raise ValueError('branch checked out')
        old = self.run('for-each-ref', '--format=%(refname) %(objectname)', ref).decode().splitlines()
        previous = next((r.split()[1] for r in old if r.split()[0] == ref), '')
        key = self.write(rev)
        if previous:
            self.run('merge-base', '--is-ancestor', previous, key)
        self.run('update-ref', ref, key, previous)
        return key
