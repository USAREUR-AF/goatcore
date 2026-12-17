"""Tests for .github/agent-approval/check.py (ADR 1334)."""
import importlib.util
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
_spec = importlib.util.spec_from_file_location("agent_approval", ROOT / ".github/agent-approval/check.py")
aa = importlib.util.module_from_spec(_spec)
sys.modules["agent_approval"] = aa  # dataclasses look the module up by name
_spec.loader.exec_module(aa)

APP = "goat-agent[bot]"
TEAM = "platform"
HEAD = "b" * 40
OLD = "a" * 40
PATTERNS = aa.codeowners_patterns((ROOT / "CODEOWNERS").read_text())


def review(login, state, commit=HEAD):
    return {"user": {"login": login}, "state": state, "commit_id": commit}


def commit(author="dana", committer="dana"):
    return {"author": {"login": author}, "committer": {"login": committer}}


def facts(**kw):
    base = dict(pr_author=APP, head=HEAD, reviews=[], commits=[commit()],
                changed=["docs/design/example.md"], team={"dana", "lee"})
    base.update(kw)
    return aa.Facts(**base)


def decide(f):
    return aa.decide(f, APP, TEAM, PATTERNS)


def test_a_pull_request_the_app_neither_opened_nor_pushed_to_passes():
    v = decide(facts(pr_author="dana"))
    assert v.passed and "does not apply" in v.detail


def test_a_person_opens_and_the_app_pushes_the_rule_applies():
    # ADR 1334 Amendment 1: a person opens the pull request; the App pushes.
    v = decide(facts(pr_author="dana", app_pushed=True))
    assert not v.passed and "needs an approval" in v.detail
    v = decide(facts(pr_author="dana", app_pushed=True, reviews=[review("lee", "APPROVED")]))
    assert v.passed and v.approvers == ["lee"]


def run(login, number=7):
    return {"triggering_actor": {"login": login}, "pull_requests": [{"number": number}]}


def test_the_apps_earlier_push_is_read_from_the_runs_of_this_check():
    assert aa.pushers_from_runs([run("dana"), run(APP)], 7) == {"dana", APP}
    # a run for another pull request, or for a fork (no pull request listed), is not this one's
    assert aa.pushers_from_runs([run(APP, 8), {"triggering_actor": {"login": APP}, "pull_requests": []}], 7) == set()
    # an older run with no triggering actor names its actor
    assert aa.pushers_from_runs([{"actor": {"login": APP}, "pull_requests": [{"number": 7}]}], 7) == {APP}


def test_the_marker_status_records_a_push_by_the_app():
    assert aa.marked_pushed([{"context": "ci"}, {"context": aa.PUSHED_MARKER}])
    assert not aa.marked_pushed([{"context": "agent-approval"}])


def test_no_approval_is_refused():
    v = decide(facts())
    assert not v.passed and "needs an approval" in v.detail


def test_the_directing_person_may_approve_an_ordinary_change():
    v = decide(facts(reviews=[review("dana", "APPROVED")]))
    assert v.passed and v.approvers == ["dana"]


def test_an_approval_from_outside_the_team_does_not_count():
    v = decide(facts(reviews=[review("sam", "APPROVED")]))
    assert not v.passed and "do not count: sam" in v.detail


def test_an_approval_of_an_earlier_commit_does_not_count():
    v = decide(facts(reviews=[review("lee", "APPROVED", OLD)]))
    assert not v.passed


def test_a_later_request_for_changes_withdraws_an_approval():
    v = decide(facts(reviews=[review("lee", "APPROVED"), review("lee", "CHANGES_REQUESTED")]))
    assert not v.passed


def test_a_later_comment_keeps_an_approval():
    v = decide(facts(reviews=[review("lee", "APPROVED"), review("lee", "COMMENTED")]))
    assert v.passed


def test_a_self_approval_on_a_sensitive_path_is_refused():
    v = decide(facts(changed=["CODEOWNERS"], reviews=[review("dana", "APPROVED")]))
    assert not v.passed and "not an author or committer" in v.detail
    assert v.sensitive == ["CODEOWNERS"]


