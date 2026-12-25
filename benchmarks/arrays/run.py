#!/usr/bin/env python3
"""Compare ordinary -O2 code with an experimental cleanup guard on a copy of its LLVM IR.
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
          "defer", "drain", "empty_drain", "pop", "empty_pop", "realloc")
SIZES = (64, 4096, 65536)
REPEATS = 9
CLANG = ["clang", "-Wno-override-module", "-O2"]


def guarded(text, guard):
    # What if only non-empty cleanup needs an out-of-line call?
    # The original slow paths (including destruction order) are unchanged.
    for name, ty, state in (("drain", "i64", "depth"), ("pop", "ptr", "roots")):
        if guard not in ("both", name):
            continue
        signature = f"define internal void @sl.{name}({ty} %mark)"
        if text.count(signature + " noinline {") != 1:
            raise ValueError("unexpected cleanup definition: " + name)
        text = text.replace(signature, signature + f""" alwaysinline {{
  %now = load {ty}, ptr @sl.{state}
  %empty = icmp eq {ty} %now, %mark
  br i1 %empty, label %done, label %slow
slow:
  call void @sl.{name}.slow({ty} %mark)
  br label %done
done:
  ret void
}}

define internal void @sl.{name}.slow({ty} %mark)""")
    return text


def instrument(text):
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
        if fn in ("sl.drain", "sl.pop") and "icmp eq" in line and "%mark" in line:
            key = "empty_" + fn[3:]
            if key not in seen:
                out.append(line)
                out.append(f"  %is_empty = zext i1 {line.split()[0]} to i64")
                hit(key, "%is_empty")
                continue
        if "call " in line:
            for name in ("unique", "spare", "defer", "drain", "pop"):
                callee = "fixed." + name if name in ("unique", "spare") else name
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
            if "@llvm.memcpy." in line:
                size = re.search(r", i64 ([%\w.]+), i1 false\)", line)
                if not size:
                    raise ValueError(line)
                hit("copies")
                hit("copy_bytes", size[1])
                if fn == "sl.fixed.unique":
                    hit("cow")
        out.append(line)
    if seen != set(EVENTS):
        raise ValueError(f"missing probes: {set(EVENTS) - seen}")
    return "\n".join(out) + "\ndeclare void @bench_event(i64, i64)\n"


def build(guard):
    shutil.copytree(ROOT / "std", "std")
    for file in HERE.glob("meter.*"):
        shutil.copy(file, "std")
    for name in ("worker.sloppy", "standard.sloppy"):
        shutil.copy(HERE / name, name)
    subprocess.run([COMPILER, "build", "worker.sloppy", "--emit-llvm", "--no-cache",
                    "-o", "base.ll"], check=True, env=dict(os.environ, SLOPPY_STD=str(Path.cwd() / "std")))
    Path("guard.ll").write_text(guarded(Path("base.ll").read_text(), guard))
    adapter = "std/meter.unix.c"
    for mode in ("base", "guard"):
        cmd = CLANG + [mode + ".ll"]
        subprocess.run(cmd + [adapter, "-o", mode], check=True)
        subprocess.run(cmd + ["-S", "-emit-llvm", "-o", mode + ".opt.ll"], check=True)
        subprocess.run(cmd + ["-S", "-o", mode + ".s"], check=True)
    Path("counts.ll").write_text(instrument(Path("base.opt.ll").read_text()))
    subprocess.run(["clang", "-Wno-override-module", "-O0", "counts.ll", adapter, "-o", "counts"], check=True)
    subprocess.run(CLANG + ["-DREFERENCE", adapter, "-o", "reference"], check=True)


def measure(mode, op, n, loops):
    data = subprocess.check_output(["./" + mode], text=True,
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
    parser.add_argument("--guard", choices=("drain", "pop", "both"), default="drain",
                        help="inline an empty check for the selected cleanup in the experimental binary")
    guard = parser.parse_args().guard
    (ROOT / "target").mkdir(exist_ok=True)
    os.chdir(tempfile.mkdtemp(prefix="array-benchmark.", dir=ROOT / "target"))
    print(Path.cwd(), flush=True)
    with open("environment.txt", "w") as env:
        for cmd in ([COMPILER, "--version"], ["uname", "-sm"], ["clang", "--version"]):
            subprocess.run(cmd, check=True, stdout=env)
        print("Experiment:", guard, file=env)
    build(guard)
    rng = random.Random(15)
    with open("samples.csv", "w", newline="") as samples, open("results.csv", "w", newline="") as results:
        raw, summary = csv.writer(samples), csv.writer(results)
        raw.writerow(["n", "case", "mode", "round", "loops", "elapsed_ns"])
        summary.writerow(["n", "case", "base_ns", "guard_ns", "speedup",
                          "base_p25", "base_p75", "guard_p25", "guard_p75", "c_sum_ns", *EVENTS])
        print("size case base_ns guard_ns speedup allocs copied_bytes drains empty_drains")
        for n in SIZES:
            xs = [(40503 * i + 17) & 65535 for i in range(n)]
            for op, case in enumerate(CASES):
                oracle = checksum(op, xs)
                _, counts = checked("counts", op, n, 1, oracle)
                # A write to a view may materialize its bytes once. Copying the
                # fresh allocation again for COW would double the work.
                if case == "byte_edit_view" and (counts["allocs"] > 1 or counts["copy_bytes"] > n - 1):
                    raise ValueError((case, n, counts))
                modes = ["base", "guard"] + (["reference"] if op == 0 else [])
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
                base, guard = median(times["base"]), median(times["guard"])
                ratio = base / guard
                quartiles = [v for m in ("base", "guard")
                             for v in quantiles(times[m], n=4, method="inclusive")[::2]]
                reference = median(times["reference"]) if op == 0 else ""
                summary.writerow([n, case, base, guard, ratio, *quartiles, reference, *counts.values()])
                if op == 0:
                    print(n, "C_sum", round(reference, 2))
                print(n, case, round(base, 2), round(guard, 2), round(ratio, 2),
                      counts["allocs"], counts["copy_bytes"], counts["drain"], counts["empty_drain"], flush=True)
                results.flush()
                samples.flush()


if __name__ == "__main__":
    run()

