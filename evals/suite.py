"""Independent prompts. Only the task and optional starter code reach the model."""
import hashlib
import json
from pathlib import Path
import tomllib

HERE = Path(__file__).resolve().parent
TOPICS = HERE / "aspects"
BASE = HERE / "prompts" / "universal.md"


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


def prompt(case):
    given = "Уже дано, НЕ повторяй:\n" + case["given"] + "\n" if case.get("given") else ""
    return given + case["ask"]


def load_answers(path, tasks, base):
    rows = [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines()]
    if len(rows) != len(tasks) or {r["task"] for r in rows} != tasks.keys():
        raise ValueError(f"{path}: expected exactly one answer per task")
    for row in rows:
        key = row["task"]
        if (row["base_sha256"] != digest(base)
                or row["prompt_sha256"] != digest(prompt(tasks[key]))):
            raise ValueError(f"{path}: prompt changed at {key}")
    return {row["task"]: row for row in rows}
