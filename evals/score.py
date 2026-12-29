"""Measure pilot syntax. Optional --behavior runs native code and needs a sandbox."""
import argparse
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import tempfile

from suite import COMPILER, load_answers, pilot_cases, read_guide


def source_code(answer):
    source = answer.strip()
    fence = re.fullmatch(r"```[^\n]*\n(.*?)\n```", source, re.DOTALL)
    return fence[1].strip() if fence else source


def record_failure(stream, topic, row, error):
    """Keep the original output for review, including syntax beyond the first error."""
    if stream:
        failure = {key: row[key] for key in ("model", "task", "answer")}
        for key in ("guide_sha256", "prompt_sha256"):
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
    tasks = pilot_cases()
    samples = load_answers(path, tasks, read_guide(compiler))
    model, = {row["model"] for row in samples.values()}
    print(model, "0 = rejected, 1 = parsed" + (", 2 = checked, 3 = passed" if behavior else ""))
    scores = []
    for task, case in tasks.items():
        row = samples[task]
        stage, error = grade(compiler, case["test"], row["answer"], behavior)
        scores.append(stage)
        if stage == 0:
            record_failure(failures, "pilot", row, error)
        print(f"{task:14}", stage, error.splitlines()[0] if error else "")
    stages = ("parsed", "checked", "passed") if behavior else ("parsed",)
    for threshold, name in enumerate(stages, 1):
        print(f"{name:14}", sum(s >= threshold for s in scores))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("files", nargs="+", type=Path)
    parser.add_argument("--behavior", action="store_true")
    parser.add_argument("--failures", type=argparse.FileType("x", encoding="utf-8"))
    parser.add_argument("--sloppy", type=Path, default=COMPILER)
    args = parser.parse_args()
    for file in args.files:
        score(args.sloppy.resolve(), file, args.failures, args.behavior)
