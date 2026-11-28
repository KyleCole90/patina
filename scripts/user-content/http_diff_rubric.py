#!/usr/bin/env python3
"""Rubric long_description parity: the criterion description divs of the
assignment and rubric HTML pages, Rails vs Rust (the rest of the page holds
per-request tokens)."""

import json
import re
import sys
import urllib.error
import urllib.request

DIV = re.compile(r'<div class="long_description small_description">(.*?)</div>', re.S)


def get(base, path, who):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Forgery": "0", "X-Canvas-Test-Pseudonym": str(who)}
    try:
        with urllib.request.urlopen(urllib.request.Request(base + path, headers=h), timeout=60) as r:
            return r.status, r.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()


def main():
    rails, rust, setup = sys.argv[1:4]
    s = json.load(open(setup))
    cid, aid, rid = s["course_id"], s["assignment_id"], s["rubric_id"]
    cases = []
    for role in ("teacher", "student"):
        cases.append((f"assignment page/{role}", f"/courses/{cid}/assignments/{aid}", s["users"][role]))
    cases.append(("rubric page/teacher", f"/courses/{cid}/rubrics/{rid}", s["users"]["teacher"]))
    cases.append(("rubric page/student refused", f"/courses/{cid}/rubrics/{rid}", s["users"]["student"]))
    ok = 0
    for label, path, who in cases:
        (sa, ba), (sb, bb) = get(rails, path, who), get(rust, path, who)
        da, db = DIV.findall(ba), DIV.findall(bb)
        if sa == sb and da == db:
            ok += 1
            print(f"PASS {label} ({sa}, {len(da)} divs) {da[:2]}")
        elif False:
            pass
        else:
            print(f"FAIL {label} rails={sa} rust={sb}\n rails={da}\n rust={db}")
        if "FULL" in __import__("os").environ and "rubric page/teacher" == label:
            import difflib
            norm = lambda b: re.sub(r'>\s*<', '>\n<', re.sub(r'\s+', ' ', b.replace('&#39;', "'"))).splitlines()
            sec = lambda b: b[b.find('id="rubrics"'):]
            print("\n".join(list(difflib.unified_diff(norm(sec(ba)), norm(sec(bb)), "rails", "rust", lineterm=""))[:200]))
    print(f"{ok}/{len(cases)} identical")
    sys.exit(0 if ok == len(cases) else 1)


main()
