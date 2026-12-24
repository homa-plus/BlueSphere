#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Which lanes of the train check (scripts/train-check.sh) still have to run for this commit.

A push to dev starts .github/workflows/ci.yml and the train check at the same moment, on the
same commit. A lane whose jobs all passed on GitHub for exactly this commit has been checked:
running it again only costs time. This waits for the push run of HEAD and prints the lanes that
are left, separated by spaces (nothing when GitHub passed them all); what it saw goes to stderr.

Only success counts. A job that failed, was cancelled, skipped or never appeared leaves its lane
to the train check, a job this file does not know leaves every lane, and so do a checkout with
changes, a commit without a push run and a GitHub that cannot be reached or takes too long.

Usage: scripts/ci-verdict.py [<commit>]
GH_TOKEN, GITHUB_TOKEN or a logged-in gh raise GitHub's request limit; none is needed."""
import json
import os
import shutil
import subprocess
import sys
import time
import urllib.error
import urllib.request

API = "https://api.github.com/repos/hthoene/soulshale"
LANES = ("tests", "lint", "port", "size")
# The jobs of ci.yml by the start of their name, with the lanes that check the same.
JOBS = {
    "Changed paths": LANES,
    "Format": ("lint",),
    "Clippy": ("lint",),
    "Dependencies": ("lint",),
    "Doc tests and codegen": ("lint", "tests"),
    "Tests (all other crates": ("tests",),
    "Tests (game and world": ("tests",),
    "Tests (parity scenarios": ("tests",),
    "Tests (world generation": ("tests",),
    "Portability": ("port",),
    "Binary size": ("size",),
}
# Jobs that no lane repeats: artifacts for the test servers and the cache's housekeeping.
NO_LANE = ("Replay kit", "Development builds", "Development binaries", "Cache cleanup")
APPEAR = 60  # seconds a pushed commit's run may take to show up
LIMIT = 1200  # seconds the run may take


def say(text):
    print(f"ci-verdict: {text}", file=sys.stderr, flush=True)


def lanes_left(jobs):
    """(lanes to run here, whether a job they depend on is still open) for a run's jobs."""
    left, seen, is_open = set(), set(), False
    for job in jobs:
        name = job["name"]
        if name.startswith(NO_LANE):
            continue
        known = next((start for start in JOBS if name.startswith(start)), None)
        seen.add(known)
        if job["status"] != "completed":
            is_open = True
        if job["conclusion"] != "success":
            left.update(JOBS.get(known, LANES))
    for start in JOBS.keys() - seen:
        is_open = True
        left.update(JOBS[start])
    return [lane for lane in LANES if lane in left], is_open


def token():
    found = os.environ.get("GH_TOKEN") or os.environ.get("GITHUB_TOKEN")
    if not found and shutil.which("gh"):
        found = subprocess.run(["gh", "auth", "token"], capture_output=True, text=True, check=False).stdout.strip()
    return found


def git(*args):
    return subprocess.run(["git", *args], capture_output=True, text=True, check=True).stdout.strip()


def main():
    if git("status", "--porcelain", "--untracked-files=no"):
        say("the checkout has changes, every lane runs here")
        return LANES
    sha = git("rev-parse", (sys.argv[1] if len(sys.argv) > 1 else "HEAD") + "^{commit}")
    key = token()

    def get(path):
        headers = {"Accept": "application/vnd.github+json", "User-Agent": "ci-verdict"}
        if key:
            headers["Authorization"] = f"Bearer {key}"
        with urllib.request.urlopen(urllib.request.Request(f"{API}/{path}", headers=headers), timeout=20) as answer:
            return json.load(answer)

    start, errors, run, told = time.monotonic(), 0, None, None
    left = list(LANES)
    while True:
        waited = time.monotonic() - start
        try:
            if run is None:
                runs = get(f"actions/workflows/ci.yml/runs?event=push&head_sha={sha}")["workflow_runs"]
                run = next((r for r in runs if r["head_sha"] == sha), None)
                if run:
                    say(f"GitHub checks {sha[:9]}: {run['html_url']}")
                elif told is None:
                    get(f"commits/{sha}")  # an error for a commit that was never pushed
                    told = ""
            if run:
                # The state of the run first: a run that ended before its jobs were read is whole.
                ended = get(f"actions/runs/{run['id']}")["status"] == "completed"
                jobs = get(f"actions/runs/{run['id']}/jobs?per_page=100")["jobs"]
                left, is_open = lanes_left(jobs)
                if ended or not is_open:
                    for job in jobs:
                        if job["conclusion"] != "success" and not job["name"].startswith(NO_LANE):
                            say(f"{job['name']}: {job['conclusion']} ({job['html_url']})")
                    say(f"done after {waited:.0f} s, left to run here: {' '.join(left) or 'nothing'}")
                    return left
                state = f"{sum(j['status'] == 'completed' for j in jobs)} of {len(jobs)} jobs done"
                if state != told:
                    say(f"{state} ({waited:.0f} s)")
                    told = state
            elif waited > APPEAR:
                say(f"no push run of {sha[:9]} on GitHub, every lane runs here")
                return LANES
            errors = 0
        except (OSError, ValueError, KeyError) as error:
            # An unknown commit or a used-up request limit will not change while waiting.
            errors += 1
            if errors == 5 or isinstance(error, urllib.error.HTTPError) and error.code in (401, 403, 404, 422, 429):
                say(f"GitHub gives no answer ({error}), every lane runs here")
                return LANES
        if waited > LIMIT:
            say(f"GitHub is not done after {waited:.0f} s, left to run here: {' '.join(left)}")
            return left
        # Without a token GitHub answers 60 requests an hour.
        time.sleep(15 if key else 60)


if __name__ == "__main__":
    print(" ".join(main()))
