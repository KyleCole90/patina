#!/usr/bin/env python3
"""Gate 1 HTTP parity diff for sections#update dates, crosslist, and uncrosslist."""
import json
import sys
import urllib.error
import urllib.parse
import urllib.request


def send(base, method, path, root_id, pid=None, form=None):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Domain-Root-Account": str(root_id),
        "Accept": "application/json",
    }
    if pid is not None:
        h["X-Canvas-Test-Pseudonym"] = str(pid)
    data = None
    if form is not None:
        h["Content-Type"] = "application/x-www-form-urlencoded"
        data = urllib.parse.urlencode(form, doseq=True).encode("utf-8")
    req = urllib.request.Request(base.rstrip("/") + path, data=data, headers=h, method=method)
    try:
        r = urllib.request.urlopen(req, timeout=30)
        return r.status, r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode("utf-8", "replace")


def norm(val, fx):
    if isinstance(val, dict):
        out = {}
        for k, v in val.items():
            if k in ("id", "course_id", "nonxlist_course_id", "course_section_id", "created_at", "updated_at", "last_activity_at", "html_url", "grades", "calendar", "uuid"):
                continue
            out[k] = norm(v, fx)
        return out
    if isinstance(val, list):
        return [norm(x, fx) for x in val]
    if isinstance(val, str):
        return val.replace("Rails", "TAG").replace("Rust", "TAG")
    return val


def parse_json(body):
    try:
        return json.loads(body)
    except Exception:
        return body


def main():
    rails_base, rust_base, setup_file = sys.argv[1:4]
    d = json.load(open(setup_file))
    root_id = d["root_id"]
    rfx, ufx = d["rails"], d["rust"]
    admin_p, student_p, outsider_p = d["admin_p"], d["student_p"], d["outsider_p"]

    cases = [
        (
            "update_dates_past_completed",
            "PUT",
            lambda fx: f"/api/v1/sections/{fx['s_dates_id']}",
            admin_p,
            {
                "course_section[start_at]": "2020-01-01T00:00:00Z",
                "course_section[end_at]": "2020-06-01T00:00:00Z",
                "course_section[restrict_enrollments_to_section_dates]": "1",
            },
            lambda fx: f"/api/v1/sections/{fx['s_dates_id']}/enrollments?state[]=completed&state[]=active",
        ),
        (
            "update_dates_future_pending",
            "PUT",
            lambda fx: f"/api/v1/sections/{fx['s_dates_id']}",
            admin_p,
            {
                "course_section[start_at]": "2099-01-01T00:00:00Z",
                "course_section[end_at]": "2099-06-01T00:00:00Z",
                "course_section[restrict_enrollments_to_section_dates]": "1",
            },
            lambda fx: f"/api/v1/sections/{fx['s_dates_id']}/enrollments?state[]=active&state[]=invited&state[]=completed&state[]=current_and_future",
        ),
        (
            "crosslist_with_enrollments_and_overrides",
            "POST",
            lambda fx: f"/api/v1/sections/{fx['s_xlist_id']}/crosslist/{fx['c2_id']}",
            admin_p,
            {},
            lambda fx: f"/api/v1/courses/{fx['c2_id']}/enrollments",
        ),
        (
            "uncrosslist_back_to_orig",
            "DELETE",
            lambda fx: f"/api/v1/sections/{fx['s_xlist_id']}/crosslist",
            admin_p,
            None,
            lambda fx: f"/api/v1/courses/{fx['c1_id']}/enrollments",
        ),
        (
            "uncrosslist_restoring_deleted_course",
            "DELETE",
            lambda fx: f"/api/v1/sections/{fx['s_del_id']}/crosslist",
            admin_p,
            None,
            lambda fx: f"/api/v1/courses/{fx['c_del_id']}",
        ),
        (
            "student_update_refused",
            "PUT",
            lambda fx: f"/api/v1/sections/{fx['s_dates_id']}",
            student_p,
            {"course_section[name]": "Hacked"},
            None,
        ),
        (
            "outsider_crosslist_refused",
            "POST",
            lambda fx: f"/api/v1/sections/{fx['s_xlist_id']}/crosslist/{fx['c2_id']}",
            outsider_p,
            {},
            None,
        ),
        (
            "anon_uncrosslist_refused",
            "DELETE",
            lambda fx: f"/api/v1/sections/{fx['s_del_id']}/crosslist",
            None,
            None,
            None,
        ),
    ]

    ok = 0
    for name, method, path_fn, pid, form, verify_fn in cases:
        rs, rb = send(rails_base, method, path_fn(rfx), root_id, pid, form)
        us, ub = send(rust_base, method, path_fn(ufx), root_id, pid, form)
        rj, uj = norm(parse_json(rb), rfx), norm(parse_json(ub), ufx)
        if rs != us or rj != uj:
            print(f"DIFF  {name}: status rails={rs} rust={us}")
            print(f"  rails={json.dumps(rj, sort_keys=True)[:400]}")
            print(f"  rust ={json.dumps(uj, sort_keys=True)[:400]}")
            continue
        if verify_fn is not None:
            vrs, vrb = send(rails_base, "GET", verify_fn(rfx), root_id, admin_p)
            vus, vub = send(rust_base, "GET", verify_fn(ufx), root_id, admin_p)
            vrj, vuj = norm(parse_json(vrb), rfx), norm(parse_json(vub), ufx)
            if vrs != vus or vrj != vuj:
                print(f"DIFF  {name} (verify GET): status rails={vrs} rust={vus}")
                print(f"  rails={json.dumps(vrj, sort_keys=True)[:400]}")
                print(f"  rust ={json.dumps(vuj, sort_keys=True)[:400]}")
                continue
        print(f"PASS  {name}: status={rs}")
        ok += 1

    print(f"\n{ok} of {len(cases)} identical")
    sys.exit(0 if ok == len(cases) else 1)


if __name__ == "__main__":
    main()
