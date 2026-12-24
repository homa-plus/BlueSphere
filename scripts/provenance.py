#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Provenance check: no foreign code in this repository (#534).

  provenance.py headers [--root DIR]
      Cheap scan of the tracked files (CI and quick check): foreign copyright lines, licence
      texts, SPDX identifiers outside the allowed licences of a path, @author tags, links to
      source files of other projects, decompiler artefacts and obfuscated Minecraft names, and
      files that must never be committed (class files, jars, Minecraft assets).

  provenance.py clones [--root DIR] [--cache DIR] [--ref NAME=DIR]... [--report FILE] [--all]
                       [--changed [BASE]]
      Token-based clone detection against shallow checkouts of related projects (nightly, and
      before a release):
      comments are dropped, identifiers are compared case- and underscore-insensitively (so a
      Java name ported to snake_case still matches), and every common token run of at least
      `min_tokens` tokens with enough distinct tokens is reported. A reference with a
      `minecraft` pin is Mojang's server code of that version, decompiled into the cache (needs
      Java; never committed or published). The fingerprints of the references stay in the cache,
      so only a reference that changed is read again.
      With --changed only the files changed since BASE (default: the merge base with origin/dev,
      else origin/main) are read, and only runs that touch a changed line count: seconds, before
      a change lands. It updates references older than a week, and it checks nothing on a machine
      without the cache, which the first run without --changed makes. PROVENANCE_FETCH=1 is for a
      machine that must not check less than others: the cache is made here too, and a reference
      that cannot be obtained ends the check with exit status 75.

