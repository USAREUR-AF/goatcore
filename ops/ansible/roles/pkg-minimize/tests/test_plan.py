"""Tests for files/pkg-minimize-plan.py: the decision, its hash and every refusal."""
import importlib.util
import subprocess
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("plan", HERE.parent / "files" / "pkg-minimize-plan.py")
plan_mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(plan_mod)

SPEC = {"keep": ["openssh-server", "curl", "linux-image-6.8.0-1-generic"],
        "candidates": {"conveniences": ["byobu", "tmux", "nano"], "radios": ["bluez"]}}


def pkgs(*names):
    return {n: {"name": n.split(":")[0], "version": "1.0"} for n in names}


def sim(lines, rc=0, err=""):
    def f(argv):
        return subprocess.CompletedProcess(argv, rc, stdout="\n".join(lines), stderr=err)
    return f


def test_clean_purge_names_only_its_groups():
    installed = pkgs("openssh-server", "curl", "byobu", "tmux", "vim-tiny")
    out = plan_mod.plan(SPEC, installed, {"curl"},
                        sim(["Purg byobu [5.1]", "Purg tmux [3.4]", "Conf x"]))
    assert out["refusals"] == []
    assert [p["package"] for p in out["decision"]["purge"]] == ["byobu", "tmux"]
    assert out["decision"]["mark_manual"] == ["openssh-server"]
    assert out["decision"]["pin_never_install"] == ["byobu", "tmux"]
    assert out["decision"]["install_recommends"] is False


def test_uninstalled_candidates_are_skipped_and_nothing_to_do_is_not_a_refusal():
    out = plan_mod.plan(SPEC, pkgs("openssh-server"), set(), sim([]))
    assert out["refusals"] == [] and out["decision"]["purge"] == []


def test_refuses_an_unnamed_removal():
    out = plan_mod.plan(SPEC, pkgs("byobu", "ubuntu-server"), set(),
                        sim(["Purg byobu [5.1]", "Purg ubuntu-server [1.539]"]))
    assert any("no purge group names: ubuntu-server" in r for r in out["refusals"])


def test_refuses_taking_a_keep_package():
    out = plan_mod.plan(SPEC, pkgs("bluez", "curl"), set(),
                        sim(["Purg bluez [5]", "Remv curl [8]"]))
    assert any("keep-list packages: curl" in r for r in out["refusals"])


def test_refuses_an_install():
    out = plan_mod.plan(SPEC, pkgs("nano"), set(), sim(["Purg nano [7]", "Inst vim [9]"]))
    assert any("install or upgrade: vim" in r for r in out["refusals"])


def test_refuses_a_package_on_both_lists():
    spec = {"keep": ["tmux"], "candidates": {"c": ["tmux"]}}
    out = plan_mod.plan(spec, pkgs("tmux"), set(), sim([]))
    assert any("keep list and in a purge group: tmux" in r for r in out["refusals"])
    assert out["decision"]["purge"] == []


def test_refuses_when_apt_cannot_plan():
    out = plan_mod.plan(SPEC, pkgs("nano"), set(), sim([], rc=100, err="E: broken"))
    assert any("cannot plan the purge: E: broken" in r for r in out["refusals"])


def test_hash_follows_the_decision_only():
    a = plan_mod.plan(SPEC, pkgs("tmux"), set(), sim(["Purg tmux [3]"]))
    b = plan_mod.plan(SPEC, pkgs("tmux", "vim-tiny"), set(), sim(["Purg tmux [3]"]))
    assert a["sha256"] == b["sha256"]  # an unrelated package does not change the decision
    newer = pkgs("tmux")
    newer["tmux"]["version"] = "1.1"
    c = plan_mod.plan(SPEC, newer, set(), sim(["Purg tmux [3]"]))
    assert c["sha256"] != a["sha256"]  # a different version is a different decision


def test_globs_and_foreign_architecture():
    spec = {"keep": [], "candidates": {"leftovers": ["python2.7*"]}}
    out = plan_mod.plan(spec, pkgs("python2.7-minimal:armhf", "python3"), set(),
                        sim(["Purg python2.7-minimal:armhf [2.7]"]))
    assert out["refusals"] == []
    assert out["decision"]["purge"][0]["package"] == "python2.7-minimal:armhf"


def test_parse_simulation():
    taken, installs = plan_mod.parse_simulation(
        "Reading...\nPurg a [1]\nRemv b:amd64 [2]\nInst c (3)\nConf c (3)\n")
    assert taken == {"a", "b"} and installs == {"c"}
