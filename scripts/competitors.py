#!/usr/bin/env python3
"""Report what changed in comparable projects since the last snapshot.

usage: competitors.py SNAPSHOT.json    (needs an authenticated `gh`)

Prints stars, new releases and new README/changelog lines about our topics, then
updates the snapshot. AGPL projects: public docs only, never their source.
"""
import base64
import json
import pathlib
import re
import subprocess
import sys

REPOS = [
    "LewisOrton/tailremote",
    "rustdesk/rustdesk",
    "barry-ran/QuickDesk",
    "walidboulanouar/freefall",
    "saadkamal/opensky",
    "lymvista/DeskDive",
    "Aglit-AI/aglit",
    "goat-si/goat",
    "honestTai/hsocial",
    "toolsmith-dev/helix",
]
TOPICS = re.compile(
    r"\b(remote|phone|mobile|ios|android|browser|webrtc|approv\w*|confirm\w*|"
    r"takeover|take over|mcp|hook|audit|passkey|webauthn|latency)\b", re.I)


def api(path):
    done = subprocess.run(["gh", "api", path], capture_output=True, text=True, timeout=30)
    if done.returncode:
        if "404" in done.stderr:
            return None
        raise RuntimeError(done.stderr.strip())
    return json.loads(done.stdout)


def topic_lines(repo):
    found = set()
    for path in ("readme", "contents/CHANGELOG.md", "contents/ROADMAP.md"):
        file = api(f"repos/{repo}/{path}")
        if file and file.get("content"):
            text = base64.b64decode(file["content"]).decode(errors="replace")
            found |= {line.strip()[:300] for line in text.splitlines() if TOPICS.search(line)}
    return found


def snapshot(repo):
    info = api(f"repos/{repo}")
    if info is None:
        raise RuntimeError("repository not found")
    releases = api(f"repos/{repo}/releases?per_page=15") or []
    return {"stars": info["stargazers_count"],
            "releases": {r["tag_name"]: (r["body"] or "")[:1500] for r in releases},
            "lines": sorted(topic_lines(repo))}


def changes(old, new):
    out = [f"stars {old['stars']} -> {new['stars']} ({new['stars'] - old['stars']:+})"]
    for tag, body in new["releases"].items():
        if tag not in old["releases"]:
            out.append(f"NEW RELEASE {tag}\n{body}")
    out += [f"+ {line}" for line in new["lines"] if line not in old["lines"]][:40]
    return out


def main(path):
    store = pathlib.Path(path)
    saved = json.loads(store.read_text()) if store.exists() else {}
    failed = False
    for repo in REPOS:
        print(f"\n## {repo}")
        try:
            new = snapshot(repo)
        except (RuntimeError, subprocess.TimeoutExpired) as error:
            failed = True
            print(f"FAILED, old snapshot kept: {error}")
            continue
        print("\n".join(changes(saved[repo], new)) if repo in saved else f"baseline: {new['stars']} stars")
        saved[repo] = new
    store.write_text(json.dumps(saved, indent=1, ensure_ascii=False))
    return failed


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    sys.exit(main(sys.argv[1]))