def test_a_committer_counts_as_writing_the_change():
    v = decide(facts(changed=["CODEOWNERS"], commits=[commit("lee", "dana")],
                     reviews=[review("dana", "APPROVED")]))
    assert not v.passed


def test_a_second_member_approves_a_sensitive_path():
    v = decide(facts(changed=["CODEOWNERS"], reviews=[review("dana", "APPROVED"), review("lee", "APPROVED")]))
    assert v.passed and v.approvers == ["lee"]


def test_githubs_own_committer_is_not_a_person():
    v = decide(facts(changed=["CODEOWNERS"], commits=[commit("dana", "web-flow")],
                     reviews=[review("lee", "APPROVED")]))
    assert v.passed


def test_codeowners_patterns_match_what_they_name():
    assert aa.sensitive(["CODEOWNERS", ".github/dependabot.yml", "docs/readme.md"], PATTERNS) == \
        ["CODEOWNERS", ".github/dependabot.yml"]
    rx = aa.pattern_regex
    assert rx("/ops/upstream/").match("ops/upstream/deps/zenoh.yaml")
    assert not rx("/ops/upstream/").match("ops/upstreamx/a")
    assert rx("/ops/ci/check-x.sh").match("ops/ci/check-x.sh")
    assert not rx("/ops/ci/check-x.sh").match("x/ops/ci/check-x.sh")
    assert rx("*.lock").match("a/b/c.lock")


def _clear(monkeypatch):
    for k in ("AGENT_APP_LOGIN", "AGENT_APPROVER_TEAM", "AGENT_APPROVAL_TOKEN", "PR_AUTHOR", "PR_SENDER",
              "PR_NUMBER", "GITHUB_TOKEN", "GITHUB_OUTPUT", "GITHUB_STEP_SUMMARY", "STATUS_SHA"):
        monkeypatch.delenv(k, raising=False)


def test_missing_configuration_fails_closed(monkeypatch, capsys):
    _clear(monkeypatch)
    assert aa.main() == 2
    assert "not configured" in capsys.readouterr().out


def test_missing_configuration_after_a_review_posts_error_on_the_head(monkeypatch, tmp_path):
    _clear(monkeypatch)
    out = tmp_path / "out"
    monkeypatch.setenv("GITHUB_OUTPUT", str(out))
    monkeypatch.setenv("PR_NUMBER", "7")
    monkeypatch.setenv("GITHUB_TOKEN", "t")
    monkeypatch.setattr(aa, "read_pr", lambda repo, n, tok: {"user": {"login": APP}, "head": {"sha": HEAD}})
    assert aa.main() == 2
    text = out.read_text()
    assert f"head={HEAD}" in text and "state=error" in text


def test_an_unreadable_pull_request_after_a_review_posts_error(monkeypatch, tmp_path):
    # The workflow named the head from the review's run; an earlier success on
    # it must not stand when the pull request cannot be read.
    _clear(monkeypatch)
    out = tmp_path / "out"
    monkeypatch.setenv("GITHUB_OUTPUT", str(out))
    monkeypatch.setenv("PR_NUMBER", "7")
    monkeypatch.setenv("GITHUB_TOKEN", "t")
    def down(*a):
        raise aa.ApiError("GET pulls/7: 503")
    monkeypatch.setattr(aa, "read_pr", down)
    assert aa.main() == 2
    assert "state=error" in out.read_text()


def test_in_the_merge_queue_the_verdict_is_posted_on_the_queue_commit(monkeypatch, tmp_path):
    _clear(monkeypatch)
    out = tmp_path / "out"
    monkeypatch.setenv("GITHUB_OUTPUT", str(out))
    monkeypatch.setenv("PR_NUMBER", "7")
    monkeypatch.setenv("GITHUB_TOKEN", "t")
    monkeypatch.setenv("STATUS_SHA", OLD)
    monkeypatch.setattr(aa, "read_pr", lambda repo, n, tok: {"user": {"login": APP}, "head": {"sha": HEAD}})
    assert aa.main() == 2
    text = out.read_text()
    assert f"head={OLD}" in text and f"head={HEAD}" not in text and "state=error" in text


