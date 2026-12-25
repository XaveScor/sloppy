#!/usr/bin/env python3
"""Measure ordinary -O2 code and optionally compare it to a second Sloppy compiler.
The compiler defaults to target/llvm/sloppy and can be overridden with SLOPPY.
LLVM IR, assembly, timing samples and allocation counters stay under target/."""
import argparse
import csv
import os
from pathlib import Path
import random
import re
import shutil
from statistics import median, quantiles
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
COMPILER = Path(os.environ.get("SLOPPY", ROOT / "target/llvm/sloppy")).resolve()
CASES = ("for", "at", "get", "fold", "initialize", "grow", "grow_reserved",
         "append", "append_reserved", "append_all", "generate", "map", "filter",
         "section", "set", "snapshot", "insert_remove", "sort", "reverse",
         "checked_sum", "byte_view", "byte_snapshot", "byte_edit_view", "byte_generate")
EVENTS = ("allocs", "alloc_bytes", "copies", "copy_bytes", "cow", "unique", "spare",
          "defer", "drain_slow", "pop_slow", "realloc")
SIZES = (64, 4096, 65536)
REPEATS = 9
CLANG = ["clang", "-Wno-override-module", "-O2"]


def instrument(text, required=EVENTS):
    # Probe the surviving sites *after* -O2. Never use this binary for timing.
    out = []
    seen = set()

    def hit(name, amount="1"):
        seen.add(name)
        out.append(f"  call void @bench_event(i64 {EVENTS.index(name)}, i64 {amount})")

    fn = ""
    for line in text.splitlines():
        if line.startswith("define "):
            fn = line.split("@", 1)[1].split("(", 1)[0]
        if "call " in line:
            for name in ("unique", "spare", "defer", "drain_slow", "pop_slow"):
                # Empty checks are inlined. Count only actual slow-path calls.
                callee = "fixed." + name if name in ("unique", "spare") else name.replace("_", ".")
                if "@sl." + callee + "(" in line:
                    hit(name)
            if "@realloc(" in line:
                hit("realloc")
            if "@malloc(" in line or "@calloc(" in line:
                size = re.search(r"@(?:malloc|calloc)\((?:i64 1, )?i64 ([%\w.]+)\)", line)
                if not size:
                    raise ValueError(line)
                hit("allocs")
                hit("alloc_bytes", size[1])
            if "@llvm.memcpy." in line or "@llvm.memmove." in line:
                size = re.search(r", i64 ([%\w.]+), i1 false\)", line)
                if not size:
                    raise ValueError(line)
                hit("copies")
                hit("copy_bytes", size[1])
                if fn == "sl.fixed.unique":
                    hit("cow")
        out.append(line)
    if set(required) - seen:
        raise ValueError(f"missing probes: {set(required) - seen}")
    return "\n".join(out) + "\ndeclare void @bench_event(i64, i64)\n"


def prepare():
    shutil.copytree(ROOT / "std", "std")
    for file in HERE.glob("meter.*"):
        shutil.copy(file, "std")
    for name in ("worker.sloppy", "standard.sloppy"):
        shutil.copy(HERE / name, name)


def optimized(compiler, source, mode):
    subprocess.run([compiler, "build", source, "--emit-llvm", "--no-cache",
                    "-o", mode + ".ll"], check=True, env=dict(os.environ, SLOPPY_STD=str(Path.cwd() / "std")))
    cmd = CLANG + [mode + ".ll"]
    subprocess.run(cmd + ["-S", "-emit-llvm", "-o", mode + ".opt.ll"], check=True)
    return cmd


def build_counts(mode, output="counts", required=EVENTS):
    probe = output + ".ll"
    Path(probe).write_text(instrument(Path(mode + ".opt.ll").read_text(), required))
    subprocess.run(["clang", "-Wno-override-module", "-O0", probe,
                    "std/meter.unix.c", "-o", output], check=True)


def build(compare):
    prepare()
    adapter = "std/meter.unix.c"
    for mode, compiler in (("base", COMPILER), ("previous", compare)):
        if compiler is None:
            continue
        cmd = optimized(compiler, "worker.sloppy", mode)
        subprocess.run(cmd + [adapter, "-o", mode], check=True)
        subprocess.run(cmd + ["-S", "-o", mode + ".s"], check=True)
    build_counts("base")
    subprocess.run(CLANG + ["-DREFERENCE", adapter, "-o", "reference"], check=True)


def measure(mode, op, n, loops, *arguments):
    data = subprocess.check_output(["./" + mode, *arguments], text=True,
                                   env=dict(os.environ, SIZE=str(n), LOOPS=str(loops), OP=str(op)))
    elapsed, value, *counts = map(int, data.split())
    if len(counts) != len(EVENTS):
        raise ValueError("counter layout mismatch")
    return elapsed, value, dict(zip(EVENTS, counts))


