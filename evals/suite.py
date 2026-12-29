"""Shared task loading and prompt verification for both evaluation sets."""
import hashlib
import json
from pathlib import Path
import subprocess
import tomllib

HERE = Path(__file__).resolve().parent
TOPICS = HERE / "aspects"
COMPILER = HERE.parent / "target/llvm/sloppy"


def pilot_cases():
    tasks = {}
    for test in sorted((HERE / "tasks").glob("*.test.sloppy")):
        key = test.name.removesuffix(".test.sloppy")
        with test.with_name(f"{key}.sloppy").open(encoding="utf-8") as source:
            question = next((line[3:].strip() for line in source if line.startswith("// ")), None)
        if not question:
            raise ValueError(f"missing question for {key}")
        tasks[key] = dict(ask=question, test=test)
    if not tasks:
        raise ValueError("missing pilot tasks")
    return tasks


def read_guide(compiler):
    return subprocess.check_output([compiler, "guide"]).decode("utf-8")


def names():
    return sorted(path.stem for path in TOPICS.glob("*.toml"))


def cases(topic):
    if topic not in names():
        raise ValueError(f"unknown topic: {topic}")
    data = tomllib.loads((TOPICS / f"{topic}.toml").read_text(encoding="utf-8"))
    if len(data) != 10 or len(set(c["ask"] for c in data.values())) != 10:
        raise ValueError(f"{topic}: expected ten different tasks")
    return data


def digest(text):
    return hashlib.sha256(text.encode()).hexdigest()


def prompt(guide, case):
    given = "Уже дано, НЕ повторяй:\n" + case["given"] + "\n" if case.get("given") else ""
    return guide.rstrip("\r\n") + "\n\n" + given + case["ask"]


def load_answers(path, tasks, guide):
    rows = [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines()]
    if len(rows) != len(tasks) or {r["task"] for r in rows} != tasks.keys():
        raise ValueError(f"{path}: expected exactly one answer per task")
    for row in rows:
        key = row["task"]
        if (row.get("guide_sha256") != digest(guide)
                or row["prompt_sha256"] != digest(prompt(guide, tasks[key]))):
            raise ValueError(f"{path}: prompt changed at {key}")
    return {row["task"]: row for row in rows}