Both read the policy `provenance.toml` of the scanned repository: allowed licences per path,
generated files, the reference projects and the accepted findings, each with its reason. A
finding that no entry accepts fails the check. Python 3.11+, standard library only; the copy in
the other Soulshale repository is kept identical.
"""

import argparse
import array
import bisect
import concurrent.futures
import contextlib
import fnmatch
import functools
import hashlib
import inspect
import io
import json
import mmap
import os
import re
import shutil
import subprocess
import sys
import time
import tomllib
import urllib.request
import zipfile
import zlib
from pathlib import Path

POLICY = "provenance.toml"

# --- headers ----------------------------------------------------------------------------------

TEXT_SUFFIXES = {
    ".rs", ".java", ".kt", ".py", ".sh", ".ps1", ".go", ".c", ".h", ".cpp", ".hpp", ".js",
    ".ts", ".toml", ".md", ".yml", ".yaml", ".txt", ".mcfunction", ".gradle", ".properties",
}
CODE_SUFFIXES = {".rs", ".java", ".kt", ".py", ".sh", ".ps1", ".go", ".c", ".h", ".cpp", ".hpp",
                 ".js", ".ts"}
# Never committed: compiled or packed code and Minecraft's own assets (#213).
FORBIDDEN_FILES = ["*.class", "*.jar", "*.ogg", "*/assets/minecraft/*"]
COPYRIGHT = re.compile(r"(?i)\bcopyright\b.*\b(19|20)\d\d\b|\(c\)\s*(19|20)\d\d|©")
SPDX = re.compile(r"SPDX-License-Identifier:\s*([A-Za-z0-9.+-]+(?:\s+(?:OR|AND|WITH)\s+"
                  r"[A-Za-z0-9.+-]+)*)")
LICENCE_TEXTS = [
    "GNU General Public License", "GNU Lesser General Public", "GNU Affero",
    "Permission is hereby granted, free of charge", "Mozilla Public License",
    "Redistribution and use in source and binary forms", "Eclipse Public License",
]
AUTHOR = re.compile(r"@author\b")
CODE_LINK = re.compile(r"https?://(?:github\.com|gitlab\.com|hub\.spigotmc\.org|"
                       r"bitbucket\.org)/[^\s)\"'>]+/(?:blob|tree|raw|browse|src)/[^\s)\"'>]*")
MOJANG = re.compile(r"\b(?:method|field|class|func|comp)_\d{4,}(?:_[a-zA-Z]{1,3}_?)?\b|"
                    r"\$FF: |\$VF: |Decompiled (?:by|with)|<generated>|"
                    r"\b(?:Fernflower|Vineflower|Procyon|JD-GUI)\b|lambda\$\w+\$\d+")


def git_files(root):
    out = subprocess.run(["git", "ls-files", "-z"], cwd=root, check=True, capture_output=True)
    return [f for f in out.stdout.decode().split("\0") if f]


def matches(path, patterns):
    return any(fnmatch.fnmatchcase(path, p) for p in patterns)


class Policy:
    def __init__(self, root):
        with open(root / POLICY, "rb") as f:
            data = tomllib.load(f)
        self.owners = data.get("owners", [])
        self.licences = data.get("licences", {})
        self.generated = data.get("generated", [])
        self.references = data.get("reference", [])
        self.settings = data.get("settings", {})
        self.allow = data.get("allow", [])
        self.clones = data.get("clone", [])
        self.reasons = data.get("reasons", {})
        self.used = set()

    def licences_of(self, path):
        best = max((p for p in self.licences if path.startswith(p)), key=len, default=None)
        return self.licences.get(best, []) if best is not None else []

    def accepted(self, path, rule, text=""):
        for i, a in enumerate(self.allow):
            if a["rule"] in (rule, "*") and fnmatch.fnmatchcase(path, a["path"]) and \
                    a.get("contains", "") in text:
                self.used.add(i)
                return True
        return False


def scan_file(path, text, policy):
    """Yields (rule, line number, line) for each finding in one file."""
    suffix = Path(path).suffix
    code = suffix in CODE_SUFFIXES
    for n, line in enumerate(text.splitlines(), 1):
        ours = any(o in line for o in policy.owners)
        if COPYRIGHT.search(line) and not ours:
            yield "copyright", n, line
        m = SPDX.search(line)
        if m and m.group(1) not in policy.licences_of(path):
            yield "spdx", n, line
        if not ours and any(t.lower() in line.lower() for t in LICENCE_TEXTS):
            yield "licence-text", n, line
        if code and AUTHOR.search(line):
            yield "author", n, line
        if code:
            for url in CODE_LINK.findall(line):
                if not any(url.startswith(o) for o in policy.settings.get("own_urls", [])):
                    yield "code-link", n, line
        if code and MOJANG.search(line):
            yield "mojang", n, line


def headers(root, policy):
    findings = []
    files = git_files(root)
    for path in files:
        if matches(path, FORBIDDEN_FILES):
            findings.append((path, "forbidden-file", 0, ""))
        if Path(path).suffix not in TEXT_SUFFIXES and "." in Path(path).name:
            continue
        try:
            text = (root / path).read_text(encoding="utf-8")
        except (UnicodeDecodeError, FileNotFoundError, IsADirectoryError):
            continue
        for rule, n, line in scan_file(path, text, policy):
            findings.append((path, rule, n, line.strip()))
    open_findings = [f for f in findings if not policy.accepted(f[0], f[1], f[3])]
    for path, rule, n, line in open_findings:
        print(f"{path}:{n}: [{rule}] {line[:160]}")
    stale = [a for i, a in enumerate(policy.allow) if i not in policy.used]
    for a in stale:
        print(f"{POLICY}: entry no longer needed: {a['path']} [{a['rule']}]")
    print(f"provenance headers: {len(files)} files, {len(findings)} findings, "
          f"{len(open_findings)} not accepted, {len(stale)} stale entries")
    if open_findings or stale:
        print(f"A finding is either foreign material to remove or rewrite, or needs an entry with "
              f"its reason in {POLICY} (see CONTRIBUTING.md, Provenance).")
        return 1
    return 0


# --- clones -----------------------------------------------------------------------------------

CLONE_SUFFIXES = {".rs", ".java", ".kt", ".c", ".h", ".cc", ".cpp", ".hpp", ".patch"}
SKIP_DIRS = {".git", "target", "build", "node_modules", ".gradle", "out"}
TOKEN = re.compile(r'//[^\n]*|/\*.*?\*/|r#*"(?:.|\n)*?"#*|"(?:\\.|[^"\\\n])*"|'
                   r"'(?:\\.|[^'\\\n])'|[A-Za-z_][A-Za-z0-9_]*|[0-9][0-9A-Za-z_.]*|\S", re.S)
GENERATED = re.compile(r"@generated|DO NOT EDIT|[Gg]enerated by|automatically generated")
MOD = 2**61 - 1
BASE = 1_000_003


def tokenize(text, patch=False):
    """Normalized tokens and the line of each: comments dropped, identifiers folded."""
    if patch:
        text = "\n".join(line[1:] if line.startswith("+") and not line.startswith("+++") else ""
                         for line in text.splitlines())
    tokens, lines = [], []
    line, last, skip = 1, 0, False
    for m in TOKEN.finditer(text):
        s = m.group()
        if s.startswith("//") or s.startswith("/*"):
            continue
        # Import lists name the same API in every project: they are not compared.
        if skip:
            skip = s != ";"
            continue
        if s in ("import", "package", "use") and \
                (not tokens or tokens[-1] in (";", "{", "}", "]", "pub")):
            if tokens and tokens[-1] == "pub":
                tokens.pop()
                lines.pop()
            skip = True
            continue
        line += text.count("\n", last, m.start())
        last = m.start()
        if s[0].isalpha() or s[0] == "_":
            s = s.replace("_", "").lower()
        tokens.append(s)
        lines.append(line)
    return tokens, lines


def fingerprints(tokens, k, modulo):
    """(hash, position) of every k-gram whose hash is 0 modulo `modulo`."""
    vals = [zlib.crc32(t.encode()) for t in tokens]
    if len(vals) < k:
        return []
    top = pow(BASE, k - 1, MOD)
    h = 0
    for v in vals[:k]:
        h = (h * BASE + v) % MOD
    out = []
    for i in range(len(vals) - k + 1):
        if i:
            h = ((h - vals[i - 1] * top) * BASE + vals[i + k - 1]) % MOD
        if h % modulo == 0:
            out.append((h, i))
    return out


def source_files(root, generated=()):
    for dirpath, dirs, files in os.walk(root):
        dirs[:] = [d for d in dirs if d not in SKIP_DIRS]
        for name in files:
            p = Path(dirpath) / name
            rel = p.relative_to(root).as_posix()
            if p.suffix in CLONE_SUFFIXES and not matches(rel, generated):
                yield rel


def read_tokens(path):
    try:
        text = Path(path).read_text(encoding="utf-8", errors="replace")
    except OSError:
        return [], []
    if GENERATED.search(text[:2000]):
        return [], []
    return tokenize(text, patch=path.endswith(".patch"))


def ref_job(args):
    path, k, modulo = args
    tokens, _ = read_tokens(path)
    return path, fingerprints(tokens, k, modulo)


VINEFLOWER = ("https://repo1.maven.org/maven2/org/vineflower/vineflower/1.11.1/"
              "vineflower-1.11.1.jar",
              "a615d07ddbbcd489369674f40e42df639c32be95410890b38f173d5c1e2ea39c")


def download(url, dest, digest, algo):
    if dest.exists() and hashlib.new(algo, dest.read_bytes()).hexdigest() == digest:
        return
    with urllib.request.urlopen(url, timeout=300) as r:
        data = r.read()
    if hashlib.new(algo, data).hexdigest() != digest:
        raise OSError(f"{url}: checksum mismatch")
    dest.write_bytes(data)


def minecraft_pin(root, pin):
    """The download address and SHA-1 of the pinned server jar."""
    text = (root / pin).read_text()
    if pin.endswith(".toml"):
        meta = tomllib.loads(text)
        return meta["server_jar_url"], meta["server_jar_sha1"]
    line = next(x for x in text.splitlines() if x.strip() and not x.startswith("#"))
    url, sha1 = line.split()[1:3]
    return url, sha1


def minecraft_source(root, pin, cache):
    """Mojang's server code of the pinned version, decompiled into the cache (never committed or
    published): the reference for decompiled Minecraft code in this repository."""
    url, sha1 = minecraft_pin(root, pin)
    dest = cache / f"minecraft-{sha1}"
    src = dest / "src"
    if src.exists():
        return src
    dest.mkdir(parents=True, exist_ok=True)
    shutil.rmtree(dest / "tmp", ignore_errors=True)
    print("decompiling Minecraft's server code ...", flush=True)
    download(url, dest / "server.jar", sha1, "sha1")
    download(VINEFLOWER[0], cache / "vineflower.jar", VINEFLOWER[1], "sha256")
    with zipfile.ZipFile(dest / "server.jar") as bundle:
        inner = next(n for n in bundle.namelist()
                     if n.startswith("META-INF/versions/") and n.endswith(".jar"))
        with zipfile.ZipFile(io.BytesIO(bundle.read(inner))) as jar, \
                zipfile.ZipFile(dest / "code.jar", "w") as out:
            for n in jar.namelist():
                if n.endswith(".class") and n.startswith(("net/minecraft/", "com/mojang/")):
                    out.writestr(n, jar.read(n))
    subprocess.run(["java", "-Xmx4g", "-jar", str(cache / "vineflower.jar"), "-log=WARN",
                    str(dest / "code.jar"), str(dest / "tmp")], check=True)
    (dest / "tmp").rename(src)
    (dest / "code.jar").unlink()
    (dest / "server.jar").unlink()
    return src


def git(root, *args):
    return subprocess.run(["git", "-C", str(root), "-c", "core.quotePath=false", *args], check=True,
                          capture_output=True).stdout.decode("utf-8", "replace")


def update_ref(root, ref, cache):
    """Clones a reference or brings it up to date."""
    dest = cache / ref["name"]
    if "minecraft" in ref:
        try:
            minecraft_source(root, ref["minecraft"], cache)
        except (OSError, subprocess.CalledProcessError, KeyError, StopIteration) as e:
            print(f"warning: {ref['name']} not obtainable ({e}), skipped")
        return
    # A server that stops answering fails instead of blocking the check.
    net = ["git", "-c", "http.lowSpeedLimit=1000", "-c", "http.lowSpeedTime=60"]
    if not dest.exists():
        print(f"cloning {ref['name']} ...", flush=True)
        if subprocess.run([*net, "clone", "-q", "--depth", "1", ref["url"], str(dest)],
                          check=False).returncode:
            print(f"warning: {ref['name']} not obtainable, skipped")
        return
    if subprocess.run([*net, "-C", str(dest), "fetch", "-q", "--depth", "1", "origin",
                       "HEAD"], check=False).returncode:
        print(f"warning: {ref['name']} not updated, its last state is used")
        return
    git(dest, "reset", "-q", "--hard", "FETCH_HEAD")


def ref_state(root, ref, cache):
    """The source folder of a reference and what identifies its content; None when it is missing."""
    if "minecraft" in ref:
        with contextlib.suppress(OSError, KeyError, StopIteration):
            sha1 = minecraft_pin(root, ref["minecraft"])[1]
            src = cache / f"minecraft-{sha1}" / "src"
            return (src, sha1) if src.exists() else None
        return None
    dest = cache / ref["name"]
    return (dest, git(dest, "rev-parse", "HEAD").strip()) if (dest / ".git").exists() else None


def index_file(cache, name, content, k, modulo):
    """Where the fingerprints of a reference are kept: another content, setting or way to read the
    files is another index."""
    code = "".join(inspect.getsource(f) for f in (tokenize, fingerprints, read_tokens, source_files,
                                                  write_index))
    rules = [content, k, modulo, MOD, BASE, TOKEN.pattern, GENERATED.pattern,
             sorted(CLONE_SUFFIXES), sorted(SKIP_DIRS), code]
    key = hashlib.sha256(json.dumps(rules).encode()).hexdigest()[:24]
    return cache / "index" / f"{name}-{key}"


def write_index(path, src, k, modulo, pool):
    """The fingerprints of a reference, sorted: the number of them and its files (one line of
    JSON, padded to 8 bytes), then their hashes (u64), files (u32) and positions (u32)."""
    files, found = [], []
    names = sorted(source_files(src))
    for name, (_, fps) in zip(names, pool.map(ref_job, [(str(src / n), k, modulo) for n in names],
                                         chunksize=64), strict=True):
        found.extend((h, len(files), i) for h, i in fps)
        files.append(name)
    found.sort()
    head = json.dumps([len(found), files]).encode()
    tmp = path.with_suffix(f".{os.getpid()}")
    with open(tmp, "wb") as f:
        f.write(head + b" " * (7 - len(head) % 8) + b"\n")
        for column, kind in enumerate("QII"):
            array.array(kind, (row[column] for row in found)).tofile(f)
    tmp.rename(path)


class Index:
    def __init__(self, name, src, path):
        self.name, self.src = name, src
        with open(path, "rb") as f:
            size, self.files = json.loads(f.readline())
            start = f.tell()
            data = memoryview(mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ))
        self.hashes = data[start:start + 8 * size].cast("Q")
        self.file = data[start + 8 * size:start + 12 * size].cast("I")
        self.position = data[start + 12 * size:start + 16 * size].cast("I")

    def find(self, h):
        """The places (file, position) with a fingerprint, as a range."""
        first = last = bisect.bisect_left(self.hashes, h)
        while last < len(self.hashes) and self.hashes[last] == h:
            last += 1
        return range(first, last)

    @functools.lru_cache(maxsize=64)  # noqa: B019 (an index lives as long as the process)
    def tokens(self, file):
        return read_tokens(str(self.src / self.files[file]))


@contextlib.contextmanager
def ref_indexes(root, policy, cache, extra, max_age):
    """[(name, source folder, index file)] of the references, updated when their last update is
    older than max_age seconds. Other runs change none of it meanwhile."""
    import fcntl
    k, modulo = policy.settings.get("kgram", 20), policy.settings.get("modulo", 6)
    (cache / "index").mkdir(exist_ok=True)
    updated = False
    with open(cache / "lock", "w") as lock:
        while True:
            fcntl.flock(lock, fcntl.LOCK_SH)
            states = {r["name"]: ref_state(root, r, cache) for r in policy.references}
            stamps = {n: cache / "index" / f"{n}.updated" for n in states}
            refs = [(n, s[0], index_file(cache, n, s[1], k, modulo))
                    for n, s in states.items() if s]
            old = [r for r in policy.references if not updated and (
                not states[r["name"]] or not stamps[r["name"]].exists()
                or time.time() - stamps[r["name"]].stat().st_mtime >= max_age)]
            unread = [r for r in refs if not r[2].exists()]
            if not old and not unread:
                break
            fcntl.flock(lock, fcntl.LOCK_EX)
            for ref in old:
                update_ref(root, ref, cache)
                stamps[ref["name"]].touch()
            updated = True
            if not old:
                with concurrent.futures.ProcessPoolExecutor() as pool:
                    for _, src, path in unread:
                        if not path.exists():
                            write_index(path, src, k, modulo, pool)
        missing = [n for n, s in states.items() if not s]
        if missing and os.environ.get("PROVENANCE_FETCH") == "1":
            print(f"!! provenance clones: NOT CHECKED against {', '.join(missing)}: not obtainable")
            sys.exit(75)
        for _, _, path in refs:
            os.utime(path)
        # Indexes nobody used for a week.
        for path in (cache / "index").iterdir():
            if path.suffix != ".updated" and time.time() - path.stat().st_mtime > 7 * 86400:
                path.unlink(missing_ok=True)
        for e in extra:
            name, _, d = e.partition("=")
            path = cache / "index" / f"{name}-extra-{os.getpid()}"
            with concurrent.futures.ProcessPoolExecutor() as pool:
                write_index(path, Path(d), k, modulo, pool)
            refs.append((name, Path(d), path))
        try:
            yield refs
        finally:
            for _, _, path in refs[len(refs) - len(extra):]:
                path.unlink(missing_ok=True)


def changed_lines(root, policy, base):
    """{file: its changed lines} of the source files changed since `base`, uncommitted changes
    included."""
    for upstream in () if base else ("origin/dev", "origin/main"):
        with contextlib.suppress(subprocess.CalledProcessError):
            base = git(root, "merge-base", "HEAD", upstream).strip()
            break
    if not base:
        sys.exit("provenance clones: no merge base with origin/dev or origin/main, name one: "
                 "--changed BASE")
    changed, path = {}, None
    diff = git(root, "diff", "--no-renames", "--no-ext-diff", "--no-color", "-U0",
               "--src-prefix=a/", "--dst-prefix=b/", base)
    for line in diff.split("\n"):
        if line.startswith("diff --git "):
            path = None
        elif path is None and line.startswith("+++ b/"):
            path = line[6:].rstrip("\t")
            if Path(path).suffix not in CLONE_SUFFIXES or matches(path, policy.generated) or \
                    SKIP_DIRS.intersection(Path(path).parts):
                path = ""
        elif path and (m := re.match(r"@@ -\S+ \+(\d+)(?:,(\d+))? @@", line)):
            first, count = int(m[1]), int(m[2] or 1)
            changed.setdefault(path, set()).update(range(first, first + count))
    return {path: lines for path, lines in changed.items() if lines}


INDEXES = []


def open_indexes(refs):
    INDEXES[:] = [Index(*ref) for ref in refs]


def scan_source(args):
    """The common runs of one file of ours with the references, and its number of lines."""
    root, rel, settings = args
    k = settings.get("kgram", 20)
    modulo = settings.get("modulo", 6)
    min_tokens = settings.get("min_tokens", 50)
    min_distinct = settings.get("min_distinct", 15)
    max_common = settings.get("max_common", 40)
    tokens, lines = read_tokens(str(root / rel))
    if not tokens:
        return [], 0
    text_lines = (root / rel).read_text(encoding="utf-8", errors="replace").splitlines()
    hits, covered = [], 0
    for h, i in fingerprints(tokens, k, modulo):
        if i < covered:
            continue
        places = [(index, index.find(h)) for index in INDEXES]
        # Very common ones are boilerplate.
        if sum(len(found) for _, found in places) > max_common:
            continue
        best = None
        for index, n in ((index, n) for index, found in places for n in found):
            fid, j = index.file[n], index.position[n]
            rt, _ = index.tokens(fid)
            a, b = i, j
            while a > 0 and b > 0 and tokens[a - 1] == rt[b - 1]:
                a, b = a - 1, b - 1
            e, f = i, j
            while e < len(tokens) and f < len(rt) and tokens[e] == rt[f]:
                e, f = e + 1, f + 1
            if best is None or e - a > best[1] - best[0]:
                best = (a, e, index, fid, b, f)
        if best is None:
            continue
        a, e, index, fid, b, f = best
        covered = e
        if e - a < min_tokens or len(set(tokens[a:e])) < min_distinct:
            continue
        _, rlines = index.tokens(fid)
        region = [t.strip() for t in text_lines[lines[a] - 1:lines[e - 1]]]
        hits.append((rel, lines[a], lines[e - 1], index.name, index.files[fid], rlines[b],
                     rlines[f - 1], e - a, region))
    return hits, lines[-1]


def clones(root, policy, cache, extra, report, show_all, changed=None):
    min_tokens = policy.settings.get("min_tokens", 50)
    if changed is None:
        ours = [rel for rel in source_files(root, policy.generated) if not rel.endswith(".patch")]
    else:
        ours = [rel for rel in changed if not rel.endswith(".patch")]
    with ref_indexes(root, policy, cache, extra, 0 if changed is None else 7 * 86400) as refs:
        jobs = [(root, rel, policy.settings) for rel in sorted(ours)]
        if len(jobs) < 40:
            open_indexes(refs)
            results = [scan_source(job) for job in jobs]
        else:
            with concurrent.futures.ProcessPoolExecutor(initializer=open_indexes,
                                                        initargs=(refs,)) as pool:
                results = list(pool.map(scan_source, jobs, chunksize=8))
    hits = [hit for found, _ in results for hit in found
            if changed is None or not changed[hit[0]].isdisjoint(range(hit[1], hit[2] + 1))]
    scanned_files = sum(1 for _, lines in results if lines)
    scanned_lines = sum(lines for _, lines in results)

    used, rows, new = set(), [], 0
    for rel, l0, l1, src, rrel, r0, r1, n, region in hits:
        ok = False
        for i, c in enumerate(policy.clones):
            if c["path"] == rel and c["source"] == src and \
                    any(c["anchor"] in line for line in region):
                used.add(i)
                ok = True
        new += not ok
        if show_all or not ok:
            anchor = max(region, key=len)[:100].replace("|", "\\|")
            rows.append(f"| {rel} | {l0}-{l1} | {src} | {rrel} | {r0}-{r1} | {n} | "
                        f"{'yes' if ok else 'no'} | `{anchor}` |")
    text = "| file | lines | source | source file | lines | tokens | accepted | anchor |\n" \
        "|---|---|---|---|---|---|---|---|\n" + "\n".join(rows) + "\n"
    if report:
        Path(report).write_text(text)
    elif rows:
        print(text)
    for i, c in enumerate(policy.clones):
        if i not in used and changed is None:
            print(f"note: accepted clone no longer found: {c['path']} ({c['source']})")
    per_source = {}
    for h in hits:
        per_source[h[3]] = per_source.get(h[3], 0) + 1
    print(f"provenance clones: {scanned_files} files ({scanned_lines} lines) against "
          f"{len(refs)} projects: {len(hits)} common runs of >= {min_tokens} tokens "
          f"{dict(sorted(per_source.items()))}, {new} not accepted")
    if new:
        print(f"Inspect each new run: a copy is rewritten; a similarity that cannot be avoided "
              f"(Vanilla data or algorithm, protocol, API) gets a [[clone]] entry with its "
              f"reason in {POLICY} (see CONTRIBUTING.md, Provenance).")
    return 1 if new else 0


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("mode", choices=["headers", "clones"])
    p.add_argument("--root", type=Path, default=Path(__file__).resolve().parent.parent)
    p.add_argument("--cache", type=Path,
                   default=Path(os.environ.get("XDG_CACHE_HOME", Path.home() / ".cache"))
                   / "soulshale" / "provenance")
    p.add_argument("--ref", action="append", default=[], help="extra reference NAME=DIR")
    p.add_argument("--report", help="write the clone table (Markdown) to this file")
    p.add_argument("--all", action="store_true", help="also list accepted clones")
    p.add_argument("--changed", nargs="?", const="", metavar="BASE",
                   help="clones: only what changed since BASE")
    args = p.parse_args()
    root = args.root.resolve()
    policy = Policy(root)
    if args.mode == "headers":
        return headers(root, policy)
    changed = None
    if args.changed is not None:
        changed = changed_lines(root, policy, args.changed)
        if not changed:
            print("provenance clones: no source file changed")
            return 0
        if not args.cache.exists() and os.environ.get("PROVENANCE_FETCH") != "1":
            print(f"provenance clones: NOT CHECKED, no reference sources in {args.cache} "
                  "(`scripts/provenance.py clones` downloads them)")
            return 0
    args.cache.mkdir(parents=True, exist_ok=True, mode=0o700)
    return clones(root, policy, args.cache, args.ref, args.report, args.all, changed)


if __name__ == "__main__":
    sys.exit(main())
