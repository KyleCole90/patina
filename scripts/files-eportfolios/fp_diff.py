#!/usr/bin/env python3
"""file_preview media pages: student a on Rails and b on Rust (each view
writes), the teacher on both; page_diff's checks plus the head's stylesheet
and script tags. fp_verify.rb compares the writes."""
import json, os, re, sys, importlib.util, difflib
rails, rust, setup = sys.argv[1:4]
spec = importlib.util.spec_from_file_location("pd", os.path.join(os.path.dirname(__file__), "page_diff_lib.py"))
pd = importlib.util.module_from_spec(spec); spec.loader.exec_module(pd)
s = json.load(open(setup)); pd.s = s
PER_USER = ("ENV.current_user_uuid:", "ENV.current_user_usage_metrics_id:", "ENV.current_user.anonymous_id:", "ENV.user_cache_key:",
            "ENV.current_user_id:", "ENV.current_user.id:", "ENV.current_user_global_id:")
def tags(page):
    return re.findall(r'<(?:link rel="stylesheet"[^>]*|script src="[^"]*")', page)
def compare(label, a, b, norm_a=lambda x: x, norm_b=lambda x: x, per_user=False):
    probs = []
    if a[0] != b[0]: probs.append(f"status rails={a[0]} rust={b[0]}")
    for h in pd.HTML_HEADERS:
        if h != "x-canvas-user-id" and a[1].get(h) != b[1].get(h): probs.append(f"header {h}: {a[1].get(h)!r} {b[1].get(h)!r}")
    pa, pb = norm_a(a[2]), norm_b(b[2])
    if tags(pa) != tags(pb): probs.append("head tags:\n" + "\n".join(difflib.unified_diff(tags(pa), tags(pb), lineterm="")))
    da, db = pd.parse_page(pa), pd.parse_page(pb)
    if da != db: probs.append("\n".join(list(difflib.unified_diff(da[2], db[2], lineterm=""))[:30]) or f"{da[:2]} {db[:2]}")
    probs += [d for d in pd.env_diff(pd.env_of(pa), pd.env_of(pb)) if not (per_user and d.startswith(PER_USER))]
    if probs: print(f"FAIL {label}:"); [print("  ", p) for p in probs[:20]]; return 0
    print(f"PASS {label} -> {b[0]}"); return 1
ok = total = 0
for label, key in (("student video (module read)", "video"), ("student audio", "audio")):
    total += 1
    a, b = pd.fetch(rails, s[key], "a"), pd.fetch(rust, s[key], "b")
    ok += compare(label, a, b, lambda x: x.replace(str(s["a"]), "<u>").replace("FP14 A", "<n>"),
                  lambda x: x.replace(str(s["b"]), "<u>").replace("FP14 B", "<n>"), per_user=True)
for label, key in (("teacher video", "video"), ("teacher own user file", "user_video")):
    total += 1
    ok += compare(label, pd.fetch(rails, s[key], "t"), pd.fetch(rust, s[key], "t"))
print(f"\nResult: {ok}/{total} identical")
sys.exit(0 if ok == total else 1)
