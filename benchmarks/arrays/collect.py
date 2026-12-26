"""Compare stage0 loops with collect on the same input, using the array harness."""
import csv
import os
from pathlib import Path
from statistics import median
import subprocess
import tempfile

import run

BASE = Path(os.environ.get("SLOPPY_STAGE0", run.ROOT / "bootstrap/sloppy")).resolve()
CASES = ("nul_to_newline", "reserved_map", "filter_even", "duplicate", "join")
BEFORE = r"""
// Keep the baseline independent of std.byteops.join, which now uses collect.
fn joined(parts: array.InternalArray<bytes>) -> bytes {
    if len(parts) == 1 { return array.at(parts, 0); }
    var output = buffer(0);
    for i, part in parts {
        if i > 0 { buffer_append(borrow .output, data: ","); }
        buffer_append(borrow .output, data: part);
    }
    return freeze(move output);
}
fn replace(xs: bytes) -> bytes {
    var result = buffer(0);
    for i in uint64(0)..len(xs) {
        if array.at(xs, i) == 0 {
            buffer_append(output: borrow result, data: "\n");
        } else {
            buffer_append(output: borrow result, data: array.section(xs, start: i, end: i+1));
        }
    }
    return freeze(move result);
}
fn mapped(xs: bytes) -> bytes {
    var out = array.allocate<byte>(len(xs));
    for c in xs { grow.append(borrow out, c ^ 1); }
    return out;
}
fn filtered(xs: bytes) -> bytes {
    var out = b"";
    for c in xs { if c & 1 == 0 { grow.append(borrow out, c); } }
    return out;
}
fn duplicate(xs: bytes) -> bytes {
    var out = b"";
    for c in xs { grow.append(borrow out, c); grow.append(borrow out, c); }
    return out;
}
"""
AFTER = r"""
fn joined(parts: array.InternalArray<bytes>) -> bytes {
    return collect {
        for i, part in parts {
            if i > 0 { yield ','; }
            yield ..part;
        }
    };
}
fn replace(xs: bytes) -> bytes {
    return collect { for c in xs { if c == 0 { yield '\n'; } else { yield c; } } };
}
fn mapped(xs: bytes) -> bytes {
    return collect { for c in xs { yield c ^ 1; } };
}
fn filtered(xs: bytes) -> bytes {
    return collect { for c in xs { if c & 1 == 0 { yield c; } } };
}
fn duplicate(xs: bytes) -> bytes {
    return collect { for c in xs { yield c; yield c; } };
}
"""
DRIVER = """
fn main() -> uint8 {
    let n = meter.size();
    let loops = meter.loops();
    let op = meter.operation();
    var xs = array.allocate<byte>(n);
    for i in uint64(0)..n { grow.append(borrow xs, byte(i & 255)); }
    let chunks = array.of(xs, xs, xs, xs);
    var total: uint64 = 0;
    meter.start();
    for k in uint64(0)..loops {
        meter.barrier();
        let result = match op {
            0 => replace(xs), 1 => mapped(xs), 2 => filtered(xs),
            3 => duplicate(xs), else => joined(chunks),
        };
        assert(len(result) > 0);
        let pos = (k * 101) % len(result);
        assert(pos < len(result));
        // Only the untimed allocation run hashes every output byte.
        if loops == 1 {
            for c in result { total = number_overflow(total * 257) ^ uint64(c); }
        }
        total = number_overflow(total + len(result)) ^ uint64(array.at(result, pos));
    }
    meter.finish(total);
    return 0;
}
"""


def main():
    (run.ROOT / "target").mkdir(exist_ok=True)
    os.chdir(tempfile.mkdtemp(prefix="collect.", dir=run.ROOT / "target"))
    print(Path.cwd(), flush=True)
    run.prepare()
    with open("environment.txt", "w") as env:
        for cmd in (["uname", "-sm"], ["clang", "--version"], ["cksum", BASE, run.COMPILER]):
            subprocess.run(cmd, check=True, stdout=env)
    for mode, compiler, code in (("before", BASE, BEFORE), ("after", run.COMPILER, AFTER)):
        source = mode + ".sloppy"
        Path(source).write_text("import internal.array;import std.collections.grow;import std.meter;\n"
                                + code + DRIVER)
        cmd = run.optimized(compiler, source, mode)
        subprocess.run(cmd + ["std/meter.unix.c", "-o", mode], check=True)
        run.build_counts(mode, mode + "_counts", required=("allocs",))
    with open("samples.csv", "w", newline="") as f:
        raw = csv.writer(f)
        raw.writerow(["n", "case", "mode", "round", "loops", "elapsed_ns"])
        print("size case before_us after_us speedup allocations_before/after")
        for n in (4096, 65536):
            xs = bytes(range(256)) * (n // 256)
            outputs = (xs.replace(b"\0", b"\n"), bytes(c ^ 1 for c in xs),
                       xs[::2], bytes(c for c in xs for _ in range(2)), b",".join([xs] * 4))
            for op, result in enumerate(outputs):
                loops = (16 * 1024 * 1024) // n
                times = {"before": [], "after": []}
                allocations = []
                digest = 0
                for byte in result:
                    digest = (digest * 257 ^ byte) & ((1 << 64) - 1)
                for mode in times:
                    _, value, counts = run.measure(mode + "_counts", op, n, 1)
                    assert value == ((digest + len(result)) & ((1 << 64) - 1)) ^ result[0]
                    allocations.append(counts["allocs"])
                expected = 0
                for k in range(loops):
                    expected = (expected + len(result)) ^ result[k * 101 % len(result)]
                for r in range(run.REPEATS + 1):
                    for mode in list(times)[::1 if r % 2 else -1]:
                        elapsed, value, _ = run.measure(mode, op, n, loops)
                        assert value == expected, (mode, op, n, value, expected)
                        if r:
                            raw.writerow([n, CASES[op], mode, r, loops, elapsed])
                            times[mode].append(elapsed / loops / 1000)
                a, b = map(median, times.values())
                print(n, CASES[op], f"{a:.3f} {b:.3f} {a / b:.2f}x",
                      f"{allocations[0]}/{allocations[1]}", flush=True)


if __name__ == "__main__":
    main()
