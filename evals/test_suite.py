"""Check prompt isolation and syntax scoring without calling a model."""
from contextlib import redirect_stdout
from io import StringIO
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from aspect_score import score, syntax_error
from score import ROOT
from suite import BASE, cases, digest, names, prompt


class SuiteTest(unittest.TestCase):
    def test_only_the_task_and_starter_vary(self):
        for topic in names():
            for case in cases(topic).values():
                expected = ""
                if "given" in case:
                    expected += "Уже дано, НЕ повторяй:\n" + case["given"] + "\n"
                self.assertEqual(prompt(case), expected + case["ask"])

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.folder = Path(temp.name)

    def samples(self, topic, misses=0):
        base = BASE.read_text()
        return [dict(task=key, answer="bad" if i < misses else "good", model="example",
                     base_sha256=digest(base), prompt_sha256=digest(prompt(case)))
                for i, (key, case) in enumerate(cases(topic).items())]

    def evaluate(self, rows):
        for topic, items in rows.items():
            (self.folder / f"{topic}.jsonl").write_text(
                "".join(json.dumps(row) + "\n" for row in items))
        self.log = StringIO()
        with patch("aspect_score.syntax_error", side_effect=lambda *a: "error" if a[-1] == "bad" else ""), \
                redirect_stdout(StringIO()):
            return score(None, self.folder, list(rows), self.log)

    def test_a_perfect_topic_cannot_compensate_for_seven(self):
        rows = {"arrays": self.samples("arrays"), "sums": self.samples("sums", 3)}
        self.assertEqual(self.evaluate(rows), 1)
        misses = [json.loads(line) for line in self.log.getvalue().splitlines()]
        self.assertEqual(len(misses), 3)
        self.assertTrue(all(m["answer"] == "bad" and m["diagnostic"] == "error" for m in misses))
        rows["sums"] = self.samples("sums", 2)
        self.assertEqual(self.evaluate(rows), 0)

    def test_rejects_missing_and_duplicate_attempts(self):
        rows = self.samples("types")
        for invalid in (rows[:-1], rows[1:] + [rows[1]]):
            with self.assertRaises(ValueError):
                self.evaluate({"types": invalid})

    def test_rejects_mixed_prompts_and_models(self):
        for key in ("base_sha256", "prompt_sha256", "model", "effort", "round"):
            rows = self.samples("ffi")
            rows[1][key] = "changed"
            with self.assertRaises(ValueError):
                self.evaluate({"ffi": rows})

    def test_optional_behavior_never_changes_the_syntax_score(self):
        rows = self.samples("types")
        (self.folder / "types.jsonl").write_text(
            "".join(json.dumps(row) + "\n" for row in rows))
        with patch("aspect_score.syntax_error", return_value=""), \
                patch("aspect_score.grade", return_value="E0501") as grade, \
                redirect_stdout(StringIO()):
            self.assertEqual(score(None, self.folder, ["types"]), 0)
            grade.assert_not_called()
            self.assertEqual(score(None, self.folder, ["types"], behavior=True), 0)

    def test_formatting_tool_failures_are_not_syntax_errors(self):
        with patch("score.run", return_value=(2, "formatting changed tokens")):
            with self.assertRaises(RuntimeError):
                syntax_error(None, "types", {}, "fn f()->void{}")

    @unittest.skipUnless((ROOT / "target/llvm/sloppy").is_file(), "build Sloppy first")
    def test_only_parser_errors_count(self):
        compiler = ROOT / "target/llvm/sloppy"
        for code in ("fn f(x:int64)->r:int64 satisfies r>x{return x;}",
                     "fn f()->str{return 1;}", "fn f()->int64{return unknown;}",
                     "fn f(x:Buffer)->Buffer{return x;}", "fn f()->bool{return false;}"):
            self.assertEqual(syntax_error(compiler, "contracts", {}, code), "")
        self.assertEqual(syntax_error(compiler, "testing", {"given": "fn f()->void{}"},
                                      "test demo{assert(false);}"), "")
        self.assertIn("E0001", syntax_error(compiler, "functions", {},
                                            "fn f()->int64{return 1}"))
