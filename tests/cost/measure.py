"""Collect one operation per process using the same -O2 probes as the array benchmarks."""
import os
from pathlib import Path
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1] / "benchmarks" / "arrays"))
import run as bench


def operations(xs):
    """Results for the cases outside the timed benchmark, computed without Sloppy."""
    n = len(xs)
    mid = n // 2
    return {
        "interval_split_shared": 2 * n + 1,
        "empty": 0, "with_capacity": n, "filled": n + 42,
        "length": n, "capacity": n + 1, "first": xs[0], "last": xs[-1],
        "algorithms_first": xs[0], "algorithms_last": xs[-1],
        "min_index": xs.index(min(xs)), "max_index": xs.index(max(xs)),
        "reserve": n + xs[-1], "reserve_noop": n + xs[-1],
        "reserve_exact": n + 2 + xs[-1], "reserve_exact_noop": n + 1 + xs[-1],
        "shrink_to_fit": n + xs[-1], "shrink_noop": n + xs[-1],
        "array_set": 42, "shared_set": xs[0] + 42 + 43, "replace": xs[mid],
        "insert": 42 + xs[-1] + n + 1, "remove": xs[mid] + xs[mid + 1] + n - 1,
        "swap": xs[mid], "algorithms_swap": xs[-1],
        "swap_remove": xs[mid] + xs[-1] + n - 1,
        "pop": xs[-1], "pop_empty": 42, "clear": n + 1, "truncate": xs[mid - 1] + mid,
        "append_all_reserved": xs[-1] + n, "next_capacity": 2 * n,
        "grow_full": n + 1 + 42, "transfer": xs[0] + n,
        "transfer_shared": 2 * xs[0] + n, "of": n + 1,
    }


def cases(n):
    xs = [(40503 * i + 17) & 65535 for i in range(n)]
    for op, name in enumerate(bench.CASES):
        yield name, bench.checksum(op, xs)(1), ("worker.counts", op, n, 1)
    for name, expected in operations(xs).items():
        yield name, expected, ("operations.counts", 0, n, 1, name)


def collect(compiler):
    bench.prepare()
    for name in ("operations.sloppy", "primitives.sloppy"):
        shutil.copy(HERE / name, name)
    for source in ("worker", "operations"):
        bench.optimized(compiler, source + ".sloppy", source)
        # LLVM may inline the single grow.append in operations. The timed worker
        # exercises the full set of hooks, including surviving fixed.spare calls.
        required = set(bench.EVENTS)
        if source == "operations":
            required.remove("spare")
        bench.build_counts(source, source + ".counts", required)

    rows, errors = {}, {}
    # Include the first append after a full power-of-two buffer.
    for n in (64, 65, 4096, 65536):
        for name, expected, args in cases(n):
            samples = rows.setdefault(name, [])
            try:
                _, value, counts = bench.measure(*args)
                if value != expected:
                    raise ValueError(f"expected result {expected}, got {value}")
            except (ValueError, subprocess.CalledProcessError) as exc:
                # One incorrect operation must not mask the other algorithms.
                errors.setdefault(name, f"error in {name} N={n}: {exc}")
                continue
            samples.append((n, *counts.values()))

    # All tests in this suite share one fresh SLOPPY_TEST_DIR. Publish last.
    for name, samples in rows.items():
        data = "".join(f"{v}\n" for row in samples for v in row)
        Path(name + ".cost").write_text(errors.get(name, data))
    Path("events").write_text(" ".join(bench.EVENTS))


if __name__ == "__main__":
    compiler = Path(os.environ["SLOPPY_EXE"]).resolve()
    os.chdir(os.environ["SLOPPY_TEST_DIR"])
    collect(compiler)
