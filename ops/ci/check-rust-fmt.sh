#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# check-rust-fmt.sh: every Rust package in the repository is formatted with
# rustfmt at the pinned toolchain (ADR 0707).
#
# It finds every tracked Cargo.toml with a [package] section, outside vendor/
# (upstream code kept as published), and runs `cargo fmt --check -p <name>` in
# that package's directory, so a new crate is covered without editing this
# file. It prints every package that is not formatted and fails if there is
# one. Formatting needs no build: the whole run takes seconds.
#
# Run locally with the pinned toolchain:
#   RUSTUP_TOOLCHAIN=1.100.0 ops/ci/check-rust-fmt.sh
# Fix a package it names:
#   (cd <dir> && cargo +1.100.0 fmt -p <name>)
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"

bad=0
checked=0
for manifest in $(git ls-files '*Cargo.toml' | grep -v '^vendor/'); do
  name=$(sed -n '/^\[package\]/,/^\[/s/^name *= *"\([^"]*\)".*/\1/p' "$manifest" | head -n 1)
  [ -n "$name" ] || continue
  dir=$(dirname "$manifest")
  checked=$((checked + 1))
  # rustfmt writes the diff to stdout; cargo's own errors go to stderr.
  if ! err=$(cd "$dir" && cargo fmt --check -p "$name" 2>&1 >/dev/null); then
    if [ -n "$err" ]; then
      echo "::error file=$manifest::cargo fmt could not check $name"
      printf '%s\n' "$err"
    else
      echo "::error file=$manifest::$name is not formatted: (cd $dir && cargo +1.100.0 fmt -p $name)"
    fi
    bad=$((bad + 1))
  fi
done

if [ "$bad" -ne 0 ]; then
  echo "check-rust-fmt: $bad of $checked packages failed the check"
  exit 1
fi
echo "check-rust-fmt: ok, $checked packages formatted"