def test_a_renamed_file_counts_its_old_path():
    files = [{"filename": "docs/x.md", "previous_filename": "CODEOWNERS"}, {"filename": "docs/y.md"}]
    assert aa.changed_paths(files, 2) == ["docs/x.md", "CODEOWNERS", "docs/y.md"]
    f = facts(changed=aa.changed_paths(files, 2), reviews=[review("dana", "APPROVED")])
    assert not decide(f).passed


def test_a_short_file_list_is_refused():
    import pytest
    with pytest.raises(aa.ApiError, match="2 of the pull request's 3001"):
        aa.changed_paths([{"filename": "a"}, {"filename": "b"}], 3001)


PR = {"number": 7, "user": {"login": "dana"}, "head": {"sha": HEAD, "ref": "topic"}}


def _person_opened(monkeypatch):
    _clear(monkeypatch)
    monkeypatch.setenv("AGENT_APP_LOGIN", APP)
    monkeypatch.setenv("PR_AUTHOR", "dana")
    monkeypatch.setenv("PR_NUMBER", "7")
    monkeypatch.setenv("GITHUB_TOKEN", "t")
    monkeypatch.setattr(aa, "read_pr", lambda repo, n, tok: PR)


def test_a_pull_request_the_app_took_no_part_in_passes_without_a_team_token(monkeypatch, capsys):
    _person_opened(monkeypatch)
    monkeypatch.setattr(aa, "app_pushed", lambda repo, pr, app, tok: False)
    assert aa.main() == 0
    assert "does not apply" in capsys.readouterr().out


def test_an_earlier_push_by_the_app_needs_the_team_token(monkeypatch, capsys):
    _person_opened(monkeypatch)
    monkeypatch.setattr(aa, "app_pushed", lambda repo, pr, app, tok: True)
    monkeypatch.setenv("AGENT_APPROVER_TEAM", TEAM)
    assert aa.main() == 2
    assert "AGENT_APPROVAL_TOKEN" in capsys.readouterr().out


def test_a_push_by_the_app_posts_the_marker_and_needs_the_team_token(monkeypatch, tmp_path, capsys):
    _person_opened(monkeypatch)
    out = tmp_path / "out"
    monkeypatch.setenv("GITHUB_OUTPUT", str(out))
    monkeypatch.setenv("PR_SENDER", APP)
    def no_history(*a):
        raise AssertionError("a push by the App is decided from the event")
    monkeypatch.setattr(aa, "app_pushed", no_history)
    assert aa.main() == 2
    assert "marker=1" in out.read_text()
    assert "AGENT_APPROVAL_TOKEN" in capsys.readouterr().out


def test_who_pushed_unreadable_fails_closed(monkeypatch, capsys):
    _person_opened(monkeypatch)
    def down(*a):
        raise aa.ApiError("GET runs: 503")
    monkeypatch.setattr(aa, "app_pushed", down)
    assert aa.main() == 2
    assert "fails closed" in capsys.readouterr().out


def test_the_apps_pull_request_without_a_token_fails_closed(monkeypatch, capsys):
    _clear(monkeypatch)
    monkeypatch.setenv("AGENT_APP_LOGIN", APP)
    monkeypatch.setenv("PR_AUTHOR", APP)
    monkeypatch.setenv("AGENT_APPROVER_TEAM", TEAM)
    assert aa.main() == 2
    assert "AGENT_APPROVAL_TOKEN" in capsys.readouterr().out


# ------------------------------------------------ the verdict comes only from the default branch
#
# A pull request can edit any workflow file it carries, and GitHub runs a
# pull request's own copy of a workflow on `pull_request_review`. These tests
# hold the properties that keep such an edit from changing the verdict: the
# status is posted only by agent-approval.yml, which runs only on events that
# use the default branch's copy, checks out only the default branch, and
# reads nothing from the review relay but the pull request number.

