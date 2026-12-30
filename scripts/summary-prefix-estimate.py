#!/usr/bin/env python3
import bisect
import json
import os
import sys
from pathlib import Path


def transcripts(paths):
    out = []
    for raw in paths:
        p = Path(raw).expanduser()
        if p.is_dir():
            out.extend(sorted(p.rglob("transcript.jsonl")))
        elif p.is_file():
            out.append(p)
    return out


def report(path):
    frames = {}
    requests = []
    gateway = None
    with path.open() as fh:
        for line in fh:
            try:
                entry = json.loads(line)
            except json.JSONDecodeError:
                continue
            if entry.get("type") != "custom":
                continue
            kind = entry.get("customType")
            data = entry.get("data") or {}
            if kind == "sandbar.settings" and data.get("sha256") and data.get("frame"):
                frames[data["sha256"]] = data["frame"]
            elif kind == "sandbar.request":
                requests.append(data)
            elif kind == "sandbar.usage" and data.get("usage"):
                gateway = data["usage"]

    def totals(rows):
        prompt = sum(u.get("input", 0) + u.get("cacheRead", 0) + u.get("cacheWrite", 0) for u in rows)
        cached = sum(u.get("cacheRead", 0) for u in rows)
        return prompt, cached

    with_usage = [r for r in requests if r.get("usage")]
    summaries = [r for r in with_usage if r.get("kind") == "summary"]
    turns = [r for r in with_usage if r.get("kind") == "turn"]
    s_prompt, s_cached = totals([r["usage"] for r in summaries])
    t_prompt, t_cached = totals([r["usage"] for r in turns])
    cached_after = 0
    header_estimates = []
    turns_by_pos = sorted(with_usage, key=lambda r: r.get("position", 0))
    turn_sys_list = [len((frames.get(r.get("settings"), {}).get("system") or "")) for r in turns_by_pos if r.get("kind") == "turn"]
    positions = sorted(r.get("position", 0) for r in turns_by_pos if r.get("kind") == "turn")
    for r in summaries:
        idx = bisect.bisect_left(positions, r.get("position", 0)) - 1
        sys_chars = turn_sys_list[idx] if idx >= 0 else max(turn_sys_list, default=0)
        header_tokens = (sys_chars // 4 // 128) * 128
        header_estimates.append(header_tokens)
        cached_after += min(s_prompt_of(r), header_tokens)
    all_prompt = s_prompt + t_prompt
    all_cached = s_cached + t_cached
    name = str(path.parent)
    print(f"transcript: {path}")
    print(f"  summary calls: {len(summaries)} (turn calls: {len(turns)})")
    print(f"  summary prompt tokens: {s_prompt}, cacheRead before: {s_cached}")
    if all_prompt:
        print(f"  session prompt tokens: {all_prompt}, cacheRead before: {all_cached} ({100 * all_cached / all_prompt:.2f}%)")
    print(f"  summary system-prompt header estimate (chars/4, 128-block floor): min {min(header_estimates) if header_estimates else 0}, max {max(header_estimates) if header_estimates else 0}")
    print(f"  summary cacheRead after prefix shape: {cached_after} (shared session system prompt, tools omitted)")
    if all_prompt:
        after = all_cached + cached_after - s_cached
        print(f"  session cacheRead after: {after} ({100 * after / all_prompt:.2f}%)")
    if gateway:
        u = gateway
        print(f"  last sandbar.usage snapshot: prompt_tokens={u.get('prompt_tokens')} cache_read_tokens={u.get('cache_read_tokens')}")


def s_prompt_of(r):
    u = r["usage"]
    return u.get("input", 0) + u.get("cacheRead", 0) + u.get("cacheWrite", 0)


def main():
    paths = sys.argv[1:] or [os.path.expanduser("~/Library/Application Support/sandbar/sessions")]
    files = transcripts(paths)
    for f in files:
        report(f)
    if not files:
        print("no transcript.jsonl files found", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
