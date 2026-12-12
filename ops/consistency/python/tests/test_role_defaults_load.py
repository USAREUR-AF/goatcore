#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
#
# test_role_defaults_load.py: every role's defaults/main.yml loads with the
# plain YAML loader that resolve.role_defaults() uses. generate-pins.py and the
# intent renderer read every role's defaults through it, so one value tagged
# `!unsafe` there stops pin rendering for every declared goatnet. Such a value
# belongs in the role's vars/main.yml.
#
# Runs under pytest (CI) and as a plain script (exit 0 = all pass).

import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.normpath(os.path.join(HERE, "..")))

from goat_consistency import resolve  # noqa: E402


def test_every_role_default_loads():
    defaults = resolve.role_defaults()
    assert defaults, "no role defaults were read"


def test_the_cutover_env_format_is_not_a_role_default():
    assert "rustfs_cutover_env_format" not in resolve.role_defaults()


if __name__ == "__main__":
    test_every_role_default_loads()
    test_the_cutover_env_format_is_not_a_role_default()
    print("ok: every role's defaults/main.yml loads")
