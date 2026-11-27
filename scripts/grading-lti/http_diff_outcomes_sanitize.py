#!/usr/bin/env python3
"""Gate 1 HTTP parity diff for outcomes_rubrics CanvasSanitize, sis_user_id, and live_assessments align."""
import json
import sys
import urllib.error
import urllib.parse
import urllib.request


def send(base, method, path, root_id, pid=None, form=None, json_body=None):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Domain-Root-Account": str(root_id),
        "Accept": "application/json",
    }
    if pid is not None:
        h["X-Canvas-Test-Pseudonym"] = str(pid)
    data = None
    if json_body is not None:
        h["Content-Type"] = "application/json"
        data = json.dumps(json_body).encode("utf-8")
    elif form is not None:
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
            if k in ("id", "context_id", "url", "subgroups_url", "outcomes_url", "import_url", "created_at", "updated_at", "outcome_group", "parent_outcome_group"):
                continue
            out[k] = norm(v, fx)
        return out
    if isinstance(val, list):
        return [norm(x, fx) for x in val]
    if isinstance(val, str):
        s = val.replace("Rails", "TAG").replace("Rust", "TAG")
        for key in ("course_id", "root_group_id", "sub_group_id", "outcome_id"):
            s = s.replace(str(fx[key]), f"<{key}>")
        return s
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
    tp, sp, op = d["teacher_p"], d["student_p"], d["outsider_p"]

    dirty_html = '<p>Hello <b>world</b> &amp; <script>alert(1)</script><a href="javascript:evil()">bad</a></p>'
    cases = [
        (
            "create_subgroup_html_desc",
            "POST",
            lambda fx: f"/api/v1/courses/{fx['course_id']}/outcome_groups/{fx['root_group_id']}/subgroups",
            tp,
            {"title": "HTML Group", "description": dirty_html},
            None,
        ),
        (
            "update_subgroup_html_desc",
            "PUT",
            lambda fx: f"/api/v1/courses/{fx['course_id']}/outcome_groups/{fx['sub_group_id']}",
            tp,
            {"description": dirty_html},
            None,
        ),
        (
            "create_outcome_in_group_html_desc",
            "POST",
            lambda fx: f"/api/v1/courses/{fx['course_id']}/outcome_groups/{fx['root_group_id']}/outcomes",
            tp,
            {"title": "HTML Outcome", "description": dirty_html},
            None,
        ),
        (
            "update_outcome_html_desc",
            "PUT",
            lambda fx: f"/api/v1/outcomes/{fx['outcome_id']}",
            tp,
            {"description": dirty_html},
            None,
        ),
        (
            "outcome_results_sis_user_id",
            "GET",
            lambda fx: f"/api/v1/courses/{fx['course_id']}/outcome_results?user_ids[]=sis_user_id:{d['student_sis_id']}",
            tp,
            None,
            None,
        ),
        (
            "live_assessment_with_outcome_align",
            "POST",
            lambda fx: f"/api/v1/courses/{fx['course_id']}/live_assessments",
            tp,
            None,
            {"assessments": [{"key": "la-1", "title": "Aligned Live", "links": {"outcome": str(rfx["outcome_id"])}}]},
        ),
        (
            "student_update_outcome_refused",
            "PUT",
            lambda fx: f"/api/v1/outcomes/{fx['outcome_id']}",
            sp,
            {"description": dirty_html},
            None,
        ),
        (
            "outsider_results_sis_refused",
            "GET",
            lambda fx: f"/api/v1/courses/{fx['course_id']}/outcome_results?user_ids[]=sis_user_id:{d['student_sis_id']}",
            op,
            None,
            None,
        ),
    ]

    ok = 0
    for name, method, path_fn, pid, form, jbody in cases:
        rjbody = jbody
        ujbody = jbody
        if name == "live_assessment_with_outcome_align":
            rjbody = {"assessments": [{"key": "la-1", "title": "Aligned Live", "links": {"outcome": str(rfx["outcome_id"])}}]}
            ujbody = {"assessments": [{"key": "la-1", "title": "Aligned Live", "links": {"outcome": str(ufx["outcome_id"])}}]}
        rs, rb = send(rails_base, method, path_fn(rfx), root_id, pid, form, rjbody)
        us, ub = send(rust_base, method, path_fn(ufx), root_id, pid, form, ujbody)
        rj, uj = norm(parse_json(rb), rfx), norm(parse_json(ub), ufx)
        if rs != us or rj != uj:
            print(f"DIFF  {name}: status rails={rs} rust={us}")
            print(f"  rails={json.dumps(rj, sort_keys=True)[:400]}")
            print(f"  rust ={json.dumps(uj, sort_keys=True)[:400]}")
            continue
        print(f"PASS  {name}: status={rs}")
        ok += 1

    print(f"\n{ok} of {len(cases)} identical")
    sys.exit(0 if ok == len(cases) else 1)


if __name__ == "__main__":
    main()
