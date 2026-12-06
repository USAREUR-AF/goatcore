# SPDX-License-Identifier: Apache-2.0
"""Tests for ops/quality/python: the CRAP arithmetic and its check against a
base ref, and mutate.py's scope units, scoring, shard merge and baseline check.
quality-python.yml runs them; they need radon (requirements.txt)."""
from __future__ import annotations

import importlib.util
import json
import subprocess
import sys
from pathlib import Path

import pytest

HERE = Path(__file__).resolve().parent


def load(name: str):
    spec = importlib.util.spec_from_file_location(name, HERE / f"{name}.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


crap = load("crap")
mutate = load("mutate")

SIMPLE = "def one(x):\n    return x + 1\n"
BRANCHY = "def many(x):\n" + "".join(f"    if x == {i}:\n        return {i}\n" for i in range(12)) + "    return -1\n"


def git(repo: Path, *args: str) -> str:
    return subprocess.run(["git", "-C", str(repo), *args], check=True, capture_output=True, text=True).stdout


@pytest.fixture
def repo(tmp_path: Path) -> Path:
    git(tmp_path, "init", "-q", "-b", "main")
    git(tmp_path, "config", "user.email", "t@example.org")
    git(tmp_path, "config", "user.name", "t")
    git(tmp_path, "config", "commit.gpgsign", "false")
    (tmp_path / "ops").mkdir()
    (tmp_path / "ops" / "a.py").write_text(SIMPLE)
    git(tmp_path, "add", ".")
    git(tmp_path, "commit", "-q", "-m", "base")
    git(tmp_path, "branch", "base")
    return tmp_path


def commit(repo: Path, path: str, text: str) -> None:
    (repo / path).write_text(text)
    git(repo, "add", ".")
    git(repo, "commit", "-q", "-m", "change")


def coverage_json(repo: Path, files: dict[str, tuple[list[int], list[int]]]) -> Path:
    out = repo / "cov.json"
    out.write_text(json.dumps({"files": {p: {"executed_lines": e, "missing_lines": m} for p, (e, m) in files.items()}}))
    return out


def run_crap(repo: Path, *args: str, baseline: dict | None = None) -> int:
    b = repo / "baseline.json"
    b.write_text(json.dumps(baseline or {"crap": {}}))
    return crap.main([*args, "--root", str(repo), "--baseline", str(b)])


def test_crap_formula_at_the_ends():
    assert crap.crap(5, 1.0) == 5.0
    assert crap.crap(5, 0.0) == 30.0
    assert crap.crap(10, 0.5) == 22.5


def test_functions_reads_methods_and_spans():
    fns = crap.functions("class K:\n    def m(self):\n        return 1\n" + SIMPLE)
    assert ("K.m", 2, 3, 1) in fns
    assert ("one", 4, 5, 1) in fns


def test_a_file_no_test_ran_counts_as_uncovered(repo: Path):
    scores, unparsed = crap.score_tree(repo, {"files": {}})
    assert scores["ops/a.py::one"]["coverage"] == 0.0
    assert scores["ops/a.py::one"]["crap"] == 2.0
    assert unparsed == []


def test_coverage_is_the_share_of_statements_run_in_the_span(repo: Path):
    commit(repo, "ops/a.py", BRANCHY)
    lines = list(range(2, 27))
    scores, _ = crap.score_tree(repo, {"files": {"ops/a.py": {"executed_lines": lines[:10], "missing_lines": lines[10:]}}})
    e = scores["ops/a.py::many"]
    assert e["complexity"] == 13
    assert e["coverage"] == round(10 / 25, 3)


def test_test_files_are_not_measured(repo: Path):
    commit(repo, "ops/test_a.py", BRANCHY)
    scores, _ = crap.score_tree(repo, {"files": {}})
    assert not any(k.startswith("ops/test_a.py") for k in scores)


def test_check_refuses_a_new_function_over_the_threshold(repo: Path, capsys):
    commit(repo, "ops/b.py", BRANCHY)
    assert run_crap(repo, "check", "--coverage", str(coverage_json(repo, {})), "--base", "base") == 1
    assert "new function over 30" in capsys.readouterr().out


def test_check_passes_a_new_function_the_tests_cover(repo: Path):
    commit(repo, "ops/b.py", BRANCHY)
    cov = coverage_json(repo, {"ops/b.py": (list(range(1, 28)), [])})
    assert run_crap(repo, "check", "--coverage", str(cov), "--base", "base") == 0


def test_check_holds_a_listed_function_to_its_baseline(repo: Path, capsys):
    commit(repo, "ops/b.py", BRANCHY)
    git(repo, "branch", "-f", "base")
    commit(repo, "ops/b.py", BRANCHY.replace("return -1", "return -2"))
    cov = str(coverage_json(repo, {}))
    assert run_crap(repo, "check", "--coverage", cov, "--base", "base",
                    baseline={"crap": {"ops/b.py::many": 182.0}}) == 0
    assert run_crap(repo, "check", "--coverage", cov, "--base", "base",
                    baseline={"crap": {"ops/b.py::many": 100.0}}) == 1
    assert "changed function over 30" in capsys.readouterr().out


def test_check_judges_an_unchanged_file_only_with_whole_tree(repo: Path, capsys):
    commit(repo, "ops/b.py", BRANCHY)
    git(repo, "branch", "-f", "base")
    cov = str(coverage_json(repo, {}))
    assert run_crap(repo, "check", "--coverage", cov, "--base", "base") == 0
    assert run_crap(repo, "check", "--coverage", cov, "--base", "base",
                    baseline={"crap": {"ops/b.py::many": 50.0}}) == 0
    assert run_crap(repo, "check", "--coverage", cov, "--base", "base", "--whole-tree",
                    baseline={"crap": {"ops/b.py::many": 50.0}}) == 1
    assert "rose above its baseline" in capsys.readouterr().out


def test_check_holds_a_listed_function_in_a_changed_file(repo: Path, capsys):
    commit(repo, "ops/b.py", BRANCHY)
    git(repo, "branch", "-f", "base")
    commit(repo, "ops/b.py", BRANCHY + "\n\ndef other():\n    return 0\n")
    cov = str(coverage_json(repo, {}))
    assert run_crap(repo, "check", "--coverage", cov, "--base", "base",
                    baseline={"crap": {"ops/b.py::many": 50.0}}) == 1
    assert "rose above its baseline" in capsys.readouterr().out


def test_changed_lines_reads_new_side_hunks(repo: Path):
    commit(repo, "ops/a.py", SIMPLE + "\n\ndef two():\n    return 2\n")
    assert crap.changed_lines(repo, "base") == {"ops/a.py": {3, 4, 5, 6}}


def test_over_lists_only_functions_past_the_threshold(repo: Path, capsys):
    commit(repo, "ops/b.py", BRANCHY)
    assert run_crap(repo, "over", "--coverage", str(coverage_json(repo, {}))) == 0
    assert json.loads(capsys.readouterr().out) == {"ops/b.py::many": 182.0}


def test_units_follow_the_three_ways_to_name_tests():
    files = ["ops/a.py", "ops/b.py"]
    assert mutate.units({"tests": ["t.py"]}, files) == [
        (files, "python -m pytest -x -q -p no:cacheprovider t.py")]
    assert mutate.units({"command": "python3 x.py && python3 y.py"}, files) == [
        (files, "bash -c 'python3 x.py && python3 y.py'")]
    assert mutate.units({"command": "python3 {file} --self-test"}, files) == [
        (["ops/a.py"], "bash -c 'python3 ops/a.py --self-test'"),
        (["ops/b.py"], "bash -c 'python3 ops/b.py --self-test'")]
    assert mutate.units({"commands": {"ops/a.py": "true", "ops/b.py": "false"}}, files) == [
        (["ops/a.py"], "bash -c true"), (["ops/b.py"], "bash -c false")]


def test_score_leaves_timeouts_and_unviable_out():
    assert mutate.score({"caught": 3, "missed": 1, "timeout": 7, "unviable": 9}) == 0.75
    assert mutate.score({"caught": 0, "missed": 0, "timeout": 2, "unviable": 0}) is None


def result(scope: str, shard: str, caught: int, missed: int, line: int = 1) -> dict:
    c = {"caught": caught, "missed": missed, "timeout": 1, "unviable": 0, "error": 0,
         "missed_mutants": [{"line": line, "operator": "core/AddNot", "in": "f", "diff": "-a\n+b"}] * missed}
    return {"scope": scope, "shard": shard, "files": {"ops/a.py": c}, "sessions": []}


def test_merge_adds_the_shards_of_a_scope():
    m = mutate.merge([result("s", "0/2", 3, 1, line=9), result("s", "1/2", 5, 1, line=2)])["s"]
    assert (m["caught"], m["missed"], m["timeout"], m["score"]) == (8, 2, 2, 0.8)
    assert [x["line"] for x in m["files"]["ops/a.py"]["missed_mutants"]] == [2, 9]
    assert sorted(m["shards"]) == ["0/2", "1/2"]


def check(tmp_path: Path, results: list[dict], baseline: dict) -> int:
    d = tmp_path / "res"
    d.mkdir()
    for i, r in enumerate(results):
        (d / f"{i}.json").write_text(json.dumps(r))
    b = tmp_path / "baseline.json"
    b.write_text(json.dumps({"mutation": baseline}))
    return mutate.main(["check", "--results", str(d), "--baseline", str(b)])


def test_check_refuses_a_scope_below_its_baseline(tmp_path: Path):
    assert check(tmp_path, [result("s", "0/1", 6, 4)], {"s": {"score": 0.7}}) == 1


def test_check_passes_a_scope_at_its_baseline(tmp_path: Path):
    assert check(tmp_path, [result("s", "0/1", 7, 3)], {"s": {"score": 0.7}}) == 0


def test_check_passes_a_scope_with_no_baseline(tmp_path: Path):
    assert check(tmp_path, [result("new", "0/1", 1, 9)], {}) == 0


def test_the_committed_config_parses_and_names_existing_files():
    import tomllib
    config = tomllib.loads((HERE / "quality.toml").read_text())
    root = HERE.parents[2]
    for name, s in config["scope"].items():
        for f in s["files"]:
            assert (root / f).is_file(), f"{name}: {f}"
        for t in s.get("tests", []):
            assert (root / t).is_file(), f"{name}: {t}"
        if "commands" in s:
            assert sorted(s["commands"]) == sorted(s["files"]), name
    json.loads((HERE / "baseline.json").read_text())


if __name__ == "__main__":
    sys.exit(pytest.main([__file__, "-q"]))
