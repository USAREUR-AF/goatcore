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

# Packages not checked here yet, each with the pull request that formats it.
# Remove a name once that pull request has merged.
#   goat-relay-protocol: #3083
#   goat-relay: #3084
#   goat-consistency-console: #3085
#   goat-consistency-health: #3086
#   goat-consistency: #3087
#   relay-auth-probe: #3088
#   tls-handshake-bench: #3090
SKIP=" goat-relay-protocol goat-relay goat-consistency-console goat-consistency-health goat-consistency relay-auth-probe tls-handshake-bench "

bad=0
checked=0
for manifest in $(git ls-files '*Cargo.toml' | grep -v '^vendor/'); do
  name=$(sed -n '/^\[package\]/,/^\[/s/^name *= *"\([^"]*\)".*/\1/p' "$manifest" | head -n 1)
  [ -n "$name" ] || continue
  case "$SKIP" in *" $name "*) continue ;; esac
  dir=$(dirname "$manifest")
  checked=$((checked + 1))
  if ! (cd "$dir" && cargo fmt --check -p "$name" >/dev/null 2>&1); then
    echo "::error file=$manifest::$name is not formatted: (cd $dir && cargo +1.100.0 fmt -p $name)"
    bad=$((bad + 1))
  fi
done

if [ "$bad" -ne 0 ]; then
  echo "check-rust-fmt: $bad of $checked packages are not formatted"
  exit 1
fi
echo "check-rust-fmt: ok, $checked packages formatted"