def checksum(op, xs):
    # Independent oracle for the output sampled at each successive position.
    n = len(xs)
    if op >= 20:
        def byte_total(k, offset):
            cycles, tail = divmod(k, n - offset)
            def prefix(count):
                q, r = divmod(count, 256)
                return q * 32640 + r * (r - 1) // 2
            return cycles * prefix(n) + prefix(tail + offset)

        offset = int(op in (20, 22))
        if op in (21, 22):
            return lambda k: 255 * k - byte_total(k, offset) + 2 * byte_total(k, 0)
        return lambda k: byte_total(k, offset)
    if op < 4 or op == 19:
        total = sum(xs)
        return lambda k: total * k
    if op == 16:
        return lambda k: k * (k - 1) // 2
    if op == 11:
        xs = [x + 1 for x in xs]
    if op == 12:
        xs = [x for x in xs if not x & 1]
    if op == 15:
        xs = [2 * x + 1 for x in xs]
    if op == 17:
        xs = sorted(xs)
    if op == 18:
        xs = [x if i & 1 else xs[-1 - i] for i, x in enumerate(xs)]
    prefix = [0]
    for x in xs:
        prefix.append(prefix[-1] + x)

    def oracle(k):
        q, r = divmod(k, len(xs))
        answer = q * prefix[-1] + prefix[r]
        if op == 14:
            return answer + n * q * (q + 1) // 2 + r * (q + 1)
        return answer if op == 15 else answer + k * len(xs)
    return oracle


def checked(mode, op, n, loops, oracle):
    elapsed, result, counts = measure(mode, op, n, loops)
    expected = oracle(loops) % (1 << 64)
    if result != expected:
        raise ValueError((mode, CASES[op], n, loops, result, expected))
    return elapsed, counts


def calibrate(mode, op, n, oracle):
    loops = 1
    while True:
        elapsed, _ = checked(mode, op, n, loops, oracle)
        if elapsed >= 1_000_000 or loops >= 1_000_000:
            return min(10_000_000, max(1, round(loops * 20_000_000 / max(1, elapsed))))
        loops *= min(100, max(2, 2_000_000 // max(1, elapsed)))


def run():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--compare", type=Path, help="previous compiler for paired timings")
    previous = parser.parse_args().compare
    compare = previous.resolve() if previous else None
    (ROOT / "target").mkdir(exist_ok=True)
    os.chdir(tempfile.mkdtemp(prefix="array-benchmark.", dir=ROOT / "target"))
    print(Path.cwd(), flush=True)
    with open("environment.txt", "w") as env:
        for cmd in ([COMPILER, "--version"], ["uname", "-sm"], ["clang", "--version"]):
            subprocess.run(cmd, check=True, stdout=env)
        print("Compiler:", COMPILER, file=env)
        if compare:
            print("Previous:", compare, file=env)
            subprocess.run([compare, "--version"], check=True, stdout=env)
    build(compare)
    rng = random.Random(15)
    with open("samples.csv", "w", newline="") as samples, open("results.csv", "w", newline="") as results:
        raw, summary = csv.writer(samples), csv.writer(results)
        raw.writerow(["n", "case", "mode", "round", "loops", "elapsed_ns"])
        summary.writerow(["n", "case", "base_ns", "previous_ns", "speedup",
                          "base_p25", "base_p75", "previous_p25", "previous_p75", "c_sum_ns", *EVENTS])
        print("size case base_ns previous_ns speedup allocs copied_bytes drain_slow pop_slow")
        for n in SIZES:
            xs = [(40503 * i + 17) & 65535 for i in range(n)]
            for op, case in enumerate(CASES):
                oracle = checksum(op, xs)
                _, counts = checked("counts", op, n, 1, oracle)
                # A write to a view may materialize its bytes once. Copying the
                # fresh allocation again for COW would double the work.
                if case == "byte_edit_view" and (counts["allocs"] > 1 or counts["copy_bytes"] > n - 1):
                    raise ValueError((case, n, counts))
                modes = ["base"] + (["previous"] if compare else []) + (["reference"] if op == 0 else [])
                if n == SIZES[0]:
                    # A non-whole pass also checks order for sort and reverse.
                    for mode in modes:
                        checked(mode, op, n, n + 13, oracle)
                loops = {mode: calibrate(mode, op, n, oracle) for mode in modes}
                times = {mode: [] for mode in modes}
                for r in range(REPEATS):
                    rng.shuffle(modes)
                    for mode in modes:
                        k = loops[mode]
                        elapsed, _ = checked(mode, op, n, k, oracle)
                        raw.writerow([n, case, mode, r, k, elapsed])
                        times[mode].append(elapsed / k)
                base = median(times["base"])
                prior = median(times["previous"]) if compare else None
                ratio = prior / base if compare else None
                quartiles = [v for m in ("base", "previous")
                             for v in (quantiles(times[m], n=4, method="inclusive")[::2]
                                       if m in times else (None, None))]
                reference = median(times["reference"]) if op == 0 else ""
                summary.writerow([n, case, base, prior, ratio, *quartiles, reference, *counts.values()])
                if op == 0:
                    print(n, "C_sum", round(reference, 2))
                print(n, case, round(base, 2), round(prior, 2) if compare else "-",
                      round(ratio, 2) if compare else "-", counts["allocs"], counts["copy_bytes"],
                      counts["drain_slow"], counts["pop_slow"], flush=True)
                results.flush()
                samples.flush()


if __name__ == "__main__":
    run()

