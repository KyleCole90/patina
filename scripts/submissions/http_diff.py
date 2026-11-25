#!/usr/bin/env python3
"""Gate 1 HTTP parity diff for route group `submissions`.
Sends read & write requests to both Rails and Rust test servers on the same DB state
and compares status, relevant headers, ETag/304, and exact body bytes."""
import json
import os
import subprocess
import sys
import urllib.error
import urllib.parse
import urllib.request

RAILS_URL = sys.argv[1]
RUST_URL = sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
WEB_CONTAINER = os.environ.get("CANVAS_WEB_CONTAINER", f"canvas-test-server-{SLOT}")
HEADERS = ["content-type", "link", "cache-control", "pragma", "www-authenticate"]


_SEED_PROC = None

# Seeded ids the write diffs replace with "<key>" labels. Ids from different
# tables can be equal, which would give one value two labels, so seed() reseeds
# until they are distinct.
ID_KEYS = ("course_id", "course_alloc_id", "a_alloc_id", "a_ckpt_id", "a_draft_id", "a_pr_parent_id", "a_pr_sub_id", "s_pr_sub_id", "s_pr_sub_anon_id", "sec1_id", "sec2_id",
           "teacher_id", "student1_id", "student2_id",
           "student3_id", "observer_id", "admin_id", "a1_id", "a2_id", "a3_id",
           "s1_id", "s1_2_id", "s2_1_id", "s2_2_id", "s3_1_id",
           "att_sub_id", "att_sub_folder_id", "c1_id", "c2_id", "c_hidden_id",
           "c_draft_id", "ar1_id", "ar2_id")


def seed():
    for _ in range(10):
        s = seed_once()
        ids = [s[k] for k in ID_KEYS if s.get(k) is not None]
        if len(ids) == len(set(ids)):
            return s
    raise RuntimeError("seeded ids kept colliding across tables")


def seed_once():
    global _SEED_PROC
    if _SEED_PROC is None or _SEED_PROC.poll() is not None:
        cmd = [
            "docker", "exec", "-i",
            "-e", "RAILS_ENV=test",
            "-e", "DISABLE_SPRING=1",
            "-e", f"PARALLEL_INDEX={SLOT + 1}",
            "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}",
            WEB_CONTAINER,
            "bash", "-c",
            "cd /usr/src/app && bin/rails runner 'STDOUT.sync = true; while STDIN.gets; load \"rust/scripts/submissions/http_setup.rb\"; end'",
        ]
        _SEED_PROC = subprocess.Popen(
            cmd,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
        )
    _SEED_PROC.stdin.write("go\n")
    _SEED_PROC.stdin.flush()
    lines = []
    while True:
        line = _SEED_PROC.stdout.readline()
        if not line:
            raise RuntimeError(f"http_setup.rb exited early:\n{''.join(lines)}")
        lines.append(line)
        s = line.strip()
        if s.startswith("{") and s.endswith("}"):
            return json.loads(s)


def req(base, method, path, token, data=None, extra=None):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1"}
    if token:
        h["Authorization"] = "Bearer " + token
    if data is not None and not isinstance(data, bytes):
        data = urllib.parse.urlencode(data, doseq=True).encode()
        h.setdefault("Content-Type", "application/x-www-form-urlencoded")
    h.update(extra or {})
    r = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        resp = urllib.request.urlopen(r)
    except urllib.error.HTTPError as e:
        resp = e
    return resp.status, {k.lower(): v for k, v in resp.headers.items()}, resp.read()


def norm_upload(obj):
    if isinstance(obj, dict):
        out = {}
        for k, v in obj.items():
            if k == "upload_params" and isinstance(v, dict):
                out[k] = sorted(v.keys())
            elif k == "upload_url" and isinstance(v, str):
                # Normalize random-UUID-derived quota_exemption HMAC query param
                import re
                out[k] = re.sub(r"quota_exemption=[0-9a-f]+", "quota_exemption=<hex>", v)
            else:
                out[k] = norm_upload(v)
        return out
    return obj