import re as _re

import yaml as _yaml

WF = ROOT / ".github/workflows"


def _load(name):
    doc = _yaml.safe_load((WF / name).read_text())
    doc["on"] = doc.pop(True, doc.get("on"))  # YAML reads the key `on` as true
    return doc


def test_the_evaluator_runs_only_on_default_branch_events():
    doc = _load("agent-approval.yml")
    assert set(doc["on"]) == {"pull_request_target", "workflow_run", "merge_group"}
    assert doc["on"]["workflow_run"]["workflows"] == ["agent-approval-review"]


def test_the_evaluator_checks_out_only_the_default_branch():
    doc = _load("agent-approval.yml")
    refs = [s.get("with", {}).get("ref") for j in doc["jobs"].values() for s in j["steps"]
            if str(s.get("uses", "")).startswith("actions/checkout@")]
    assert refs == ["${{ github.event.repository.default_branch }}"]


def test_the_evaluator_reads_only_the_pull_request_number_and_head_from_the_relay():
    # head_sha is GitHub's record of the reviewed head, used only to post an
    # error when the pull request cannot be read.
    text = (WF / "agent-approval.yml").read_text()
    uses = set(_re.findall(r"github\.event\.workflow_run\.[A-Za-z0-9_.\[\]]+", text))
    assert uses == {"github.event.workflow_run.pull_requests[0].number", "github.event.workflow_run.head_sha"}


def test_the_review_relay_has_no_permissions_and_posts_nothing():
    doc = _load("agent-approval-review.yml")
    assert set(doc["on"]) == {"pull_request_review"}
    assert doc["permissions"] == {}
    for job in doc["jobs"].values():
        assert job["permissions"] == {}
        assert job["name"] != "agent-approval"
        for step in job["steps"]:
            assert "uses" not in step
            assert not _re.search(r"\b(gh|curl|wget)\b|statuses|GITHUB_TOKEN|secrets\.", step.get("run", ""))


def test_the_evaluator_reads_the_sender_only_on_a_push_event():
    text = (WF / "agent-approval.yml").read_text()
    assert "github.event_name == 'pull_request_target' && github.event.sender.login || ''" in text
    assert _load("agent-approval.yml")["jobs"]["evaluate"]["permissions"]["actions"] == "read"


def test_only_the_evaluator_writes_the_agent_approval_status():
    for path in sorted(WF.glob("*.y*ml")):
        doc = _load(path.name)
        for key, job in (doc.get("jobs") or {}).items():
            assert key != "agent-approval" and job.get("name") != "agent-approval", path.name
        if path.name != "agent-approval.yml":
            assert "context=agent-approval" not in path.read_text(), path.name
            assert aa.PUSHED_MARKER not in path.read_text(), path.name


def test_app_pushed_reads_the_runs_then_the_commit_statuses(monkeypatch):
    calls = []
    def fake(path, token, key=""):
        calls.append(path)
        if "/actions/workflows/agent-approval.yml/runs" in path:
            assert "event=pull_request_target" in path and "branch=topic%2Fx" in path and key == "workflow_runs"
            return [run("dana")]
        if path.endswith("/pulls/7/commits"):
            return [{"sha": "c1"}, {"sha": "c2"}]
        if path.endswith("/commits/c2/statuses"):
            return [{"context": aa.PUSHED_MARKER}]
        return []
    monkeypatch.setattr(aa, "api", fake)
    pr = {"number": 7, "head": {"ref": "topic/x"}}
    assert aa.app_pushed("o/r", pr, APP, "t")
    assert calls[-1].endswith("/commits/c2/statuses")
    monkeypatch.setattr(aa, "api", lambda path, token, key="": [run(APP)] if "runs" in path else [])
    assert aa.app_pushed("o/r", pr, APP, "t")
    monkeypatch.setattr(aa, "api", lambda path, token, key="": [])
    assert not aa.app_pushed("o/r", pr, APP, "t")
