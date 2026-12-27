"""Measure pilot syntax. Optional --behavior runs native code and needs a sandbox."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
TASKS = Path(__file__).with_name("tasks")


def source_code(answer):
    source = answer.strip()
    fence = re.fullmatch(r"```[^\n]*\n(.*?)\n```", source, re.DOTALL)
    return fence[1].strip() if fence else source


def record_failure(stream, topic, row, error):
    """Keep the original output for review, including syntax beyond the first error."""
    if stream:
        failure = {key: row[key] for key in ("model", "task", "answer")}
        for key in ("base_sha256", "prompt_sha256", "mode"):
            if key in row:
                failure[key] = row[key]
        failure.update(topic=topic, diagnostic=error.strip())
        print(json.dumps(failure, ensure_ascii=False), file=stream, flush=True)


def run(compiler, cwd, *args, env=None):
    with subprocess.Popen([compiler, *args], cwd=cwd, env=env, start_new_session=True,
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as proc:
        try:
            output, _ = proc.communicate(timeout=10)
        except subprocess.TimeoutExpired:
            os.killpg(proc.pid, signal.SIGKILL)
            proc.communicate()
            raise
    if proc.returncode not in (0, 1, 2):
        raise RuntimeError(f"compiler exited with {proc.returncode}: {output!r}")
    return proc.returncode, output.decode(errors="replace")


def parse(compiler, source, *, tests=False):
    """Use the real parser on a disposable copy. Never run or type check the code."""
    if not source:
        raise ValueError("empty response, no source to evaluate")
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / ("answer.test.sloppy" if tests else "answer.sloppy")
        path.write_text(source, encoding="utf-8")
        # --check would also reject valid unformatted code.
        status, log = run(compiler, directory, "fmt", path.name)
        if not status:
            return ""
        if not re.search(r":\d+:\d+: E\d{4}\b", log):
            raise RuntimeError(f"formatter failed outside the parser: {log}")
        return log.strip()


def grade(compiler, test, answer, behavior):
    source = source_code(answer)
    error = parse(compiler, source)
    if error:
        return 0, error
    if not behavior:
        return 1, ""
    if re.search(r"\b(import|extern)\b", source):
        return 1, "skipped execution of source with import or extern"
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / "answer.sloppy"
        path.write_text(source, encoding="utf-8")
        status, log = run(compiler, directory, "check", path.name, "--no-cache")
        if status:
            return 1, log.strip()
        (path.parent / "answer.test.sloppy").write_bytes(test.read_bytes())
        try:
            status, log = run(compiler, directory, "test", path.name, "--no-cache")
        except subprocess.TimeoutExpired:
            return 2, "timeout"
        if status or not re.search(r"test result: [1-9]\d* passed; 0 failed", log):
            return 2, log.strip()
        return 3, ""


def score(compiler, path, failures=None, behavior=False):
    tests = {p.name.removesuffix(".test.sloppy"): p for p in TASKS.glob("*.test.sloppy")}
    rows = [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines()]
    samples = {(row["task"], row["mode"]): row for row in rows}
    modes = list(dict.fromkeys(row["mode"] for row in rows))
    if (not tests or not modes or len(rows) != len(samples)
            or samples.keys() != {(t, m) for t in tests for m in modes}):
        raise ValueError(f"{path}: expected one answer per task and mode")
    guide = subprocess.check_output([compiler, "guide"])
    if {r["guide_sha256"] for r in rows} != {hashlib.sha256(guide).hexdigest()}:
        raise ValueError(f"{path}: compiler guide changed")
    model, = {r["model"] for r in rows}
    print(model, "0 = rejected, 1 = parsed" + (", 2 = checked, 3 = passed" if behavior else ""))
    print(f"{'task':14}", *modes)
    scores = {m: [] for m in modes}
    for task in sorted(tests):
        errors = []
        for mode in modes:
            stage, error = grade(compiler, tests[task], samples[task, mode]["answer"], behavior)
            scores[mode].append(stage)
            if error:
                if stage == 0:
                    record_failure(failures, "pilot", samples[task, mode], error)
                errors.append(f"{mode}: {error.splitlines()[0]}")
        print(f"{task:14}", *(f"{scores[m][-1]:{len(m)}}" for m in modes), "  ".join(errors))
    stages = ("parsed", "checked", "passed") if behavior else ("parsed",)
    for threshold, name in enumerate(stages, 1):
        print(f"{name:14}", *(f"{sum(s >= threshold for s in scores[m]):{len(m)}}" for m in modes))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("files", nargs="+", type=Path)
    parser.add_argument("--behavior", action="store_true")
    parser.add_argument("--failures", type=argparse.FileType("x", encoding="utf-8"))
    parser.add_argument("--sloppy", type=Path, default=ROOT / "target/llvm/sloppy")
    args = parser.parse_args()
    for file in args.files:
        score(args.sloppy.resolve(), file, args.failures, args.behavior)
