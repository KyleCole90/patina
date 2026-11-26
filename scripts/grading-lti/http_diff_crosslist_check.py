#!/usr/bin/env python3
"""Gate 1 HTTP parity diff for SectionsController#crosslist_check."""
import json
import sys
import urllib.error
import urllib.request


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None


opener = urllib.request.build_opener(NoRedirect)


def req(base, path, root_id, pid=None):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Domain-Root-Account": str(root_id),
        "Accept": "application/json",
    }
    if pid:
        h["X-Canvas-Test-Pseudonym"] = str(pid)
    try:
        r = opener.open(urllib.request.Request(base.rstrip("/") + path, headers=h), timeout=30)
        return r.status, r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode("utf-8", "replace")


def main():
    rails_base, rust_base, setup_file = sys.argv[1:4]
    d = json.load(open(setup_file))
    root_id = d["root_id"]
    cid, sid = d["course_id"], d["section_id"]

    cases = [
        ("allowed=true by id (admin)", f"/courses/{cid}/sections/{sid}/crosslist/confirm/{d['dest_id']}", d["admin_p"]),
        ("allowed=true by sis_id (admin)", f"/courses/{cid}/sections/{sid}/crosslist/confirm/{d['dest_sis']}?format=json", d["admin_p"]),
        ("allowed=false blueprint (admin)", f"/courses/{cid}/sections/{sid}/crosslist/confirm/{d['bp_id']}", d["admin_p"]),
        ("allowed=false teacher lacks manage on dest", f"/courses/{cid}/sections/{sid}/crosslist/confirm/{d['dest_id']}", d["teacher_p"]),
        ("allowed=false student", f"/courses/{cid}/sections/{sid}/crosslist/confirm/{d['dest_id']}", d["student_p"]),
        ("refused anon", f"/courses/{cid}/sections/{sid}/crosslist/confirm/{d['dest_id']}", None),
    ]

    ok = 0
    for name, path, pid in cases:
        rs, rb = req(rails_base, path, root_id, pid)
        us, ub = req(rust_base, path, root_id, pid)
        try:
            rj, uj = json.loads(rb), json.loads(ub)
        except Exception:
            rj, uj = rb, ub
        if rs == us and rj == uj:
            print(f"PASS  {name}: status={rs}")
            ok += 1
        else:
            print(f"DIFF  {name}: rails={rs} rust={us}")
            if isinstance(rj, dict) and isinstance(uj, dict):
                for k in sorted(set(rj) | set(uj)):
                    if rj.get(k) != uj.get(k):
                        print(f"  key {k!r} differs:")
                        if isinstance(rj.get(k), dict) and isinstance(uj.get(k), dict):
                            for sk in sorted(set(rj[k]) | set(uj[k])):
                                if rj[k].get(sk) != uj[k].get(sk):
                                    print(f"    .{sk}: rails={rj[k].get(sk)!r} rust={uj[k].get(sk)!r}")
                        else:
                            print(f"    rails={rj.get(k)!r} rust={uj.get(k)!r}")
            else:
                print(f"  rails={str(rj)[:300]}")
                print(f"  rust ={str(uj)[:300]}")
    print(f"\n{ok} of {len(cases)} identical")
    sys.exit(0 if ok == len(cases) else 1)


if __name__ == "__main__":
    main()
