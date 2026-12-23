"""Regular files only. Never follow links or overwrite an existing checkout."""
import os
from pathlib import Path
import tempfile
from . import model


def scan(root, excluded):
    root = Path(root)
    if root.is_symlink() or not root.is_dir():
        raise ValueError('expected an existing directory')
    files = {}

    def visit(folder):
        for entry in folder.iterdir():
            name = entry.relative_to(root).as_posix()
            if entry.name in ('.astik', '.git') or name in excluded:
                continue
            if entry.is_symlink():
                raise ValueError(f'unsupported link {name}')
            if entry.is_dir():
                visit(entry)
            elif entry.is_file():
                files[name] = (0o755 if entry.stat().st_mode & 0o111 else 0o644, entry.read_bytes())
            else:
                raise ValueError(f'unsupported file {name}')
    visit(root)
    return files


def export(store, rev, destination):
    dest = Path(destination)
    if os.path.lexists(dest):
        raise ValueError('export destination already exists')
    with tempfile.TemporaryDirectory(dir=dest.parent) as temp:
        root = Path(temp) / 'project'
        root.mkdir()
        for name, mode, data in model.materialize(store, rev):
            path = root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            with path.open('xb') as f:
                f.write(data)
            path.chmod(mode)
        root.rename(dest)
