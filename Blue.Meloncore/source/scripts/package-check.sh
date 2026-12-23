#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Packages every crate that may be published (no `publish = false`) the way `cargo publish`
# does, without building: each must resolve against crates.io plus the other packaged crates
# of this workspace. Fails when a publishable crate depends, even optionally, on a crate that
# is never published. A few seconds; needs the crates.io index.
set -euo pipefail
cd "$(dirname "$0")/.."
mapfile -t crates < <(cargo metadata --no-deps --format-version 1 --locked |
    python3 -c 'import json, sys
for p in json.load(sys.stdin)["packages"]:
    if p["publish"] is None:
        print(p["name"])')
args=()
for c in "${crates[@]}"; do args+=(-p "$c"); done
echo "publishable: ${crates[*]}"
cargo package --no-verify --locked --allow-dirty --quiet "${args[@]}"
