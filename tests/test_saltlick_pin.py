"""The tested saltlick release is written in one place (ops/ci/check-saltlick-pin.py).

ops/release/saltlick.pin names the saltlick release goatcore is tested against. The
gate refuses a second copy of it anywhere in the tree, and a works-with.md that states
another release. This runs the gate and its own cases.
"""
import subprocess
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
GATE = REPO / "ops/ci/check-saltlick-pin.py"


def gate(*args):
    return subprocess.run([sys.executable, str(GATE), *args], capture_output=True, text=True, cwd=REPO)


def test_the_gates_own_cases_hold():
    r = gate("--self-test")
    assert r.returncode == 0, r.stdout + r.stderr


def test_this_tree_holds_one_pin():
    r = gate()
    assert r.returncode == 0, r.stdout + r.stderr


def test_the_harness_reads_the_pin_file():
    engine = (REPO / "ops/federation-e2e/lib/engine.sh").read_text()
    assert "ops/release/saltlick.pin" in engine
    pin = dict(line.split("=", 1) for line in (REPO / "ops/release/saltlick.pin").read_text().splitlines()
               if line and not line.startswith("#"))
    assert sorted(pin) == ["SALTLICK_COMMIT", "SALTLICK_IMAGE", "SALTLICK_TAG"]
