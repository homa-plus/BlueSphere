#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Lints of the build and CI configuration and of the scripts, the mistakes no compile and no
local test shows.

Usage: scripts/ci-lint.py [--since <rev>]

1. actionlint over .github/workflows (expressions, job references, runner labels and, with
   shellcheck, the shell of every `run:`; exceptions in .github/actionlint.yaml).
2. `rustup toolchain install` with `--component`/`-c` but no toolchain name, in the workflows
   and the shell scripts: rustup then installs the toolchain of rust-toolchain.toml and silently
   ignores the components (`rustup component add <c>` installs them).
3. Keys Cargo ignores in a Cargo.toml (an unknown top-level table, an unknown key in a [lib],
   [[bin]], [[test]], [[bench]] or [[example]] table): a merge can move a dependency line into
   the table above it, Cargo only warns, and the crate no longer builds where it uses it.
4. The cache key of the Vanilla data (`vanilla-data-v2-`) in the workflows: one key everywhere,
   hashing every input of the datagen cache entries (crates/soulshale-datagen/src/cache.rs and
   its PIPELINE files). A missing input lets the key hit while the entries in it are stale:
   every job would then extract the data itself.
5. The scripts: ruff over the Python files (rules in ruff.toml), oxlint over the JavaScript files
   (rules in .oxlintrc.json) and shellcheck over the shell scripts, from its level `warning` on.
   With `--since <rev>`, only what the change can affect: ruff and oxlint when it touches a file
   of their language or their rules, shellcheck over the scripts it touches.

The linters are pinned releases, downloaded once and checked against their SHA-256, into
~/.cache/soulshale/tools. Raising one: its version and SHA-256 in TOOLS.

