#!/usr/bin/env python3
"""Gate 1 HTTP parity diff for GradebookHistoryApiController."""
import json
import sys
import urllib.error
import urllib.request


def req(base, path, root_id, pseudonym_id=None):
    url = base.rstrip("/") + path
    headers = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Domain-Root-Account": str(root_id),
        "Accept": "application/json",
    }
    if pseudonym_id:
        headers["X-Canvas-Test-Pseudonym"] = str(pseudonym_id)
    r = urllib.request.Request(url, headers=headers)
    try:
        with urllib.request.urlopen(r, timeout=30) as resp:
            return resp.status, resp.headers.get("Link", ""), resp.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, e.headers.get("Link", ""), e.read().decode("utf-8", "replace")


def norm_link(link):
    import re, urllib.parse
    out = []
    for part in link.split(","):
        m = re.match(r'\s*<([^>]+)>;\s*rel="([^"]+)"', part.strip())
        if not m:
            continue
        u = urllib.parse.urlsplit(m.group(1))
        qs = sorted(set(urllib.parse.parse_qsl(u.query)))
        out.append((m.group(2), u.path, qs))
    return out


def main():
    rails_base, rust_base, setup_file = sys.argv[1:4]
    d = json.load(open(setup_file))
    root_id = d["root_id"]
    cid = d["course_id"]
    today = d["today"]
    gid = d["grader_id"]
    a1 = d["a1_id"]
    a2 = d["a2_id"]
    s1 = d["student1_id"]
    t_p = d["teacher_p"]
    s_p = d["student_p"]
    o_p = d["outsider_p"]

    cases = [
        ("days (teacher)", f"/api/v1/courses/{cid}/gradebook_history/days.json", t_p),
        ("day_details (teacher)", f"/api/v1/courses/{cid}/gradebook_history/{today}.json", t_p),
        ("submissions grader (teacher)", f"/api/v1/courses/{cid}/gradebook_history/{today}/graders/{gid}/assignments/{a1}/submissions.json", t_p),
        ("submissions autograded 0 (teacher)", f"/api/v1/courses/{cid}/gradebook_history/{today}/graders/0/assignments/{a1}/submissions.json", t_p),
        ("feed all (teacher)", f"/api/v1/courses/{cid}/gradebook_history/feed.json", t_p),
        ("feed ascending (teacher)", f"/api/v1/courses/{cid}/gradebook_history/feed.json?ascending=1", t_p),
        ("feed assignment filter", f"/api/v1/courses/{cid}/gradebook_history/feed.json?assignment_id={a2}", t_p),
        ("feed user filter", f"/api/v1/courses/{cid}/gradebook_history/feed.json?user_id={s1}", t_p),
        ("feed paginated p1", f"/api/v1/courses/{cid}/gradebook_history/feed.json?per_page=3", t_p),
        ("feed paginated p2", f"/api/v1/courses/{cid}/gradebook_history/feed.json?per_page=3&page=2", t_p),
        ("days refused (student)", f"/api/v1/courses/{cid}/gradebook_history/days.json", s_p),
        ("feed refused (outsider)", f"/api/v1/courses/{cid}/gradebook_history/feed.json", o_p),
        ("feed refused (anon)", f"/api/v1/courses/{cid}/gradebook_history/feed.json", None),
    ]

    ok = 0
    for name, path, pid in cases:
        rs, rl, rb = req(rails_base, path, root_id, pid)
        us, ul, ub = req(rust_base, path, root_id, pid)
        try:
            rj = json.loads(rb)
            uj = json.loads(ub)
        except Exception:
            rj, uj = rb, ub
        if rs == us and rj == uj and norm_link(rl) == norm_link(ul):
            print(f"PASS  {name}: status={rs}")
            ok += 1
        else:
            print(f"DIFF  {name}: rails={rs} rust={us}")
            if rl != ul:
                print(f"  Link rails: {rl}")
                print(f"  Link rust : {ul}")
            if rj != uj:
                print(f"  rails: {json.dumps(rj, sort_keys=True)[:600]}")
                print(f"  rust : {json.dumps(uj, sort_keys=True)[:600]}")
    print(f"\n{ok} of {len(cases)} identical")
    sys.exit(0 if ok == len(cases) else 1)


if __name__ == "__main__":
    main()
