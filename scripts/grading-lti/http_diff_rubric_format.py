#!/usr/bin/env python3
"""Gate 1: rubric criterion long_description through format_message (no links)."""
import json, re, sys, urllib.error, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))


def send(base, rid, who, body):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "application/json",
         "Content-Type": "application/json", "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]),
         "X-Canvas-Test-Pseudonym": str(s[who + "_p"])}
    req = urllib.request.Request(f"{base}/api/v1/courses/{s['course_id']}/rubrics/{rid}", data=json.dumps(body).encode(), headers=h, method="PUT")
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode()


def norm(b, rid):
    b = b.replace("T r", "T X").replace("T u", "T X")
    b = re.sub(rf"\b{rid}_\d+", "<cid>", b).replace(f'"id":{rid}', '"id":"<rid>"')
    try:
        j = json.loads(b)
    except ValueError:
        return b
    r = j.get("rubric", j) if isinstance(j, dict) else j
    if isinstance(r, dict):
        for k in ("created_at", "updated_at", "id"):
            r.pop(k, None)
    return j


texts = ["he's above 9000!", 'a < b & "c"', "line one\nline two", "first\r\n> quoted\n> more\nafter",
         "> only quote", "trailing\n\n", "tabs\tand  spaces", "see example.com", "go to http://x.y"]
cases = [("student", texts[0])] + [("teacher", t) for t in texts]
same = 0
rr, ru = iter(s["rubrics"][0::2]), iter(s["rubrics"][1::2])
for who, ld in cases:
    mk = lambda t: {"rubric": {"title": f"T {t}", "criteria": {"0": {"points": 5, "description": "D", "long_description": ld,
                                                         "ratings": {"0": {"points": 5, "description": "Full"}, "1": {"points": 0, "description": "None"}}}}}}
    a_id, b_id = next(rr), next(ru)
    a, b = send(rails, a_id, who, mk("r")), send(rust, b_id, who, mk("u"))
    na, nb = (a[0], norm(a[1], a_id)), (b[0], norm(b[1], b_id))
    if na != nb:
        print(f"DIFF {who} {ld!r}\n  rails {json.dumps(na)[:900]}\n  rust  {json.dumps(nb)[:900]}")
    else:
        same += 1
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
