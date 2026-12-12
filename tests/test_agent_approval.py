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


def test_a_pull_request_not_opened_by_the_app_passes():
    v = decide(facts(pr_author="dana"))
    assert v.passed and "does not apply" in v.detail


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
    for k in ("AGENT_APP_LOGIN", "AGENT_APPROVER_TEAM", "AGENT_APPROVAL_TOKEN", "PR_AUTHOR", "GITHUB_STEP_SUMMARY"):
        monkeypatch.delenv(k, raising=False)


def test_missing_configuration_fails_closed(monkeypatch, capsys):
    _clear(monkeypatch)
    assert aa.main() == 2
    assert "not configured" in capsys.readouterr().out


def test_a_pull_request_from_someone_else_passes_without_a_token(monkeypatch, capsys):
    _clear(monkeypatch)
    monkeypatch.setenv("AGENT_APP_LOGIN", APP)
    monkeypatch.setenv("PR_AUTHOR", "a-fork-author")
    assert aa.main() == 0
    assert "does not apply" in capsys.readouterr().out


def test_the_apps_pull_request_without_a_token_fails_closed(monkeypatch, capsys):
    _clear(monkeypatch)
    monkeypatch.setenv("AGENT_APP_LOGIN", APP)
    monkeypatch.setenv("PR_AUTHOR", APP)
    monkeypatch.setenv("AGENT_APPROVER_TEAM", TEAM)
    assert aa.main() == 2
    assert "AGENT_APPROVAL_TOKEN" in capsys.readouterr().out