def compare(label, a, b, normalize=None):
    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails={a[0]} rust={b[0]}")
    for h in HEADERS:
        if a[1].get(h) != b[1].get(h):
            problems.append(f"header {h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}")
    if ("etag" in a[1]) != ("etag" in b[1]):
        problems.append(f"etag presence: rails={a[1].get('etag')!r} rust={b[1].get('etag')!r}")
    if normalize:
        ja = normalize(json.loads(a[2] or b"null"))
        jb = normalize(json.loads(b[2] or b"null"))
        if ja != jb:
            problems.append(f"normalized body differs:\n  rails={ja}\n  rust ={jb}")
    else:
        if a[2] != b[2]:
            try:
                ja, jb = json.loads(a[2] or b"null"), json.loads(b[2] or b"null")
                if ja == jb:
                    problems.append(f"body bytes differ (key order/formatting):\n  rails={a[2][:300]!r}\n  rust ={b[2][:300]!r}")
                else:
                    problems.append(f"body differs:\n  rails={a[2][:400]!r}\n  rust ={b[2][:400]!r}")
            except ValueError:
                problems.append(f"raw body differs:\n  rails={a[2][:300]!r}\n  rust ={b[2][:300]!r}")
    return problems


def main():
    s = seed()
    tok = s["tokens"]
    c = s["course_id"]
    sec1 = s["sec1_id"]
    a1, a2, a3 = s["a1_id"], s["a2_id"], s["a3_id"]
    a_ckpt = s["a_ckpt_id"]
    c_alloc, a_pr_parent = s["course_alloc_id"], s["a_pr_parent_id"]
    u1, u2, u3 = s["student1_id"], s["student2_id"], s["student3_id"]
    s1, s2_1 = s["s1_id"], s["s2_1_id"]
    anon_s2_1 = s["s2_1_anon_id"]

    read_cases = [
        # --- for_students ---
        ("teacher", f"/api/v1/courses/{c}/students/submissions?student_ids[]=all"),
        ("teacher", f"/api/v1/courses/{c}/students/submissions?student_ids[]={u1}&assignment_ids[]={a1}"),
        ("teacher", f"/api/v1/courses/{c}/students/submissions?student_ids[]=all&include[]=submission_comments&include[]=rubric_assessment"),
        ("teacher", f"/api/v1/courses/{c}/students/submissions?student_ids[]=all&include[]=submission_html_comments&include[]=full_rubric_assessment"),
        ("teacher", f"/api/v1/courses/{c}/students/submissions?student_ids[]=all&include[]=submission_history&include[]=user&include[]=assignment"),
        ("teacher", f"/api/v1/courses/{c}/students/submissions?student_ids[]=all&include[]=course&include[]=visibility&include[]=group"),
        ("teacher", f"/api/v1/courses/{c}/students/submissions?student_ids[]=all&grouped=true&include[]=total_scores&include[]=submission_comments"),
        ("teacher", f"/api/v1/courses/{c}/students/submissions?student_ids[]=all&order=graded_at&order_direction=descending&per_page=50"),
        ("teacher", f"/api/v1/courses/{c}/students/submissions?student_ids[]=all&workflow_state=graded"),
        ("teacher", f"/api/v1/courses/{c}/students/submissions?student_ids[]=all&enrollment_state=active"),
        ("teacher", f"/api/v1/courses/{c}/students/submissions?student_ids[]=all&enrollment_state=active&state_based_on_date=false"),
        ("teacher", f"/api/v1/courses/{c}/students/submissions?student_ids[]=all&enrollment_state=bogus"),
        ("teacher", f"/api/v1/courses/{c}/students/submissions?student_ids[]=all&submitted_since=2020-01-01T00:00:00Z"),
        ("teacher", f"/api/v1/courses/{c}/students/submissions?student_ids[]=all&submitted_since=notadate"),
        ("teacher", f"/api/v1/courses/{c}/students/submissions?student_ids[]=all&graded_since=2020-01-01T00:00:00Z"),
        ("teacher", f"/api/v1/courses/{c}/students/submissions?student_ids[]=all&graded_since=notadate"),
        ("teacher", f"/api/v1/courses/{c}/students/submissions?student_ids[]=all&assignment_ids[]=999999"),
        ("teacher", f"/api/v1/courses/{c}/students/submissions?student_ids[]=all&post_to_sis=true"),
        ("teacher", f"/api/v1/sections/{sec1}/students/submissions?student_ids[]=all"),
        ("student1", f"/api/v1/courses/{c}/students/submissions"),
        ("student1", f"/api/v1/courses/{c}/students/submissions?student_ids[]=self&include[]=submission_comments"),
        ("student1", f"/api/v1/courses/{c}/students/submissions?student_ids[]={u2}"),
        ("observer", f"/api/v1/courses/{c}/students/submissions?student_ids[]=all"),
        ("observer", f"/api/v1/courses/{c}/students/submissions?student_ids[]={u2}"),
        ("admin", f"/api/v1/courses/{c}/students/submissions?student_ids[]=all"),
        (None, f"/api/v1/courses/{c}/students/submissions"),
        # --- index ---
        ("teacher", f"/api/v1/courses/{c}/assignments/{a1}/submissions"),
        ("teacher", f"/api/v1/courses/{c}/assignments/{a1}/submissions?include[]=submission_comments&include[]=user"),
        ("teacher", f"/api/v1/courses/{c}/assignments/{a1}/submissions?include[]=visibility"),
        ("teacher", f"/api/v1/sections/{sec1}/assignments/{a1}/submissions"),
        ("student1", f"/api/v1/courses/{c}/assignments/{a1}/submissions"),
        ("teacher", f"/api/v1/courses/{c}/assignments/999999/submissions"),
        # --- show & show_anonymous ---
        ("teacher", f"/api/v1/courses/{c}/assignments/{a1}/submissions/{u1}"),
        ("teacher", f"/api/v1/courses/{c}/assignments/{a1}/submissions/{u1}?include[]=submission_comments&include[]=rubric_assessment&include[]=submission_history"),
        ("teacher", f"/api/v1/courses/{c}/assignments/{a1}/submissions/{u1}?include[]=full_rubric_assessment&include[]=visibility&include[]=user"),
        ("teacher", f"/api/v1/sections/{sec1}/assignments/{a1}/submissions/{u1}"),
        ("teacher", f"/api/v1/sections/{sec1}/assignments/{a1}/submissions/{u2}"),
        ("student1", f"/api/v1/courses/{c}/assignments/{a1}/submissions/{u1}?include[]=submission_comments"),
        ("student1", f"/api/v1/courses/{c}/assignments/{a1}/submissions/self"),
        ("student1", f"/api/v1/courses/{c}/assignments/{a1}/submissions/{u2}"),
        ("observer", f"/api/v1/courses/{c}/assignments/{a1}/submissions/{u1}"),
        ("admin", f"/api/v1/courses/{c}/assignments/{a2}/anonymous_submissions/{anon_s2_1}"),
        ("admin", f"/api/v1/courses/{c}/assignments/{a2}/anonymous_submissions/nope"),
        # --- gradeable_students & multiple_gradeable_students ---
        ("teacher", f"/api/v1/courses/{c}/assignments/{a1}/gradeable_students"),
        ("teacher", f"/api/v1/courses/{c}/assignments/{a1}/gradeable_students?sort=name&order=asc"),
        ("teacher", f"/api/v1/courses/{c}/assignments/{a1}/gradeable_students?sort=name&order=desc"),
        ("teacher", f"/api/v1/courses/{c}/assignments/{a2}/gradeable_students?allow_new_anonymous_id=true"),
        ("student1", f"/api/v1/courses/{c}/assignments/{a1}/gradeable_students"),
        ("teacher", f"/api/v1/courses/{c}/assignments/gradeable_students?assignment_ids[]={a1}&assignment_ids[]={a2}"),
        ("student1", f"/api/v1/courses/{c}/assignments/gradeable_students?assignment_ids[]={a1}"),
        # --- submission_summary ---
        ("teacher", f"/api/v1/courses/{c}/assignments/{a1}/submission_summary"),
        ("teacher", f"/api/v1/courses/{c}/assignments/{a1}/submission_summary?include_deactivated=true"),
        ("teacher", f"/api/v1/sections/{sec1}/assignments/{a1}/submission_summary"),
        ("student1", f"/api/v1/courses/{c}/assignments/{a1}/submission_summary"),
        ("teacher", f"/api/v1/courses/{c}/assignments/999999/submission_summary"),
        # --- peer_reviews#index ---
        ("teacher", f"/api/v1/courses/{c}/assignments/{a2}/peer_reviews"),
        ("teacher", f"/api/v1/courses/{c}/assignments/{a2}/peer_reviews?include[]=user&include[]=submission_comments"),
        ("teacher", f"/api/v1/sections/{sec1}/assignments/{a2}/peer_reviews"),
        ("teacher", f"/api/v1/sections/sis_section_id:sec1-sis-parity/students/submissions?student_ids[]=all"),
        ("teacher", f"/api/v1/sections/sis_section_id:sec1-sis-parity/assignments/{a1}/submissions"),
        ("teacher", f"/api/v1/courses/{c}/assignments/{a2}/submissions/{s2_1}/peer_reviews?include[]=user"),
        ("student1", f"/api/v1/courses/{c}/assignments/{a2}/peer_reviews?include[]=user"),
        ("student1", f"/api/v1/courses/{c}/assignments/{a3}/peer_reviews?include[]=user"),
        ("teacher", f"/api/v1/courses/{c}/assignments/{a3}/peer_reviews?include[]=user"),
        # --- read state GETs ---
        ("student1", f"/api/v1/courses/{c}/assignments/{a1}/submissions/{u1}/document_annotations/read"),
        ("student2", f"/api/v1/courses/{c}/assignments/{a1}/submissions/{u1}/document_annotations/read"),
        ("teacher", f"/api/v1/courses/{c}/assignments/{a1}/submissions/{u1}/document_annotations/read"),
        ("student1", f"/api/v1/courses/{c}/assignments/{a1}/submissions/{u1}/rubric_assessments/read"),
        ("student1", f"/api/v1/courses/{c}/assignments/{a1}/submissions/{u1}/rubric_comments/read"),
        ("student2", f"/api/v1/courses/{c}/assignments/{a1}/submissions/{u1}/rubric_assessments/read"),
        # --- checkpointed discussions & discussion_entries ---
        ("teacher", f"/api/v1/courses/{c}/assignments/{a_ckpt}/submissions/{u1}?include[]=sub_assignment_submissions&include[]=discussion_entries"),
        ("student1", f"/api/v1/courses/{c}/assignments/{a_ckpt}/submissions/{u1}?include[]=sub_assignment_submissions&include[]=discussion_entries"),
        ("teacher", f"/api/v1/courses/{c}/students/submissions?student_ids[]=all&assignment_ids[]={a_ckpt}&include[]=sub_assignment_submissions&include[]=discussion_entries"),
        ("teacher", f"/api/v1/courses/{c}/assignments/{a_ckpt}/submissions?include[]=sub_assignment_submissions"),
        # --- peer_review_submissions include ---
        ("teacher", f"/api/v1/courses/{c_alloc}/assignments/{a_pr_parent}/submissions/{u1}?include[]=peer_review_submissions"),
        ("student1", f"/api/v1/courses/{c_alloc}/assignments/{a_pr_parent}/submissions/{u1}?include[]=peer_review_submissions"),
        ("teacher", f"/api/v1/courses/{c_alloc}/students/submissions?student_ids[]=all&assignment_ids[]={a_pr_parent}&include[]=peer_review_submissions"),
    ]

    same_r = diff_r = 0
    for who, path in read_cases:
        token = tok.get(who) if who else None
        # Rails SQL omits a secondary ORDER BY on three read endpoints:
        # 1) `order=graded_at&order_direction=descending` (`ORDER BY graded_at desc nulls last` -> NULL rows unordered)
        # 2) `multiple_gradeable_students` (`AssignmentVisibilityService` UNION -> per-user `assignment_ids` unordered)
        # 3) `grouped=true` (per-student `submissions` array comes from unordered SQL `WHERE ...`)
        norm = None
        if "order=graded_at&order_direction=descending" in path:
            def norm(arr):
                if not isinstance(arr, list):
                    return arr
                return sorted(arr, key=lambda x: (x.get("graded_at") is None, x.get("graded_at") or "", str(x.get("id"))))
        elif "grouped=true" in path:
            def norm(arr):
                if not isinstance(arr, list):
                    return arr
                out = []
                for item in arr:
                    d = dict(item)
                    if isinstance(d.get("submissions"), list):
                        d["submissions"] = sorted(d["submissions"], key=lambda s: str(s.get("id")))
                    out.append(d)
                return out
        elif "include[]=sub_assignment_submissions" in path:
            def norm(val):
                def fix(obj):
                    if isinstance(obj, dict):
                        d = dict(obj)
                        if isinstance(d.get("sub_assignment_submissions"), list):
                            d["sub_assignment_submissions"] = sorted(
                                d["sub_assignment_submissions"], key=lambda s: str(s.get("id"))
                            )
                        return d
                    return obj
                return [fix(x) for x in val] if isinstance(val, list) else fix(val)
        elif "/assignments/gradeable_students?" in path:
            def norm(arr):
                if not isinstance(arr, list):
                    return arr
                out = []
                for item in arr:
                    d = dict(item)
                    if isinstance(d.get("assignment_ids"), list):
                        d["assignment_ids"] = sorted(d["assignment_ids"], key=str)
                    out.append(d)
                return out
        for extra in [None, {"Accept": "application/json+canvas-string-ids"}]:
            a = req(RAILS_URL, "GET", path, token, extra=extra)
            b = req(RUST_URL, "GET", path, token, extra=extra)
            if who is not None and (a[0] == 401 or b[0] == 401):
                raise RuntimeError(f"Unexpected 401 for authenticated {who} GET {path}: rails={a[0]} rust={b[0]}")
            problems = compare(f"GET {who} {path}", a, b, normalize=norm)
            if "etag" in b[1]:
                c304 = req(RUST_URL, "GET", path, token, extra={**(extra or {}), "If-None-Match": b[1]["etag"]})
                if c304[0] != 304:
                    problems.append(f"If-None-Match gave {c304[0]}")
            if problems:
                diff_r += 1
                print(f"READ DIFF: GET {who} {path} {extra or ''}\n  " + "\n  ".join(problems))
            else:
                same_r += 1

    print(f"READS: {same_r} identical, {diff_r} differ")

    # --- Write parity tests (re-seed before Rails and before Rust for identical DB state) ---
    write_tests = [
        ("mark_doc_annotations_read", "PUT", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a1_id']}/submissions/{x['student1_id']}/document_annotations/read", "student1", {}, None),
        ("mark_doc_annotations_read_403", "PUT", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a1_id']}/submissions/{x['student1_id']}/document_annotations/read", "student2", {}, None),
        ("mark_rubric_read", "PUT", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a1_id']}/submissions/{x['student1_id']}/rubric_assessments/read", "student1", {}, None),
        ("mark_item_read_grade", "PUT", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a1_id']}/submissions/{x['student1_id']}/read/grade", "student1", {}, None),
        ("mark_item_read_comment", "PUT", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a1_id']}/submissions/{x['student1_id']}/read/comment", "student1", {}, None),
        ("mark_item_read_403", "PUT", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a1_id']}/submissions/{x['student1_id']}/read/grade", "student2", {}, None),
        ("mark_sub_read", "PUT", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a1_id']}/submissions/{x['student1_id']}/read", "student1", {}, None),
        ("mark_sub_unread", "DELETE", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a1_id']}/submissions/{x['student1_id']}/read", "student1", {}, None),
        ("bulk_mark_read", "PUT", lambda x: f"/api/v1/courses/{x['course_id']}/submissions/bulk_mark_read", "student1", {"submissionIds[]": lambda x: str(x["s1_id"])}, None),
        ("clear_unread_403", "PUT", lambda x: f"/api/v1/courses/{x['course_id']}/submissions/{x['student1_id']}/clear_unread", "teacher", {}, None),
        ("peer_review_destroy", "DELETE", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a2_id']}/submissions/{x['s2_1_id']}/peer_reviews", "teacher", {"user_id": lambda x: str(x["student2_id"])}, None),
        ("peer_review_destroy_400", "DELETE", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a2_id']}/submissions/{x['s2_1_id']}/peer_reviews", "teacher", {"user_id": lambda x: str(x["student1_id"])}, None),
        ("peer_review_create_self_400", "POST", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a2_id']}/submissions/{x['s2_1_id']}/peer_reviews", "teacher", {"user_id": lambda x: str(x["student1_id"])}, None),
        ("peer_review_create_403", "POST", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a2_id']}/submissions/{x['s2_1_id']}/peer_reviews", "student1", {"user_id": lambda x: str(x["student2_id"])}, None),
        ("peer_review_allocate_flag_off_403", "POST", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a2_id']}/allocate", "student1", {}, None),
        ("sub_create_file_bad_ext_400", "POST", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a1_id']}/submissions/{x['student1_id']}/files", "student1", {"name": "bad.exe"}, None),
        ("sub_create_file_no_ext_400", "POST", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a1_id']}/submissions/{x['student1_id']}/files", "student1", {"name": "noext"}, None),
        ("sub_create_file_preflight", "POST", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a1_id']}/submissions/{x['student1_id']}/files", "student1", {"name": "paper.txt", "size": "12", "content_type": "text/plain"}, norm_upload),
        ("comment_create_file_preflight", "POST", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a1_id']}/submissions/{x['student1_id']}/comments/files", "teacher", {"name": "note.txt", "size": "10", "content_type": "text/plain"}, norm_upload),
        ("comment_api_update", "PUT", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a1_id']}/submissions/{x['student1_id']}/comments/{x['c1_id']}", "teacher", {"comment": "Updated comment!"}, lambda o: {k: ("TS" if k == "edited_at" and v else v) for k, v in o.items()}),
        ("comment_api_update_403", "PUT", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a1_id']}/submissions/{x['student1_id']}/comments/{x['c1_id']}", "student1", {"comment": "Nope"}, None),
        ("comment_api_destroy", "DELETE", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a1_id']}/submissions/{x['student1_id']}/comments/{x['c1_id']}", "teacher", {}, None),
        ("comment_api_destroy_403", "DELETE", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a1_id']}/submissions/{x['student1_id']}/comments/{x['c1_id']}", "student1", {}, None),
        ("peer_review_create_ok", "POST", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a2_id']}/submissions/{x['s2_2_id']}/peer_reviews", "teacher", {"user_id": lambda x: str(x["student1_id"])}, lambda o: {k: ("<new_id>" if k == "id" else v) for k, v in o.items()}),
        ("bulk_update_ok", "POST", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a1_id']}/submissions/update_grades", "teacher", lambda x: {f"grade_data[{x['student1_id']}][posted_grade]": "19"}, lambda o: {k: ("<prog_id>" if k == "id" else ("<prog_url>" if k == "url" else v)) for k, v in o.items()}),
        ("bulk_update_403", "POST", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a1_id']}/submissions/update_grades", "student1", lambda x: {f"grade_data[{x['student1_id']}][posted_grade]": "19"}, None),
        ("bulk_update_missing_400", "POST", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a1_id']}/submissions/update_grades", "teacher", {}, None),
        ("sub_update_comment_teacher", "PUT", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a1_id']}/submissions/{x['student1_id']}", "teacher", {"comment[text_comment]": "Nice work!"}, lambda o: {**o, "submission_comments": [{**c, "id": "<cid>"} for c in o.get("submission_comments", [])]} if isinstance(o, dict) else o),
        ("sub_update_comment_student", "PUT", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a1_id']}/submissions/{x['student1_id']}", "student1", {"comment[text_comment]": "Question here"}, lambda o: {**o, "submission_comments": [{**c, "id": "<cid>"} for c in o.get("submission_comments", [])]} if isinstance(o, dict) else o),
        ("sub_update_grade_403", "PUT", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a1_id']}/submissions/{x['student1_id']}", "student1", {"submission[posted_grade]": "20"}, None),
        ("sub_update_grade_excuse_400", "PUT", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a1_id']}/submissions/{x['student1_id']}", "teacher", {"submission[posted_grade]": "20", "submission[excuse]": "true"}, None),
        ("sub_update_sticker", "PUT", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a1_id']}/submissions/{x['student1_id']}", "teacher", {"submission[sticker]": "apple"}, None),
        ("peer_review_allocate_ok", "POST", lambda x: f"/api/v1/courses/{x['course_alloc_id']}/assignments/{x['a_alloc_id']}/allocate", "student1", {}, lambda o: [{**r, "id": "<ar_id>", "asset_id": "<asset_id>"} for r in o] if isinstance(o, list) else o),
        ("peer_review_allocate_teacher_403", "POST", lambda x: f"/api/v1/courses/{x['course_alloc_id']}/assignments/{x['a_alloc_id']}/allocate", "teacher", {}, None),
        ("sub_update_draft_comment_teacher_403", "PUT", lambda x: f"/api/v1/courses/{x['course_alloc_id']}/assignments/{x['a_draft_id']}/submissions/{x['student1_id']}", "teacher", {"comment[text_comment]": "Draft comment"}, None),
        ("sub_update_draft_comment_student_403", "PUT", lambda x: f"/api/v1/courses/{x['course_alloc_id']}/assignments/{x['a_draft_id']}/submissions/{x['student1_id']}", "student1", {"comment[text_comment]": "Draft comment"}, None),
        ("sub_update_anon_pr_sub_grade", "PUT", lambda x: f"/api/v1/courses/{x['course_alloc_id']}/assignments/{x['a_pr_sub_id']}/anonymous_submissions/{x['s_pr_sub_anon_id']}.json", "teacher", {"submission[posted_grade]": "8"}, None),
        # --- _method override POST routes & trailing-slash PUT ---
        ("method_override_read_comment", "POST", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a1_id']}/submissions/{x['student1_id']}/read/comment", "student1", {"_method": "put"}, None),
        ("method_override_read_rubric", "POST", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a1_id']}/submissions/{x['student1_id']}/read/rubric", "student1", {"_method": "put"}, None),
        ("method_override_reassign_ok", "POST", lambda x: f"/courses/{x['course_id']}/assignments/{x['a1_id']}/submissions/{x['student1_id']}/reassign", "teacher", {"_method": "put"}, None),
        ("method_override_reassign_403", "POST", lambda x: f"/courses/{x['course_id']}/assignments/{x['a1_id']}/submissions/{x['student1_id']}/reassign", "student1", {"_method": "put"}, None),
        ("method_override_comment_destroy", "POST", lambda x: f"/submission_comments/{x['c1_id']}", "teacher", {"_method": "delete"}, None),
        ("method_override_comment_destroy_403", "POST", lambda x: f"/submission_comments/{x['c1_id']}", "student1", {"_method": "delete"}, None),
        ("sub_update_trailing_slash", "PUT", lambda x: f"/api/v1/courses/{x['course_id']}/assignments/{x['a1_id']}/submissions/{x['student1_id']}/", "teacher", {"comment[text_comment]": "Trailing slash ok"}, lambda o: {**o, "submission_comments": [{**c, "id": "<cid>"} for c in o.get("submission_comments", [])]} if isinstance(o, dict) else o),
    ]

    same_w = diff_w = 0
    for name, method, path_fn, who, data_spec, norm in write_tests:
        sx = seed()
        pa = path_fn(sx)
        is_web = not pa.startswith("/api/")
        extra_a = {"Accept": "application/json", "X-Canvas-Test-Pseudonym": str(sx["pseudonyms"][who])} if is_web else None
        tok_a = None if is_web else sx["tokens"][who]
        d_a = data_spec(sx) if callable(data_spec) else {k: (v(sx) if callable(v) else v) for k, v in data_spec.items()}
        a = req(RAILS_URL, method, pa, tok_a, data=d_a, extra=extra_a)

        sy = seed()
        pb = path_fn(sy)
        extra_b = {"Accept": "application/json", "X-Canvas-Test-Pseudonym": str(sy["pseudonyms"][who])} if is_web else None
        tok_b = None if is_web else sy["tokens"][who]
        d_b = data_spec(sy) if callable(data_spec) else {k: (v(sy) if callable(v) else v) for k, v in data_spec.items()}
        b = req(RUST_URL, method, pb, tok_b, data=d_b, extra=extra_b)
        if a[0] == 401 or b[0] == 401:
            raise RuntimeError(f"Unexpected 401 for write {name}: rails={a[0]} rust={b[0]}")

        # Normalize generated IDs across separate seeds
        def norm_ids(val, base_seed):
            by_int = {base_seed[k]: f"<{k}>" for k in ID_KEYS if base_seed.get(k) is not None}
            by_str = [(str(base_seed[k]), f"<{k}>") for k in ID_KEYS if base_seed.get(k) is not None]

            def walk(x, key=None):
                if isinstance(x, bool) or x is None:
                    return x
                if isinstance(x, int):
                    if key in ("size", "attempt", "seconds_late", "points_possible", "position"):
                        return x
                    return by_int.get(x, x)
                if isinstance(x, str):
                    s = x
                    for old, new in by_str:
                        s = s.replace(old, new)
                    return s
                if isinstance(x, list):
                    return [walk(i) for i in x]
                if isinstance(x, dict):
                    d = {}
                    for k, v in x.items():
                        if k in ("created_at", "updated_at", "edited_at", "submitted_at", "graded_at", "posted_at", "cached_due_date", "modified_at") and v:
                            d[k] = "<ts>"
                        elif k == "avatar_path" and isinstance(v, str) and v.startswith("/images/users/"):
                            d[k] = "/images/users/<avatar>"
                        elif k == "anonymous_id" and isinstance(v, str):
                            d[k] = "<anon>"
                        elif k == "uuid" and isinstance(v, str):
                            d[k] = "<uuid>"
                        else:
                            d[k] = walk(v, k)
                    return d
                return x
            return walk(val)

        def make_norm(base_seed):
            def _f(o):
                o = norm(o) if norm else o
                return norm_ids(o, base_seed)
            return _f

        problems = []
        if a[0] != b[0]:
            problems.append(f"status rails={a[0]} rust={b[0]}")
        for h in HEADERS:
            if a[1].get(h) != b[1].get(h):
                problems.append(f"header {h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}")
        try:
            ja = make_norm(sx)(json.loads(a[2] or b"null"))
            jb = make_norm(sy)(json.loads(b[2] or b"null"))
        except ValueError:
            ja = a[2].decode("utf-8", "replace")
            jb = b[2].decode("utf-8", "replace")
        if ja != jb:
            problems.append(f"body differs:\n  rails={ja}\n  rust ={jb}")
        if problems:
            diff_w += 1
            print(f"WRITE DIFF [{name}]:\n  " + "\n  ".join(problems))
        else:
            same_w += 1

    print(f"WRITES: {same_w} identical, {diff_w} differ")
    print(f"TOTAL: {same_r + same_w} identical, {diff_r + diff_w} differ")
    sys.exit(1 if (diff_r + diff_w) > 0 else 0)


if __name__ == "__main__":
    main()
