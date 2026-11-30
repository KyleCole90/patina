#!/usr/bin/env python3
"""files#show with module_item_id: student a on Rails, b on Rust (twice each,
so the second view bumps the access), the teacher on both; then mi_verify.rb
compares the asset_user_accesses rows."""
import json, os, sys, importlib.util, difflib
rails, rust, setup = sys.argv[1:4]
spec = importlib.util.spec_from_file_location("pd", os.path.join(os.path.dirname(__file__), "page_diff_lib.py"))
pd = importlib.util.module_from_spec(spec); spec.loader.exec_module(pd)
s = json.load(open(setup)); pd.s = s
ok = total = 0
for round_, path in ((1, s["path"]), (2, s["path"]), (3, s["zpath"])):
    total += 1
    x, y = pd.fetch(rails, path, "a"), pd.fetch(rust, path, "b")
    probs = []
    if x[0] != y[0]: probs.append(f"status rails={x[0]} rust={y[0]}")
    for h in pd.HTML_HEADERS:
        if h != "x-canvas-user-id" and x[1].get(h) != y[1].get(h): probs.append(f"header {h}: {x[1].get(h)!r} {y[1].get(h)!r}")
    na, nb = x[2].replace(str(s["a"]), "<u>"), y[2].replace(str(s["b"]), "<u>")
    pa, pb = pd.parse_page(na.replace("MI14 A", "<n>")), pd.parse_page(nb.replace("MI14 B", "<n>"))
    if pa != pb: probs.append("\n".join(list(difflib.unified_diff(pa[2], pb[2], lineterm=""))[:30]) or f"{pa[:2]} {pb[:2]}")
    # two different students: their own ids and keys differ
    per_user = ("current_user_uuid", "current_user_usage_metrics_id", "anonymous_id", "user_cache_key")
    probs += [d for d in pd.env_diff(pd.env_of(na.replace("MI14 A", "<n>")), pd.env_of(nb.replace("MI14 B", "<n>")))
              if not any(f".{k}:" in d for k in per_user)]
    if probs: print(f"FAIL student view {round_}:"); [print("  ", p) for p in probs[:20]]
    else: ok += 1; print(f"PASS student view {round_} -> {y[0]}")
total += 1
ok += pd.check_page("teacher view", s["path"], "t", 200, rails=rails, rust=rust)
print(f"\nResult: {ok}/{total} identical")
sys.exit(0 if ok == total else 1)
