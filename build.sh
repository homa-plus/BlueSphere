#!/usr/bin/env sh
set -eu

# Build all BlueSphere command-line tools into one directory.
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
OUT="$ROOT/bin"

if ! command -v go >/dev/null 2>&1; then
    echo "[ERROR] Go was not found in PATH." >&2
    exit 1
fi

mkdir -p "$OUT"

build_one() {
    name=$1
    module=$2

    echo "Building $name..."
    (
        cd "$ROOT/$module"
        go build -trimpath -o "$OUT/$name" .
    )
}

build_one buildtool "Blue.Buildtool/buildtool"
build_one inject "Blue.Buildtool/tools/inject"
build_one packdir "Blue.Buildtool/tools/packdir"

echo
echo "Build completed successfully."
echo "Output: $OUT"
ls -lh "$OUT"
