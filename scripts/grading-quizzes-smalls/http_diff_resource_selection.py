#!/usr/bin/env python3
"""Gate 1 HTTP parity diff for GET /courses/:id/external_tools/:id/resource_selection."""
import json
import re
import sys
import urllib.error
import urllib.request


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None


opener = urllib.request.build_opener(NoRedirect)


def send(base, path, root_id, pid=None):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Domain-Root-Account": str(root_id),
        "Accept": "text/html",
    }
    if pid is not None:
        h["X-Canvas-Test-Pseudonym"] = str(pid)
    req = urllib.request.Request(base.rstrip("/") + path, headers=h)
    try:
        r = opener.open(req, timeout=30)
        return r.status, r.headers.get("Location", ""), r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, e.headers.get("Location", ""), e.read().decode("utf-8", "replace")


def extract_form_inputs(html):
    inputs = dict(re.findall(r'<input[^>]*name="([^"]+)"[^>]*value="([^"]*)"', html))
    for k in ("oauth_nonce", "oauth_timestamp", "oauth_signature", "custom_canvas_api_base_url", "authenticity_token"):
        inputs.pop(k, None)
    return inputs


def main():
    rails_base, rust_base, setup_file = sys.argv[1:4]
    d = json.load(open(setup_file))
    root_id = d["root_id"]
    cid, tid = d["course_id"], d["tool_id"]
    tp, sp, op = d["teacher_p"], d["student_p"], d["outsider_p"]

    cases = [
        ("teacher_default", f"/courses/{cid}/external_tools/{tid}/resource_selection", tp),
        ("teacher_editor", f"/courses/{cid}/external_tools/{tid}/resource_selection?editor=1", tp),
        ("teacher_missing_tool", f"/courses/{cid}/external_tools/9999999/resource_selection", tp),
        ("teacher_migration", f"/courses/{cid}/external_tools/{tid}/resource_selection?launch_type=migration_selection", tp),
        ("teacher_migration_borderless", f"/courses/{cid}/external_tools/{tid}/resource_selection?display=borderless&launch_type=migration_selection", tp),
        ("student_homework", f"/courses/{cid}/external_tools/{tid}/resource_selection?homework=1", sp),
        ("teacher_bad_placement", f"/courses/{cid}/external_tools/{tid}/resource_selection?launch_type=course_navigation", tp),
        ("student_editor", f"/courses/{cid}/external_tools/{tid}/resource_selection?editor=1", sp),
        ("student_hw_asg", f"/courses/{cid}/external_tools/{tid}/resource_selection?launch_type=homework_submission&assignment_id={d['hw']}", sp),
        ("teacher_hw_asg", f"/courses/{cid}/external_tools/{tid}/resource_selection?launch_type=homework_submission&assignment_id={d['hw']}", tp),
        ("student_hw_text", f"/courses/{cid}/external_tools/{tid}/resource_selection?homework=1&assignment_id={d['hw2']}", sp),
        ("student_hw_nopoints", f"/courses/{cid}/external_tools/{tid}/resource_selection?launch_type=homework_submission&assignment_id={d['nopts']}", sp),
        ("student_hw_public", f"/courses/{cid}/external_tools/{d['pub_tool']}/resource_selection?launch_type=homework_submission&assignment_id={d['hw']}", sp),
        ("student_hw_hidden", f"/courses/{cid}/external_tools/{tid}/resource_selection?launch_type=homework_submission&assignment_id={d['hidden']}", sp),
        ("teacher_hw_hidden", f"/courses/{cid}/external_tools/{tid}/resource_selection?launch_type=homework_submission&assignment_id={d['hidden']}", tp),
        ("student_hw_gone", f"/courses/{cid}/external_tools/{tid}/resource_selection?launch_type=homework_submission&assignment_id={d['gone']}", sp),
        ("outsider_hw_asg", f"/courses/{cid}/external_tools/{tid}/resource_selection?launch_type=homework_submission&assignment_id={d['hw']}", op),
        ("outsider_refused", f"/courses/{cid}/external_tools/{tid}/resource_selection", op),
        ("anon_refused", f"/courses/{cid}/external_tools/{tid}/resource_selection", None),
    ]

    ok = 0
    for name, path, pid in cases:
        rs, rl, rb = send(rails_base, path, root_id, pid)
        us, ul, ub = send(rust_base, path, root_id, pid)
        if rs != us or rl != ul:
            print(f"DIFF  {name}: status rails={rs} rust={us} loc rails={rl!r} rust={ul!r}")
            continue
        if rs == 200:
            ri = extract_form_inputs(rb)
            ui = extract_form_inputs(ub)
            for k in ("title",):
                pass
            def shape(b):
                t = re.findall(r"<title>(.*?)</title>", b, re.S)
                js = re.findall(r'"JS_BUNDLES"\s*:\s*(\[[^\]]*\])|bundles/([a-z_]+)', b)
                envkeys = sorted(set(re.findall(r'ENV\.([A-Z_]+)\b', b)))
                m = re.search(r"ENV = (\{.*?\});\n", b, re.S)
                try:
                    keys = sorted(json.loads(m.group(1)).keys()) if m else None
                except ValueError:
                    keys = "unparsed"
                bc = re.findall(r'<body[^>]*class="([^"]*)"', b)
                return t, keys, bc
            if shape(rb) != shape(ub):
                print(f"DIFF  {name} shape: rails={shape(rb)} rust={shape(ub)}")
                continue
            if ri != ui:
                print(f"DIFF  {name} form inputs:")
                for k in sorted(set(ri) | set(ui)):
                    if ri.get(k) != ui.get(k):
                        print(f"  {k}: rails={ri.get(k)!r} rust={ui.get(k)!r}")
                continue
        print(f"PASS  {name}: status={rs}")
        ok += 1

    print(f"\n{ok} of {len(cases)} identical")
    sys.exit(0 if ok == len(cases) else 1)


if __name__ == "__main__":
    main()
