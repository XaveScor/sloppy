"""Immutable objects, branch tips and an optional indexed pack. All writes in one transaction."""
import hashlib
import json
import os
from pathlib import Path
import sqlite3
import zlib


def encode(value):
    return json.dumps(value, sort_keys=True, separators=(',', ':')).encode()


def digest(data):
    return hashlib.sha256(data).hexdigest()


class Store:
    def __init__(self, root):
        self.packed = False
        self.root = Path(root)
        self.root.mkdir(parents=True, exist_ok=True)
        self.db = sqlite3.connect(self.root / 'index.sqlite')
        self.db.executescript("""
            CREATE TABLE IF NOT EXISTS objects (
                id TEXT PRIMARY KEY, data BLOB, offset INTEGER, size INTEGER, base TEXT
            ) WITHOUT ROWID;
            CREATE TABLE IF NOT EXISTS refs (name TEXT PRIMARY KEY, tip TEXT);
            CREATE TABLE IF NOT EXISTS rendered (key TEXT PRIMARY KEY, value TEXT);
            BEGIN IMMEDIATE;
        """)
        self.pack_path = self.root / 'objects.pack'
        self.pack = self.pack_path.open('rb') if self.pack_path.exists() else None

    def close(self, success):
        try:
            if success:
                self.db.commit()
                if self.packed:
                    self.db.execute("VACUUM")
        finally:
            self.db.close()
            if self.pack:
                self.pack.close()

    def put(self, kind, data, base=None):
        raw = kind.encode() + b'\0' + data
        key = digest(raw)
        if not self.db.execute('SELECT 1 FROM objects WHERE id=?', (key,)).fetchone():
            self.db.execute('INSERT INTO objects(id,data,base) VALUES(?,?,?)',
                            (key, zlib.compress(raw), base))
        return key

    def raw(self, key, depth=0):
        row = self.db.execute('SELECT data,offset,size,base FROM objects WHERE id=?', (key,)).fetchone()
        if not row or depth > 1:
            raise ValueError(f'missing object or invalid delta chain {key}')
        data, offset, size, base = row
        if data is None:
            if not self.pack:
                raise ValueError('missing pack')
            self.pack.seek(offset)
            data = self.pack.read(size)
            if base:
                decoder = zlib.decompressobj(zdict=self.raw(base, depth + 1)[-32768:])
                raw = decoder.decompress(data) + decoder.flush()
                if not decoder.eof:
                    raise ValueError('truncated delta')
            else:
                raw = zlib.decompress(data)
        else:
            raw = zlib.decompress(data)
        if digest(raw) != key:
            raise ValueError(f'corrupt object {key}')
        return raw

    def get(self, kind, key):
        tag, data = self.raw(key).split(b'\0', 1)
        if tag != kind.encode():
            raise ValueError(f'expected {kind} at {key}')
        return data

    def save(self, kind, value, base=None):
        return self.put(kind, encode(value), base)

    def load(self, kind, key):
        return json.loads(self.get(kind, key))

    def ref(self, name):
        row = self.db.execute('SELECT tip FROM refs WHERE name=?', (name,)).fetchone()
        return row[0] if row else None

    def update(self, name, tip):
        self.db.execute('INSERT OR REPLACE INTO refs VALUES(?,?)', (name, tip))

    def compact(self):
        # Append and fsync before publishing offsets. A crash can only leave an unused tail.
        before = after = count = deltas = 0
        end, = self.db.execute('SELECT coalesce(max(offset+size),0) FROM objects').fetchone()
        rows = self.db.execute('SELECT id,base FROM objects WHERE data IS NOT NULL ORDER BY id').fetchall()
        if end and (not self.pack or self.pack_path.stat().st_size < end):
            raise ValueError('missing or truncated pack')
        with self.pack_path.open('a+b', buffering=0) as out:
            if not self.pack:
                self.pack = self.pack_path.open('rb')
            out.truncate(end)
            out.seek(end)
            for key, base in rows:
                raw = self.raw(key)
                data = zlib.compress(raw, 9)
                before += len(data)
                # Use the previous version as a DEFLATE dictionary. Only full
                # objects may be bases, keeping random access to two reads.
                if base and self.db.execute('SELECT base FROM objects WHERE id=?', (base,)).fetchone() == (None,):
                    encoder = zlib.compressobj(9, zdict=self.raw(base)[-32768:])
                    delta = encoder.compress(raw) + encoder.flush()
                    if len(delta) + 64 < len(data):
                        data = delta
                        deltas += 1
                    else:
                        base = None
                else:
                    base = None
                self.db.execute('UPDATE objects SET data=NULL, offset=?, size=?, base=? WHERE id=?',
                                (out.tell(), len(data), base, key))
                if out.write(data) != len(data):
                    raise OSError("short pack write")
                after += len(data)
                count += 1
            out.flush()
            os.fsync(out.fileno())
        self.packed = count > 0
        return dict(objects=count, deltas=deltas, compressed=before, packed=after)
