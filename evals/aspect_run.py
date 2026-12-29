"""One shared prompt for every task. Never execute model output here."""
from concurrent.futures import ThreadPoolExecutor
import json
from itertools import chain

from sample import arguments, generate
from suite import cases, names, read_guide


def main():
    parser = arguments(__doc__)
    parser.add_argument("topics", nargs="*")
    parser.add_argument("--jobs", type=int, default=1)
    args = parser.parse_args()
    guide = read_guide(args.sloppy.resolve())
    args.output.mkdir(parents=True, exist_ok=True)
    snapshot = args.output / "guide.txt"
    if not snapshot.exists():
        with snapshot.open("x", encoding="utf-8") as out:
            out.write(guide)
    if snapshot.read_text(encoding="utf-8") != guide:
        parser.error("guide changed, use a new output directory")

    def answer(item):
        return generate(args, guide, *item)

    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        for index, topic in enumerate(args.topics or names()):
            tasks = iter(cases(topic).items())
            path = args.output / f"{topic}.jsonl"
            with path.open("x", encoding="utf-8") as out:
                # Let the server finish loading the model before concurrent requests.
                first = [answer(next(tasks))] if index == 0 and args.jobs > 1 else []
                for row in chain(first, pool.map(answer, tasks)):
                    print(json.dumps(row, ensure_ascii=False), file=out, flush=True)
                    print(topic, row["task"], row["finish"], flush=True)


if __name__ == "__main__":
    main()