Exit status 0 when clean, 1 on findings, 75 when a linter cannot be fetched (an infrastructure
failure, not a check failure).
"""

import concurrent.futures
import hashlib
import io
import os
import re
import shlex
import subprocess
import sys
import tarfile
import tomllib
import urllib.request
from pathlib import Path
from typing import NamedTuple



class Tool(NamedTuple):
    """A pinned release: a .tar.gz with the program `member`."""
    version: str
    sha256: str
    url: str
    member: str


GITHUB = "https://github.com"
TOOLS = {
    "actionlint": Tool(
        "1.7.12", "8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8",
        GITHUB + "/rhysd/actionlint/releases/download/v{0}/actionlint_{0}_linux_amd64.tar.gz",
        "actionlint"),
    "shellcheck": Tool(
        "0.12.0", "11b3672390576d2dc9d7172d52d51a90f917100b07e0f840a1a96bcc6bc9294e",
        GITHUB + "/koalaman/shellcheck/releases/download/v{0}/"
        "shellcheck-v{0}.linux.x86_64.tar.gz",
        "shellcheck-v{0}/shellcheck"),
    "ruff": Tool(
        "0.17.8", "fdd7fac9ac7658db5c045c6683438e08e3f524f9bad68ed7e898b96e3915b96e",
        GITHUB + "/astral-sh/ruff/releases/download/{0}/ruff-x86_64-unknown-linux-musl.tar.gz",
        "ruff-x86_64-unknown-linux-musl/ruff"),
    "oxlint": Tool(
        "1.99.0", "420cbad7bd54dd4842565ea9987ca87a8c990f5215d91cf69678d54aaafa730c",
        GITHUB + "/oxc-project/oxc/releases/download/oxlint_v{0}/"
        "oxlint-x86_64-unknown-linux-musl.tar.gz",
        "oxlint-x86_64-unknown-linux-musl"),
}

# The linters of the scripts: the files they read, their rules and their arguments. shellcheck
# reads each file on its own and one after the other: a call per file, several at a time.
SCRIPTS = {
    "ruff": (("*.py",), "ruff.toml", ("check", "--no-cache", "--quiet", "--output-format=concise")),
    "oxlint": (("*.js", "*.mjs"), ".oxlintrc.json", ("--quiet", "--format=unix")),
    "shellcheck": (("*.sh",), None, ("--severity=warning", "--format=gcc")),
}

TOP_LEVEL = {
    "cargo-features", "package", "lib", "bin", "example", "test", "bench", "dependencies",
    "dev-dependencies", "build-dependencies", "target", "features", "lints", "badges",
    "workspace", "patch", "replace", "profile",
}
TARGET_KEYS = {
    "name", "path", "test", "doctest", "bench", "doc", "harness", "edition", "crate-type",
    "required-features", "proc-macro", "doc-scrape-examples",
}

ROOT = Path(__file__).resolve().parent.parent


def tracked(*patterns):
    out = subprocess.run(["git", "ls-files", "-z", "--", *patterns], cwd=ROOT,
                         capture_output=True, check=True).stdout
    return [ROOT / p for p in out.decode().split("\0") if p]


def fetch(name):
    """The pinned program `name`, downloaded on first use; None when it cannot be fetched."""
    tool = TOOLS[name]
    cache = Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache") / "soulshale/tools"
    binary = cache / f"{name}-{tool.version}"
    if binary.is_file():
        return binary
    try:
        with urllib.request.urlopen(tool.url.format(tool.version), timeout=60) as response:
            data = response.read()
    except OSError as err:
        print(f"ci-lint: cannot download {name} {tool.version}: {err}", file=sys.stderr)
        return None
    if hashlib.sha256(data).hexdigest() != tool.sha256:
        print(f"ci-lint: the download of {name} {tool.version} does not match its SHA-256",
              file=sys.stderr)
        return None
    with tarfile.open(fileobj=io.BytesIO(data)) as tar:
        content = tar.extractfile(tool.member.format(tool.version)).read()
    cache.mkdir(parents=True, exist_ok=True)
    tmp = cache / f".{name}-{tool.version}.{os.getpid()}"
    tmp.write_bytes(content)
    tmp.chmod(0o755)
    tmp.replace(binary)
    return binary


def changed_since(rev):
    """The files that differ from `rev`, new ones included; None when git cannot tell."""
    files = set()
    for command in (["diff", "--name-only", "-z", rev, "--"],
                    ["ls-files", "--others", "--exclude-standard", "-z"]):
        out = subprocess.run(["git", *command], cwd=ROOT, capture_output=True, check=False)
        if out.returncode != 0:
            return None
        files.update(out.stdout.decode().split("\0"))
    return files


def script_commands(changed):
    """The linter calls for the scripts, as (linter, arguments); with `changed`, only those these
    files can affect (all when this file is one of them)."""
    if changed is not None and "scripts/ci-lint.py" in changed:
        changed = None
    commands = []
    for name, (patterns, rules, args) in SCRIPTS.items():
        files = [str(p.relative_to(ROOT)) for p in tracked(*patterns) if p.is_file()]
        groups = [[f] for f in files] if name == "shellcheck" else [files]
        commands += [(name, [*args, *group]) for group in groups
                     if group and (changed is None or changed & {rules, *group})]
    return commands


def rustup_installs(path):
    """Findings for `rustup toolchain install` with components but no toolchain name."""
    findings = []
    for number, line in enumerate(path.read_text(errors="replace").splitlines(), 1):
        for command in re.split(r"&&|\|\||[;|]", line):
            match = re.search(r"\brustup\s+toolchain\s+install\b(.*)", command)
            if not match:
                continue
            try:
                words = shlex.split(match.group(1), comments=True)
            except ValueError:
                words = match.group(1).split()
            names, components, i = [], False, 0
            while i < len(words):
                word = words[i]
                if word in ("-c", "--component", "-t", "--target", "--profile"):
                    components |= word in ("-c", "--component")
                    i += 2
                    continue
                if word.startswith("--component=") or (word.startswith("-c") and len(word) > 2):
                    components = True
                elif not word.startswith("-") and not word.startswith(">"):
                    names.append(word)
                i += 1
            if components and not names:
                findings.append(
                    f"{path.relative_to(ROOT)}:{number}: `rustup toolchain install` without a "
                    "toolchain name ignores --component (it installs rust-toolchain.toml's "
                    "components only): add the component with `rustup component add <name>`")
    return findings


def manifest_keys(path):
    """Findings for keys Cargo ignores in a Cargo.toml."""
    rel = path.relative_to(ROOT)
    try:
        manifest = tomllib.loads(path.read_text())
    except tomllib.TOMLDecodeError as err:
        return [f"{rel}: not valid TOML: {err}"]
    findings = [f"{rel}: unknown top-level key `{key}` (Cargo ignores it)"
                for key in manifest if key not in TOP_LEVEL]
    for kind in ("lib", "bin", "example", "test", "bench"):
        tables = manifest.get(kind, [])
        for table in [tables] if isinstance(tables, dict) else tables:
            if not isinstance(table, dict):
                continue
            label = f"[{kind}]" if kind == "lib" else f"[[{kind}]] {table.get('name', '?')}"
            findings += [
                f"{rel}: {label}: unknown key `{key}` (Cargo ignores it; a dependency line "
                "belongs under [dependencies] or [dev-dependencies])"
                for key in table if key not in TARGET_KEYS and key.replace("_", "-") not in TARGET_KEYS
            ]
    return findings


def vanilla_data_keys():
    """Findings for `vanilla-data-v2-` keys that differ or miss an input of the cache entries."""
    cache = ROOT / "crates/soulshale-datagen/src/cache.rs"
    source = cache.read_text()
    pipeline = re.search(r"const PIPELINE: &\[&str\] = &\[(.*?)\];", source, re.S)
    if not pipeline:
        return [f"{cache.relative_to(ROOT)}: no PIPELINE list found"]
    inputs = [cache.relative_to(ROOT).as_posix()] + [
        (cache.parent / name).relative_to(ROOT).as_posix()
        for name in re.findall(r'include_str!\("([^"]+)"\)', pipeline.group(1))]
    findings, keys = [], set()
    for path in tracked(".github/workflows/*.yml"):
        for number, line in enumerate(path.read_text().splitlines(), 1):
            match = re.search(r"\bkey: (vanilla-data-v2-\$\{\{.*\}\})", line)
            if not match:
                continue
            keys.add(match.group(1))
            findings += [f"{path.relative_to(ROOT)}:{number}: the vanilla-data key does not hash "
                         f"{name} (an input of the datagen cache entries)"
                         for name in inputs if f"'{name}'" not in match.group(1)]
    if len(keys) > 1:
        findings.append("the vanilla-data-v2 keys of the workflows differ: " + " | ".join(sorted(keys)))
    return findings


def main():
    changed = None
    if len(sys.argv) == 3 and sys.argv[1] == "--since":
        changed = changed_since(sys.argv[2])
    elif len(sys.argv) != 1:
        sys.exit("usage: scripts/ci-lint.py [--since <rev>]")

    findings = vanilla_data_keys()
    for path in tracked(".github/workflows/*.yml", "*.sh", "*Dockerfile*"):
        findings += rustup_installs(path)
    for path in tracked("Cargo.toml", "*/Cargo.toml"):
        findings += manifest_keys(path)
    for finding in findings:
        print(f"ci-lint: {finding}")
    failed = bool(findings)

    commands = script_commands(changed)
    needed = {"actionlint", "shellcheck", *(name for name, _ in commands)}
    with concurrent.futures.ThreadPoolExecutor(max_workers=min(8, os.cpu_count() or 1)) as pool:
        tools = dict(zip(needed, pool.map(fetch, needed), strict=True))
        missing = sorted(name for name, path in tools.items() if path is None)
        if tools["actionlint"] and tools["shellcheck"]:
            commands.insert(0, ("actionlint", ["-no-color", "-shellcheck", str(tools["shellcheck"])]))
        runs = pool.map(
            lambda command: subprocess.run([str(tools[command[0]]), *command[1]], cwd=ROOT,
                                           stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                           check=False),
            [command for command in commands if tools[command[0]]])
        for run in runs:
            if run.returncode != 0:
                failed = True
                print(run.stdout.decode(errors="replace").rstrip())
                print(f"ci-lint: {Path(run.args[0]).name} found the problems above")
    if missing:
        print(f"!! INFRASTRUCTURE FAILURE, not a check failure: could not fetch {', '.join(missing)}")
        return 1 if failed else 75
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
