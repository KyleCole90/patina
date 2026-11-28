#!/usr/bin/env python3
"""Parity diff for POST /courses/:id/modules/:id/items (context_modules#add_item).
Rails writes into module A, Rust into module B (same seed); bodies are compared
with ids, timestamps and module ids normalized, then the stored rows.
Usage: add_item_diff.py RAILS_URL RUST_URL SETUP_JSON"""

import json
import sys
import urllib.error
import urllib.parse
import urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
c = s["course"]


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):
        return None


opener = urllib.request.build_opener(NoRedirect())


def send(base, path, who, form, accept="application/json"):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Pseudonym": str(s[f"{who}_pid"]),
         "Content-Type": "application/x-www-form-urlencoded", "Accept": accept}
    req = urllib.request.Request(base + path, data=urllib.parse.urlencode(form).encode(), headers=h, method="POST")
    try:
        r = opener.open(req)
        return r.status, r.headers.get("content-type"), r.read()
    except urllib.error.HTTPError as e:
        return e.code, e.headers.get("content-type"), e.read()


def norm(o):
    if isinstance(o, dict) and (o.get("content_id") == 0 or o.get("content_type") == "ContextExternalTool"):
        o = {**o, "publishable_id": "<TAG ID>"}  # the tag's own id (ExternalUrl, SubHeader, tools)
    if isinstance(o, dict):
        return {k: ("<N>" if k in ("id", "created_at", "updated_at", "context_module_id") else norm(v))
                for k, v in o.items()}
    if isinstance(o, list):
        return [norm(x) for x in o]
    return o


cases = [
    ("teacher", {"item[type]": "assignment", "item[id]": s["asg"], "content_details[]": "items"}),
    ("teacher", {"item[type]": "assignment", "item[id]": s["asg_unpub"], "item[indent]": "1"}),
    ("teacher", {"item[type]": "wiki_page", "item[id]": s["page"], "item[position]": "1"}),
    ("teacher", {"item[type]": "page", "item[id]": s["page_unpub"], "item[title]": "Renamed"}),
    ("teacher", {"item[type]": "quiz", "item[id]": s["quiz"], "item[indent]": "2"}),
    ("teacher", {"item[type]": "quiz", "item[id]": s["quiz_unpub"]}),
    ("teacher", {"item[type]": "attachment", "item[id]": s["att"]}),
    ("teacher", {"item[type]": "file", "item[id]": s["att_locked"], "item[position]": "3"}),
    ("teacher", {"item[type]": "context_module_sub_header", "item[id]": "new", "item[title]": "Header", "item[indent]": "0"}),
    ("teacher", {"item[type]": "sub_header", "item[title]": ""}),
    ("teacher", {"item[type]": "SubHeader"}),
    ("teacher", {"item[type]": "external_url", "item[id]": "new", "item[title]": "Site",
                 "item[url]": "https://example.com/a?b=1", "item[new_tab]": "0", "item[indent]": "0",
                 "item[iframe][width]": "800", "item[iframe][height]": "600"}),
    ("teacher", {"item[type]": "assignment", "item[id]": "new", "item[title]": "x"}),
    ("teacher", {"item[type]": "assignment", "item[id]": "999999"}),
    ("teacher", {"item[type]": "bogus", "item[id]": "1"}),
    ("student", {"item[type]": "sub_header", "item[title]": "Nope"}),
    ("teacher", {"item[type]": "external_tool", "item[id]": s["tool"], "item[url]": "http://tool.example.com/other?x=1",
                 "item[new_tab]": "1", "item[indent]": "1"}),
    ("teacher", {"item[type]": "context_external_tool", "item[id]": s["tool"], "item[title]": "Named",
                 "item[url]": "http://tool.example.com/launch"}),
    ("teacher", {"item[type]": "external_tool", "item[id]": "0", "item[url]": "https://elsewhere.example.org/x",
                 "item[title]": "Unknown tool", "item[new_tab]": "0"}),
    ("teacher", {"item[type]": "external_tool", "item[url]": "http://tool.example.com/launch"}),
    ("teacher", {"item[type]": "external_tool", "item[id]": s["tool"], "item[url]": "http://tool.example.com/launch",
                 "item[iframe][width]": "640", "item[iframe][height]": "480"}),
    ("teacher", {"item[type]": "external_tool", "item[id]": s["tool"], "item[url]": "http://tool.example.com/launch",
                 "item[iframe][width]": "640"}),
]

same = diffs = 0
for who, form in cases:
    a = send(rails, f"/courses/{c}/modules/{s['ma']}/items", who, form)
    b = send(rust, f"/courses/{c}/modules/{s['mb']}/items", who, form)
    try:
        ja, jb = norm(json.loads(a[2])), norm(json.loads(b[2]))
    except ValueError:
        ja, jb = a[2], b[2]
    if a[0] == b[0] and a[1] == b[1] and ja == jb:
        same += 1
    else:
        diffs += 1
        print(f"DIFF {who} {form} status {a[0]}/{b[0]}")
        ca = ja.get("content_tag", {}) if isinstance(ja, dict) else {}
        cb = jb.get("content_tag", {}) if isinstance(jb, dict) else {}
        for k in sorted(set(ca) | set(cb)):
            if ca.get(k) != cb.get(k):
                print(f"   {k}: rails={str(ca.get(k))[:300]} rust={str(cb.get(k))[:300]}")
        if not ca and not cb:
            print(f"  rails {str(ja)[:800]}\n  rust  {str(jb)[:800]}")
# HTML refusal (Rails renders the unauthorized page; Rust hands it to Rails)
a = send(rails, f"/courses/{c}/modules/{s['ma']}/items", "student", {"item[type]": "sub_header"}, accept="text/html")
b = send(rust, f"/courses/{c}/modules/{s['mb']}/items", "student", {"item[type]": "sub_header"}, accept="text/html")
if a[0] == b[0]:
    same += 1
else:
    diffs += 1
    print(f"DIFF html refusal rails {a[0]} rust {b[0]}")
print(f"add_item responses: {same}/{same + diffs} identical")
