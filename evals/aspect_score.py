"""Test references or measure syntax acceptance on a complete run per topic."""
import argparse
import os
from pathlib import Path
import re
import subprocess
import tempfile

from score import ROOT, parse, run, record_failure, source_code
from suite import BASE, names, cases, load_answers


def syntax_error(compiler, topic, case, answer):
    """fmt calls the Sloppy parser without loading dependencies or checking types."""
    source = source_code(answer)
    if not source:
        raise ValueError("empty response, no source to evaluate")
    if topic != "testing" and "given" in case:
        source = case["given"] + "\n" + source
    return parse(compiler, source, tests=topic == "testing")


def grade(compiler, topic, case, answer):
    source = source_code(answer)
    if not source or re.search(r"\bimport\b", source) or (
        topic != "ffi" and re.search(r"\bextern\b", source)
    ):
        return "forbidden or empty answer"
    with tempfile.TemporaryDirectory() as directory:
        p = Path(directory)
        file = p / "answer.sloppy"
        check = p / "answer.test.sloppy"
        text = case.get("given", "") + "\n" + source
        if topic == "testing":
            file.write_text(case["given"])
            check.write_text(source)
        elif topic == "ffi":
            # Compare parsed declarations. Never link or execute an unknown native symbol.
            std = p / "std"
            std.mkdir()
            file = std / "adapter.sloppy"
            file.write_text(source)
            status, log = run(compiler, p, "check", "std/adapter.sloppy", "--no-cache",
                              env=dict(os.environ, SLOPPY_STD=str(std)))
            if status:
                return log or "invalid ABI declaration"
            expected = p / "expected.sloppy"
            expected.write_text(case["solution"])
            for path in (file, expected):
                status, log = run(compiler, p, "fmt", path)
                if status:
                    return log or "declaration did not parse"
            return "" if file.read_bytes() == expected.read_bytes() else "different ABI declaration"
        else:
            file.write_text(text)
            if topic == "modules":
                (p / "client.sloppy").write_text("module client;\n")
                check = p / "client.test.sloppy"
                check.write_text("import answer;\n" + case["test"])
            else:
                check.write_text(case["test"])
        status, log = run(compiler, p, "test", check.name, "--no-cache")
        if status or not re.search(r"test result: [1-9]\d* passed; 0 failed", log):
            return log or "no tests"
        if "require" in case:
            code = re.sub(r"//[^\n]*", "", source)
            if not re.search(case["require"], code, re.DOTALL):
                return "required construct missing"
        if topic == "testing":
            file.write_text(case["mutant"])
            status, log = run(compiler, p, "test", check.name, "--no-cache")
            if status != 1 or " ... FAILED" not in log:
                return "test did not detect the faulty implementation"
        return ""


def score(compiler, folder, topics, failures=None, base_path=BASE, behavior=False):
    base = base_path.read_text(encoding="utf-8")
    if not topics or len(set(topics)) != len(topics):
        raise ValueError("expected a non-empty list of distinct topics")
    threshold = 8 if folder else 10
    scores = {}
    tokens = []
    run_settings = None
    for topic in topics:
        tasks = cases(topic)
        samples = {}
        if folder:
            path = folder / f"{topic}.jsonl"
            samples = load_answers(path, tasks, base)
            for row in samples.values():
                if row.get("round") or row.get("history"):
                    raise ValueError(f"{path}: expected first attempts")
                settings = row["model"], row.get("effort", "none")
                run_settings = run_settings or settings
                if settings != run_settings:
                    raise ValueError(f"{path}: model, effort or round changed")
                tokens.append(row.get("usage", {}).get("prompt_tokens"))
        passed = 0
        correct = 0
        for key, case in tasks.items():
            answer = samples[key]["answer"] if folder else case["solution"]
            error = syntax_error(compiler, topic, case, answer)
            if not error and (not folder or behavior):
                try:
                    problem = grade(compiler, topic, case, answer)
                except subprocess.TimeoutExpired:
                    problem = "timeout"
                if not folder:
                    error = problem
                correct += not problem
            if error:
                if folder:
                    record_failure(failures, topic, samples[key], error)
                print(f"  {topic}/{key}: {error.strip()[:200]}", flush=True)
            else:
                passed += 1
        extra = f" (behavior {correct}/10)" if folder and behavior else ""
        print(f"{topic}: {passed}/10{extra}", flush=True)
        scores[topic] = passed
    weak = [topic for topic, count in scores.items() if count < threshold]
    metric = "Syntax" if folder else "References"
    print(f"{metric} {sum(scores.values())}/{10 * len(scores)}, minimum {min(scores.values())}/10")
    if tokens and all(n is not None for n in tokens):
        print(f"Input tokens per task: mean {sum(tokens) / len(tokens):.1f}, "
              f"max {max(tokens)}, total {sum(tokens)}")
    if weak:
        print(f"Below {threshold}/10: {', '.join(weak)}")
    return int(bool(weak))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("topics", nargs="*")
    parser.add_argument("--answers", type=Path)
    parser.add_argument("--behavior", action="store_true",
                        help="also run native tests in a sandbox, without changing the syntax gate")
    parser.add_argument("--prompt", type=Path, default=BASE)
    parser.add_argument("--failures", type=argparse.FileType("x", encoding="utf-8"))
    parser.add_argument("--sloppy", type=Path, default=ROOT / "target/llvm/sloppy")
    args = parser.parse_args()
    raise SystemExit(score(args.sloppy.resolve(), args.answers, args.topics or names(),
                           args.failures, args.prompt, args.behavior))
