"""Collect independent one-shot answers via Chat Completions or a local command."""
import argparse
import hashlib
import json
import subprocess
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TASKS = Path(__file__).with_name("tasks")
PROMPT = (
    "Напиши решение на языке Sloppy. Верни только исходный код одного файла, "
    "без Markdown, пояснений, импортов, внешних функций, main и тестов."
)


def request(url, model, prompt, *, system=None, effort="none"):
    messages = [dict(role="user", content=prompt)]
    if system is not None:
        messages.insert(0, dict(role="system", content=system))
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


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("model")
    parser.add_argument("output", type=Path)
    parser.add_argument("--url", default="http://127.0.0.1:1234/v1/chat/completions")
    parser.add_argument("--runner", type=Path, help="executable that reads a prompt and writes one answer")
    parser.add_argument("--prompt", type=Path, help="run one extra prompt instead of the baseline pair")
    parser.add_argument("--system", type=Path, help="use one system prompt just like aspect_run.py")
    parser.add_argument("--no-guide", action="store_true", help="use the extra prompt by itself")
    parser.add_argument("--sloppy", default=ROOT / "target/llvm/sloppy")
    args = parser.parse_args()
    guide = subprocess.check_output([args.sloppy, "guide"]).decode()
    digest = hashlib.sha256(guide.encode()).hexdigest()
    ebnf = f"EBNF Sloppy:\n{guide}\n"
    modes = {"bare": "", "ebnf": ebnf}
    system = None
    if args.system:
        if args.prompt or args.runner or args.no_guide:
            parser.error("--system is a separate mode, without --prompt, --no-guide or --runner")
        system = args.system.read_text(encoding="utf-8")
        modes = {args.system.stem: ""}
    elif args.prompt:
        prefix = "" if args.no_guide else ebnf
        mode = ("" if args.no_guide else "ebnf+") + args.prompt.stem
        modes = {mode: prefix + args.prompt.read_text(encoding="utf-8") + "\n"}
    elif args.no_guide:
        parser.error("--no-guide requires --prompt")
    with args.output.open("x", encoding="utf-8") as out:
        for i, test in enumerate(sorted(TASKS.glob("*.test.sloppy"))):
            task = test.name.removesuffix(".test.sloppy")
            with (TASKS / f"{task}.sloppy").open(encoding="utf-8") as source:
                first = source.readline()
                if not first.startswith("// "):
                    raise ValueError(f"missing question for {task}")
                question = first[3:].strip()
            for name in (modes if i % 2 == 0 else reversed(modes)):
                prompt = question if system else modes[name] + PROMPT + "\n" + question
                if args.runner:
                    answer = subprocess.check_output([args.runner.resolve()], input=prompt,
                                                     text=True, timeout=180)
                    result = dict(model=args.model, answer=answer, finish=None, usage={})
                else:
                    result = request(args.url, args.model, prompt, system=system)
                row = dict(task=task, mode=name, guide_sha256=digest,
                           prompt_sha256=hashlib.sha256(prompt.encode()).hexdigest(), **result)
                if system:
                    row["base_sha256"] = hashlib.sha256(system.encode()).hexdigest()
                print(json.dumps(row, ensure_ascii=False), file=out, flush=True)
                print(task, name, result["finish"], result["usage"].get("prompt_tokens"), flush=True)


if __name__ == "__main__":
    main()
