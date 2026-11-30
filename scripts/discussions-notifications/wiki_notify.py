#!/usr/bin/env python3
"""Gate 1 for pages notify_of_update: the same PUTs to Rails (course a) and Rust (course b)."""
import json, re, sys, urllib.request, urllib.error, urllib.parse
rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
def put(base, side, page, q):
    d = s["sides"][side]
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Now": s["now"],
         "X-Canvas-Test-Time-Frozen": "1", "Authorization": "Bearer " + d["tok"]}
    url = f"{base}/api/v1/courses/{d['course']}/pages/{d['pages'][page]}?" + urllib.parse.urlencode(q)
    r = urllib.request.Request(url, data=b"", headers=h, method="PUT")
    try: resp = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e: resp = e
    return resp.status, resp.read().decode()
def norm(side, body):
    d = s["sides"][side]
    body = body.replace(f"C &amp; {side.upper()}", "C").replace(f"C & {side.upper()}", "C")
    body = re.sub(rf"\b{d['course']}\b", "0", body)
    body = re.sub(r'"(page_id|id)":\d+', r'"\1":0', body)
    body = re.sub(r'"(created_at|updated_at|revised_at)":"[^"]*"', r'"\1":"T"', body)
    body = re.sub(rf"teacher{side}", "teacher", body)
    body = re.sub(r'"anonymous_id":"[^"]*"', '"anonymous_id":"x"', body)
    body = re.sub(r"/users/\d+", "/users/0", body)
    return body
cases = [("front no notify", "front", {"wiki_page[body]": "updated front page"}),
         ("hidden notify", "hidden", {"wiki_page[body]": "updated hidden page", "wiki_page[notify_of_update]": "true"}),
         ("rich notify", "rich", {"wiki_page[body]": "<p>Line &amp; one</p><ul><li>two</li></ul>", "wiki_page[notify_of_update]": "1"}),
         ("fresh page notify", "fresh", {"wiki_page[body]": "new", "wiki_page[notify_of_update]": "true"}),
         ("draft notify", "draft", {"wiki_page[body]": "d", "wiki_page[notify_of_update]": "true"}),
         ("notify false", "front", {"wiki_page[body]": "again", "wiki_page[notify_of_update]": "false"})]
ok = 0
for name, page, q in cases:
    a, b = put(rails, "a", page, q), put(rust, "b", page, q)
    same = a[0] == b[0] and norm("a", a[1]) == norm("b", b[1])
    ok += same
    print("SAME" if same else "DIFF", name, a[0], b[0])
    if not same: print("  ", norm("a", a[1])[:400], "\n  ", norm("b", b[1])[:400])
print(f"{ok}/{len(cases)} identical")
for side in "ab": print("IDS", side, s["sides"][side]["course"])
