"""One shared prompt for every task. Never execute model output here."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path

from sample import request
from suite import BASE, names, cases, prompt, digest


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("model")
    parser.add_argument("output", type=Path)
    parser.add_argument("topics", nargs="*")
    parser.add_argument("--url", default="http://127.0.0.1:1234/v1/chat/completions")
    parser.add_argument("--prompt", type=Path, default=BASE)
    parser.add_argument("--jobs", type=int, default=1)
    parser.add_argument("--effort", default="none")
    args = parser.parse_args()
    base = args.prompt.read_text(encoding="utf-8")
    args.output.mkdir(parents=True, exist_ok=True)
    snapshot = args.output / "prompt.md"
    if not snapshot.exists():
        with snapshot.open("x", encoding="utf-8") as out:
            out.write(base)
    if snapshot.read_text(encoding="utf-8") != base:
        parser.error("prompt changed, use a new output directory")

    def generate(item):
        key, case = item
        user = prompt(case)
        row = dict(task=key, base_sha256=digest(base), prompt_sha256=digest(user),
                   effort=args.effort)
        result = request(args.url, args.model, user, system=base, effort=args.effort)
        return {**row, **result}

    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        for topic in args.topics or names():
            tasks = cases(topic)
            path = args.output / f"{topic}.jsonl"
            with path.open("x", encoding="utf-8") as out:
                for row in pool.map(generate, tasks.items()):
                    print(json.dumps(row, ensure_ascii=False), file=out, flush=True)
                    print(topic, row["task"], row["finish"], flush=True)


if __name__ == "__main__":
    main()
