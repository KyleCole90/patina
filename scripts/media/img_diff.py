#!/usr/bin/env python3
"""rce_next_spec's relative `some/image` 404s: status, headers, ENV, title and DOM."""
import difflib, json, os, sys
sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "files-eportfolios"))
import page_diff_lib as L
rails, rust, setup = sys.argv[1:4]
L.s.update(json.load(open(setup)))
c = L.s["course"]
img = "image/avif,image/webp,image/apng,image/*,*/*;q=0.8"
cases = [("root image", "/some/image", "user", img), ("root anon", "/some/image", None, img),
         ("page image", f"/courses/{c}/pages/title/some/image", "user", img),
         ("page html", f"/courses/{c}/pages/title/some/image", "user", "text/html"),
         ("missing course", "/courses/999999999/pages/x/some/image", "user", img),
         ("root json", "/some/image", "user", "application/json")]
ok = 0
for label, path, who, accept in cases:
    a, b = L.fetch(rails, path, who, accept), L.fetch(rust, path, who, accept)
    probs = []
    if a[0] != b[0]: probs.append(f"status rails={a[0]} rust={b[0]}")
    for h in L.HTML_HEADERS + ["content-security-policy"]:
        if a[1].get(h) != b[1].get(h): probs.append(f"header {h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}")
    ea, eb = L.env_of(a[2]), L.env_of(b[2])
    probs += L.env_diff(ea, eb) if ea is not None and eb is not None else ([] if ea == eb else ["ENV missing on one side"])
    ta, ca, da = L.parse_page(a[2]); tb, cb, db = L.parse_page(b[2])
    if (ta, ca) != (tb, cb): probs.append(f"title/body class rails={(ta, ca)!r} rust={(tb, cb)!r}")
    if da != db: probs.append("DOM diff:\n" + "\n".join(list(difflib.unified_diff(da, db, lineterm=""))[:40]))
    if probs: print(f"FAIL {label}:"); [print("  ", p) for p in probs[:15]]
    else: ok += 1; print(f"PASS {label} -> {b[0]}")
print(f"\nResult: {ok}/{len(cases)} identical")
sys.exit(0 if ok == len(cases) else 1)
