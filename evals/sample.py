"""Collect independent one-shot answers via Chat Completions or a local command."""
import argparse
import json
import subprocess
import urllib.request
from pathlib import Path

from suite import COMPILER, digest, pilot_cases, prompt, read_guide


def request(url, model, prompt, *, effort="none"):
    messages = [dict(role="user", content=prompt)]
    data = json.dumps(dict(
        model=model, messages=messages,
        temperature=0, max_tokens=1024, reasoning_effort=effort,
    )).encode()
    req = urllib.request.Request(url, data, {"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=180) as response:
        reply = json.load(response)
    choice = reply["choices"][0]
    return dict(model=reply["model"], answer=choice["message"]["content"],
                finish=choice["finish_reason"], usage=reply.get("usage", {}))


def generate(args, guide, key, case):
    content = prompt(guide, case)
    if args.runner:
        answer = subprocess.check_output([args.runner.resolve()], input=content,
                                         encoding="utf-8", timeout=180)
        result = dict(model=args.model, answer=answer, finish=None, usage={})
    else:
        result = request(args.url, args.model, content, effort=args.effort)
    return dict(task=key, guide_sha256=digest(guide), prompt_sha256=digest(content),
                effort=args.effort, **result)


def arguments(description):
    parser = argparse.ArgumentParser(description=description)
    parser.add_argument("model")
    parser.add_argument("output", type=Path)
    parser.add_argument("--url", default="http://127.0.0.1:1234/v1/chat/completions")
    parser.add_argument("--runner", type=Path, help="executable that reads a prompt and writes one answer")
    parser.add_argument("--sloppy", type=Path, default=COMPILER)
    parser.add_argument("--effort", default="none")
    return parser


def main():
    args = arguments(__doc__).parse_args()
    guide = read_guide(args.sloppy.resolve())
    with args.output.open("x", encoding="utf-8") as out:
        for key, case in pilot_cases().items():
            row = generate(args, guide, key, case)
            print(json.dumps(row, ensure_ascii=False), file=out, flush=True)
            print(key, row["finish"], row["usage"].get("prompt_tokens"), flush=True)


if __name__ == "__main__":
    main()
