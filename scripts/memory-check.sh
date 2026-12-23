#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Runs the tests of the crates that hold the plugin ABI's unsafe code under a checker that sees
# what a normal test run does not: reads of freed or foreign memory, wrong lifetimes, leaks.
# Usage: scripts/memory-check.sh [miri|address]...   (default: both; the nightly runs each)
#   miri     The interpreter: every rule of the language's memory model, but no loaded library, so
#            only the unit tests of soulshale-abi, soulshale-plugin and soulshale-plugin-host.
#   address  The address sanitizer: also the tests that load real plugin libraries through the
#            C ABI (the examples and the conformance plugins, built with the sanitizer too).
# Needs the nightly toolchain with the components miri and rust-src.
set -euo pipefail
cd "$(dirname "$0")/.."
export RUSTUP_TOOLCHAIN="${MEMORY_CHECK_TOOLCHAIN:-nightly}"
target_dir="${CARGO_TARGET_DIR:-$PWD/target}/memory-check"

miri() {
  # Tests of generated text and tables (the C header, the layout snapshots) hold no unsafe code
  # and take the interpreter many minutes; the normal test run has them.
  local slow=(--skip cheader:: --skip conformance:: --skip layout:: --skip meta::)
  CARGO_TARGET_DIR="$target_dir/miri" MIRIFLAGS="-Zmiri-disable-isolation" \
    cargo miri test --no-fail-fast --lib -p soulshale-abi -p soulshale-plugin -p soulshale-plugin-host -- "${slow[@]}"
}

address() {
  # A named target keeps the sanitizer out of build scripts and macros. The tests that build
  # plugins start cargo themselves and take the target and the flags from the environment.
  local triple
  triple="$(rustc -vV | sed -n 's/^host: //p')"
  CARGO_TARGET_DIR="$target_dir/address" CARGO_BUILD_TARGET="$triple" RUSTFLAGS="-Zsanitizer=address -Clink-arg=-rdynamic" \
    cargo test --no-fail-fast -p soulshale-abi -p soulshale-plugin -p soulshale-plugin-host
}

for check in "${@:-miri address}"; do
  for name in $check; do
    case $name in
      miri | address) echo "== $name"; "$name" ;;
      *) echo "usage: scripts/memory-check.sh [miri|address]..." >&2; exit 2 ;;
    esac
  done
done
