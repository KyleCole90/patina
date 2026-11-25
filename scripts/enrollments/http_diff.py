#!/usr/bin/env python3
"""Gate 1 HTTP parity for route group `enrollments`.
Modes:
  reads: sends read + write-error requests to Rust and Rails on the same DB state
         and diffs status, headers, ETag presence/304, and exact body bytes.
  writes-run TARGET_URL SETUP_JSON OUT_JSON:
         executes a deterministic sequence of mutating writes against TARGET_URL
         and writes status, headers, and parsed/raw responses to OUT_JSON.
  writes-diff RAILS_JSON RUST_JSON RAILS_DB_JSON RUST_DB_JSON:
         normalizes volatile IDs/timestamps and diffs both responses and final DB rows.
"""
import json, re, sys, urllib.request, urllib.error, urllib.parse

HEADERS = ["content-type", "link", "cache-control", "pragma", "www-authenticate"]

def send(base, s, method, path, who=None, body=None, content_type=None, extra=None, session=False):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "application/json"}
    if who:
        if session:
            h["X-Canvas-Test-Pseudonym"] = str(s["pseudonyms"][who])
        else:
            h["Authorization"] = "Bearer " + s["tokens"][who]
    data = None
    if body is not None:
        if content_type == "application/json":
            data = json.dumps(body).encode()
            h["Content-Type"] = "application/json"
        else:
            data = body.encode() if isinstance(body, str) else urllib.parse.urlencode(body, doseq=True).encode()
            h["Content-Type"] = "application/x-www-form-urlencoded"
    if extra:
        h.update(extra)
    req = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()

def compare_read(a, b):
    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails={a[0]} rust={b[0]}")
    for h in HEADERS:
        if a[1].get(h) != b[1].get(h):
            problems.append(f"{h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}")
    if ("etag" in a[1]) != ("etag" in b[1]):
        problems.append(f"etag presence: rails={a[1].get('etag')!r} rust={b[1].get('etag')!r}")
    if a[2] != b[2]:
        # Rails' `update_enrollment_last_activity_at` touches `last_activity_at` on the first
        # request from an enrolled user; ignore `last_activity_at` value differences only.
        la_re = rb'"last_activity_at":(?:null|"[^"]*")'
        if re.sub(la_re, b'"last_activity_at":"<LA>"', a[2]) != re.sub(la_re, b'"last_activity_at":"<LA>"', b[2]):
            problems.append(f"body differs:\n    rails: {a[2][:500]!r}\n    rust : {b[2][:500]!r}")
    return problems

def run_reads(rails, rust, s):
    c1, c2 = s["course1_id"], s["course2_id"]
    s1a, s1b, se, s2 = s["sec1a_id"], s["sec1b_id"], s["sec_empty_id"], s["sec2_id"]
    root, sub = s["root_id"], s["sub_id"]
    t1 = s["term1_id"]
    u_t, u_s1, u_out = s["teacher_id"], s["student1_id"], s["outsider_id"]

    reads = []
    # 1. Sections index & show
    for who in ["admin", "teacher", "student1", "outsider", None]:
        reads += [
            (who, False, f"/api/v1/courses/{c1}/sections"),
            (who, False, f"/api/v1/courses/{c1}/sections.json?per_page=1"),
            (who, False, f"/api/v1/courses/{c1}/sections?all=true"),
            (who, False, f"/api/v1/courses/{c1}/sections?search_term=Alpha"),
            (who, False, f"/api/v1/courses/{c1}/sections?search_term=a"),
            (who, False, f"/api/v1/courses/{c1}/sections?include[]=total_students&include[]=user_count&include[]=permissions"),
            (who, False, f"/api/v1/courses/{c1}/sections?include[]=students&include[]=enrollments"),
            (who, False, f"/api/v1/courses/{c1}/sections/{s1a}"),
            (who, False, f"/api/v1/courses/{c1}/sections/sis_section_id:SEC-A"),
            (who, False, f"/api/v1/courses/{c1}/sections/{s2}"),
            (who, False, f"/api/v1/sections/{s1a}"),
            (who, False, f"/api/v1/sections/sis_section_id:SEC-A"),
            (who, False, f"/api/v1/sections/sis_integration_id:INT-A"),
            (who, False, f"/api/v1/sections/{s1a}?include[]=total_students"),
            # Non-API session-authenticated endpoints
            (who, True, f"/courses/{c1}/sections/user_count?exclude[]=section_{s1b}&search="),
            (who, True, f"/courses/{c1}/sections/user_count?search=Alpha"),
        ]
    reads += [
        ("outsider", True, f"/courses/{c1}/sections/{s1a}/crosslist/confirm/{c2}"),
        ("admin", True, f"/courses/{c1}/sections/{s1a}/crosslist/confirm/999999"),
        ("admin", True, f"/courses/{c1}/sections/{s1a}/crosslist/confirm/{c2}"),
    ]

    # 2. Terms index & show
    for who in ["admin", "sub_admin", "teacher", "student1", "outsider", None]:
        reads += [
            (who, False, f"/api/v1/accounts/{root}/terms"),
            (who, False, f"/api/v1/accounts/{root}/terms?workflow_state=deleted"),
            (who, False, f"/api/v1/accounts/{root}/terms?workflow_state=all&per_page=2"),
            (who, False, f"/api/v1/accounts/{root}/terms?workflow_state[]=bogus"),
            (who, False, f"/api/v1/accounts/{root}/terms?include[]=overrides&include[]=course_count"),
            (who, False, f"/api/v1/accounts/{root}/terms?subaccount_id={sub}&per_page=10"),
            (who, False, f"/api/v1/accounts/{root}/terms?term_name=Fall"),
            (who, False, f"/api/v1/accounts/{sub}/terms"),
            (who, False, f"/api/v1/accounts/{root}/terms/{t1}"),
            (who, False, f"/api/v1/accounts/{root}/terms/sis_term_id:FALL26"),
            (who, False, f"/api/v1/accounts/{sub}/terms/{t1}"),
        ]

    # 3. Enrollments index & show
    for who in ["admin", "teacher", "student1", "observer", "outsider", None]:
        reads += [
            (who, False, f"/api/v1/courses/{c1}/enrollments"),
            (who, False, f"/api/v1/courses/{c1}/enrollments?per_page=2"),
            (who, False, f"/api/v1/courses/{c1}/enrollments?type[]=StudentEnrollment"),
            (who, False, f"/api/v1/courses/{c1}/enrollments?state[]=active&state[]=invited"),
            (who, False, f"/api/v1/courses/{c1}/enrollments?include[]=can_be_removed&include[]=locked&include[]=observed_users"),
            (who, False, f"/api/v1/courses/{c1}/enrollments?user_id={u_s1}"),
            (who, False, f"/api/v1/sections/{s1a}/enrollments?include[]=can_be_removed&per_page=10"),
            (who, False, f"/api/v1/sections/{s1b}/enrollments?state=invited"),
            (who, False, f"/api/v1/users/{u_s1}/enrollments"),
            (who, False, f"/api/v1/users/self/enrollments?state[]=active&state[]=invited"),
            (who, False, f"/api/v1/users/self/enrollments?state[]=bogus"),
            (who, False, f"/api/v1/users/{u_s1}/enrollments?enrollment_term_id={t1}"),
            (who, False, f"/api/v1/accounts/{root}/enrollments/{s['e_s1_id']}"),
            (who, False, f"/api/v1/accounts/{sub}/enrollments/{s['e_s1_id']}"),
            (who, False, f"/api/v1/accounts/{sub}/enrollments/{s['e_inactive_id']}"),
        ]
    reads += [
        ("admin", False, f"/api/v1/courses/{c1}/enrollments?include[]=group_ids"),
        ("admin", False, f"/api/v1/users/{s['observer_id']}/enrollments?include[]=observed_users"),
        ("observer", False, f"/api/v1/users/{s['observer_id']}/enrollments?include[]=observed_users"),
        ("outsider", False, f"/api/v1/users/{s['observer_id']}/enrollments?include[]=observed_users"),
        ("admin", False, f"/api/v1/courses/{c1}/enrollments?sis_section_id=SEC-A"),
        ("student1", False, f"/api/v1/courses/{c1}/enrollments?sis_section_id=SEC-A"),
        ("teacher", False, f"/api/v1/courses/{s['course_ovr_id']}/enrollments"),
        ("student1", False, f"/api/v1/courses/{s['course_ovr_id']}/enrollments"),
        ("teacher", False, f"/api/v1/courses/{s['course_ovr_id']}/enrollments?grading_period_id={s['gp1_id']}"),
        ("student1", False, f"/api/v1/courses/{s['course_ovr_id']}/enrollments?grading_period_id={s['gp1_id']}"),
        ("teacher", False, f"/api/v1/courses/{s['course_ovr_id']}/enrollments?grading_period_id=999999"),
        ("admin", False, f"/api/v1/users/{s['student2_id']}/enrollments?temporary_enrollments_for_recipient=true&include[]=temporary_enrollment_providers"),
        ("admin", False, f"/api/v1/users/{u_t}/enrollments?temporary_enrollment_recipients_for_provider=true"),
        ("admin", False, f"/api/v1/courses/{s['course3_id']}/enrollments?include[]=temporary_enrollment_providers"),
    ]

    # 4. Temporary enrollment status & pairings
    for who in ["admin", "teacher", "student1", None]:
        reads += [
            (who, False, f"/api/v1/users/{u_t}/temporary_enrollment_status"),
            (who, False, f"/api/v1/users/{u_s1}/temporary_enrollment_status?account_id={root}"),
            (who, False, f"/api/v1/temporary_enrollment_status?user_ids[]={u_t}&user_ids[]={u_s1}&limit=10"),
            (who, False, f"/api/v1/temporary_enrollment_status"),
            (who, False, f"/api/v1/accounts/{root}/temporary_enrollment_pairings/{s['pairing_id']}"),
        ]

    same = diffs = 0
    for who, sess, path in reads:
        for extra in [None, {"Accept": "application/json+canvas-string-ids"}]:
            # Query Rust first so Rails' last_activity_at DB update doesn't skew Rust.
            b = send(rust, s, "GET", path, who, extra=extra, session=sess)
            a = send(rails, s, "GET", path, who, extra=extra, session=sess)
            # bulk_temporary_enrollment_status queries `User.where(id: user_ids)` without
            # ORDER BY, so top-level user-id map keys are in arbitrary Postgres heap order.
            if path.startswith("/api/v1/temporary_enrollment_status") and a[0] == 200 and b[0] == 200:
                a = (a[0], a[1], json.dumps(json.loads(a[2]), sort_keys=True, separators=(",", ":")).encode())
                b = (b[0], b[1], json.dumps(json.loads(b[2]), sort_keys=True, separators=(",", ":")).encode())
            probs = compare_read(a, b)
            if probs:
                diffs += 1
                print(f"READ DIFF GET who={who} sess={sess} {path} extra={extra}\n  " + "\n  ".join(probs))
            else:
                same += 1

    # ETag 304 conditional GET check
    for path in [f"/api/v1/courses/{c1}/sections", f"/api/v1/accounts/{root}/terms", f"/api/v1/courses/{c1}/enrollments"]:
        b1 = send(rust, s, "GET", path, "admin")
        a1 = send(rails, s, "GET", path, "admin")
        if "etag" in b1[1] and "etag" in a1[1]:
            b304 = send(rust, s, "GET", path, "admin", extra={"If-None-Match": b1[1]["etag"]})
            a304 = send(rails, s, "GET", path, "admin", extra={"If-None-Match": a1[1]["etag"]})
            if b304[0] == a304[0] == 304 and b304[2] == a304[2] == b"":
                same += 1
            else:
                diffs += 1
                print(f"ETAG 304 DIFF {path}: rails={a304[0]} rust={b304[0]}")

    # Bookmark pagination page 2 check
    first_b = send(rust, s, "GET", f"/api/v1/courses/{c1}/enrollments?per_page=1", "admin")
    first_a = send(rails, s, "GET", f"/api/v1/courses/{c1}/enrollments?per_page=1", "admin")
    m = re.search(r'<http://[^/]+([^>]+)>; rel="next"', first_b[1].get("link", ""))
    if m:
        next_path = m.group(1)
        b2 = send(rust, s, "GET", next_path, "admin")
        a2 = send(rails, s, "GET", next_path, "admin")
        probs = compare_read(a2, b2)
        if probs:
            diffs += 1
            print(f"BOOKMARK PAGE 2 DIFF {next_path}\n  " + "\n  ".join(probs))
        else:
            same += 1

    # 5. Error-path write parity (non-mutating)
    write_errors = [
        ("POST", f"/api/v1/courses/{c1}/sections", "student1", {"course_section": {"name": "Nope"}}),
        ("POST", f"/api/v1/courses/{c1}/sections", "admin", {"course_section": {"name": "Dup", "sis_section_id": "SEC-A"}}),
        ("PUT", f"/api/v1/sections/{s1a}", "teacher", {"course_section": {"name": "X", "sis_section_id": "NEWSIS"}}),
        ("PUT", f"/api/v1/sections/{s1a}", "student1", {"course_section": {"name": "X"}}),
        ("DELETE", f"/api/v1/sections/{s1a}", "teacher", None),
        ("DELETE", f"/api/v1/sections/{se}", "student1", None),
        ("DELETE", f"/api/v1/sections/{s1a}/crosslist", "admin", None),
        ("POST", f"/api/v1/accounts/{root}/terms", "sub_admin", {"enrollment_term": {"name": "Nope"}}),
        ("POST", f"/api/v1/accounts/{root}/terms", "admin", {"enrollment_term": {"name": "Bad", "sis_term_id": "FALL26"}}),
        ("PUT", f"/api/v1/accounts/{root}/terms/{t1}", "admin", {"enrollment_term": {"start_at": "2026-05-10T00:00:00Z", "end_at": "2026-05-01T00:00:00Z"}}),
        ("PUT", f"/api/v1/accounts/{root}/terms/{t1}", "admin", {"enrollment_term": {"overrides": {"ObserverEnrollment": {"start_at": "2026-05-01T00:00:00Z"}}}}),
        ("DELETE", f"/api/v1/accounts/{root}/terms/{t1}", "admin", None),
        ("POST", f"/api/v1/courses/{c1}/enrollments", "admin", {"enrollment": {}}),
        ("POST", f"/api/v1/courses/{c1}/enrollments", "admin", {"enrollment": {"user_id": u_out, "type": "PandaEnrollment"}}),
        ("POST", f"/api/v1/courses/{c1}/enrollments", "admin", {"enrollment": {"type": "StudentEnrollment"}}),
        ("POST", f"/api/v1/courses/{c1}/enrollments", "admin", {"enrollment": {"user_id": s["foreign_id"], "type": "StudentEnrollment"}}),
        ("POST", f"/api/v1/courses/{c1}/enrollments", "admin", {"enrollment": {"user_id": u_out, "role": "InactiveRole"}}),
        ("POST", f"/api/v1/courses/{c1}/enrollments", "admin", {"enrollment": {"user_id": u_out, "role": "CustomTA", "type": "StudentEnrollment"}}),
        ("POST", f"/api/v1/courses/{s['course_concluded_id']}/enrollments", "admin", {"enrollment": {"user_id": u_out, "type": "StudentEnrollment"}}),
        ("POST", f"/api/v1/courses/{c1}/enrollments", "admin", {"enrollment": {"user_id": u_out, "type": "ObserverEnrollment", "associated_user_id": u_out}}),
        ("POST", f"/api/v1/courses/{c1}/enrollments/{s['e_s1_id']}/accept", "teacher", None),
        ("POST", f"/api/v1/courses/{c1}/enrollments/{s['e_s1_id']}/reject", "student1", None),
        ("PUT", f"/api/v1/courses/{c1}/enrollments/{s['e_s1_id']}/reactivate", "admin", None),
        ("DELETE", f"/api/v1/courses/{c1}/enrollments/{s['e_s1_id']}", "student1", None),
        ("POST", f"/api/v1/accounts/{root}/bulk_enrollment", "admin", {"user_ids": [u_out], "course_ids": [c1], "enrollment_type": "Bogus"}),
        ("POST", f"/api/v1/accounts/{root}/bulk_enrollment", "student1", {"user_ids": [u_out], "course_ids": [c1]}),
        ("POST", f"/api/v1/accounts/{root}/temporary_enrollment_pairings", "student1", {"ending_enrollment_state": "completed"}),
    ]
    w_same = w_diffs = 0
    for method, path, who, body in write_errors:
        b = send(rust, s, method, path, who, body=body, content_type="application/json" if body is not None else None)
        a = send(rails, s, method, path, who, body=body, content_type="application/json" if body is not None else None)
        probs = compare_read(a, b)
        if probs:
            w_diffs += 1
            print(f"WRITE-ERR DIFF {method} who={who} {path}\n  " + "\n  ".join(probs))
        else:
            w_same += 1

    print(f"reads: {same} same, {diffs} differ, {same + diffs} total")
    print(f"write-errors: {w_same} same, {w_diffs} differ, {w_same + w_diffs} total")

    # 6. HTML page parity (sections#show HTML, terms_api#index HTML, including unauthorized)
    html_pages = [
        ("admin", f"/courses/{c1}/sections/{s1a}"),
        ("teacher", f"/courses/{c1}/sections/{s1a}"),
        ("student1", f"/courses/{c1}/sections/{s1a}"),
        ("outsider", f"/courses/{c1}/sections/{s1a}"),
        ("admin", f"/accounts/{root}/terms"),
        ("admin", f"/accounts/{root}/terms?term_name=Fall"),
        ("sub_admin", f"/accounts/{root}/terms"),
        ("student1", f"/accounts/{root}/terms"),
    ]
    def extract_env(raw):
        txt = raw.decode("utf-8", errors="replace")
        m = re.search(r"ENV\s*=\s*(\{.*?\});\s*\n\s*BRANDABLE_CSS_HANDLEBARS_INDEX", txt, re.S)
        if not m:
            return None
        env = json.loads(m.group(1))
        env.pop("AUTHENTICITY_TOKEN", None)
        return env
    def norm_html_content(raw):
        txt = raw.decode("utf-8", errors="replace")
        m = re.search(r'<div id="content"[^>]*>(.*?)</div>\s*</div>\s*<div id="right-side-wrapper"', txt, re.S)
        body = m.group(1) if m else txt
        body = re.sub(r'name="authenticity_token" value="[^"]*"', 'name="authenticity_token" value="<CSRF>"', body)
        body = re.sub(r'\s+', ' ', body)
        body = re.sub(r'>\s+<', '><', body)
        body = re.sub(r'>\s+', '>', body)
        body = re.sub(r'\s+<', '<', body)
        return body.strip()
    h_same = h_diffs = 0
    for who, path in html_pages:
        hdr = {"Accept": "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8", "X-Canvas-Test-Now": "2026-11-24T12:00:00Z", "X-Canvas-Test-Time-Frozen": "1"}
        b = send(rust, s, "GET", path, who, extra=hdr, session=True)
        a = send(rails, s, "GET", path, who, extra=hdr, session=True)
        probs = []
        if a[0] != b[0]:
            probs.append(f"status rails={a[0]} rust={b[0]}")
        elif a[0] == 200:
            ea, eb = extract_env(a[2]), extract_env(b[2])
            if ea != eb:
                for k in sorted(set((ea or {}).keys()) | set((eb or {}).keys())):
                    if (ea or {}).get(k) != (eb or {}).get(k):
                        probs.append(f"ENV[{k}]: rails={str((ea or {}).get(k))[:200]} rust={str((eb or {}).get(k))[:200]}")
            ca, cb = norm_html_content(a[2]), norm_html_content(b[2])
            if ca != cb:
                probs.append(f"content differs:\n    rails: {ca[:400]}\n    rust : {cb[:400]}")
        if probs:
            h_diffs += 1
            print(f"HTML DIFF GET who={who} {path}\n  " + "\n  ".join(probs))
        else:
            h_same += 1
    print(f"html: {h_same} same, {h_diffs} differ, {h_same + h_diffs} total")
    sys.exit(1 if (diffs or w_diffs or h_diffs) else 0)

def run_writes(target, s, out_path):
    c1, c2, c3 = s["course1_id"], s["course2_id"], s["course3_id"]
    se, s1b = s["sec_empty_id"], s["sec1b_id"]
    root = s["root_id"]
    u_out = s["outsider_id"]

    results = []
    def step(name, method, path, who, body=None, session=False, form=False):
        ct = None if body is None else ("application/x-www-form-urlencoded" if form else "application/json")
        st, hdrs, raw = send(
            target,
            s,
            method,
            path,
            who,
            body=body,
            content_type=ct,
            session=session,
        )
        parsed = None
        try:
            parsed = json.loads(raw)
        except Exception:
            parsed = raw.decode("utf-8", errors="replace")
        results.append({"name": name, "status": st, "content_type": hdrs.get("content-type"), "body": parsed})
        return parsed

    # 1. Section create -> update -> crosslist (same account -> Rust!) -> uncrosslist -> destroy
    sec = step("section_create", "POST", f"/api/v1/courses/{c1}/sections", "admin", {
        "course_section": {"name": "Parity Section", "sis_section_id": "PAR-SEC-1", "restrict_enrollments_to_section_dates": True}
    })
    new_sec_id = sec.get("id") if isinstance(sec, dict) else None
    step("section_update", "PUT", f"/api/v1/sections/{new_sec_id}", "admin", {
        "course_section": {"name": "Parity Section Renamed", "integration_id": "PAR-INT-1"}
    })
    step("section_crosslist", "POST", f"/api/v1/sections/{new_sec_id}/crosslist/{c3}", "admin")
    step("section_uncrosslist", "DELETE", f"/api/v1/sections/{new_sec_id}/crosslist", "admin")
    step("section_destroy", "DELETE", f"/api/v1/sections/{new_sec_id}", "admin")

    # 1b. Web JSON section create -> POST _method=patch update -> POST _method=delete destroy
    wsec = step("section_web_create", "POST", f"/courses/{c1}/sections", "admin", {
        "course_section": {"name": "Web Parity Section"}
    }, session=True)
    wsec_id = wsec.get("course_section", {}).get("id") if isinstance(wsec, dict) else None
    step("section_web_patch_override", "POST", f"/courses/{c1}/sections/{wsec_id}", "admin",
         "_method=patch&course_section%5Bname%5D=Web+Parity+Section+Patched", session=True, form=True)
    step("section_web_destroy", "POST", f"/courses/{c1}/sections/{wsec_id}", "admin",
         "_method=delete", session=True, form=True)

    # 2. Term create -> update -> destroy
    term = step("term_create", "POST", f"/api/v1/accounts/{root}/terms", "admin", {
        "enrollment_term": {
            "name": "Winter 2028",
            "sis_term_id": "WIN28",
            "start_at": "2028-01-01T00:00:00Z",
            "end_at": "2028-05-01T00:00:00Z",
            "overrides": {"StudentEnrollment": {"start_at": "2028-01-05T00:00:00Z", "end_at": "2028-04-25T00:00:00Z"}}
        }
    })
    new_term_id = term.get("id") if isinstance(term, dict) else None
    step("term_update", "PUT", f"/api/v1/accounts/{root}/terms/{new_term_id}", "admin", {
        "enrollment_term": {"name": "Winter 2028 Updated"}
    })
    step("term_destroy", "DELETE", f"/api/v1/accounts/{root}/terms/{new_term_id}", "admin")

    # 3. Enrollment create (invited) -> accept -> deactivate -> reactivate -> conclude -> delete
    enr1 = step("enrollment_create_invited", "POST", f"/api/v1/courses/{c1}/enrollments", "admin", {
        "enrollment": {"user_id": u_out, "type": "StudentEnrollment", "enrollment_state": "invited", "course_section_id": se}
    })
    e1_id = enr1.get("id") if isinstance(enr1, dict) else None
    step("enrollment_accept", "POST", f"/api/v1/courses/{c1}/enrollments/{e1_id}/accept", "outsider")
    step("enrollment_deactivate", "POST", f"/api/v1/courses/{c1}/enrollments/{e1_id}?task=deactivate", "admin", "_method=delete", form=True)
    step("enrollment_reactivate", "POST", f"/api/v1/courses/{c1}/enrollments/{e1_id}/reactivate", "admin", "_method=put", form=True)
    step("enrollment_conclude", "DELETE", f"/api/v1/courses/{c1}/enrollments/{e1_id}?task=conclude", "admin")
    step("enrollment_delete", "DELETE", f"/api/v1/courses/{c1}/enrollments/{e1_id}?task=delete", "admin")

    # 4. Enrollment reject on invited student2
    step("enrollment_reject", "POST", f"/api/v1/courses/{c1}/enrollments/{s['e_s2_id']}/reject", "student2")

    # 5. Enrollment create via section route (active, custom role)
    step("enrollment_create_section", "POST", f"/api/v1/sections/{s1b}/enrollments", "admin", {
        "enrollment": {"user_id": u_out, "role_id": s["custom_role_id"], "enrollment_state": "active"}
    })

    # 6. Temporary enrollment pairing create
    step("pairing_create", "POST", f"/api/v1/accounts/{root}/temporary_enrollment_pairings", "admin", {
        "ending_enrollment_state": "deleted"
    })

    # 7. Enroll into course without default section (auto-creates default_section)
    step("enrollment_create_default_section", "POST", f"/api/v1/courses/{s['course_nosec_id']}/enrollments", "admin", {
        "enrollment": {"user_id": u_out, "type": "StudentEnrollment", "enrollment_state": "active"}
    })

    # 8. Self-enrollment (invalid code error + valid code)
    step("self_enrollment_bad_code", "POST", f"/api/v1/courses/{s['course_self_id']}/enrollments", "outsider", {
        "enrollment": {"user_id": "self", "self_enrollment_code": "WRONG"}
    })
    step("self_enrollment_ok", "POST", f"/api/v1/courses/{s['course_self_id']}/enrollments", "outsider", {
        "enrollment": {"user_id": "self", "self_enrollment_code": s["self_enrollment_code"]}
    })

    with open(out_path, "w") as f:
        json.dump(results, f, indent=2)

TS_RE = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?Z$")

def kind_for_key(k):
    if k in ("course_id", "nonxlist_course_id"):
        return "course"
    if k in ("user_id", "created_by_id", "deleted_by_id", "associated_user_id", "temporary_enrollment_source_user_id"):
        return "user"
    if k == "course_section_id":
        return "section"
    if k in ("root_account_id", "account_id"):
        return "account"
    if k == "role_id":
        return "role"
    if k == "enrollment_term_id":
        return "term"
    return k

def build_id_map(setup):
    m = {}
    for k, v in setup.items():
        if not (k.endswith("_id") and isinstance(v, int)):
            continue
        if k.startswith("course"):
            m[("course", v)] = f"<{k}>"
        elif k.startswith("sec"):
            m[("section", v)] = f"<{k}>"
        elif k in ("root_id", "sub_id"):
            m[("account", v)] = f"<{k}>"
        elif k.endswith("term_id") or k.startswith("term"):
            m[("term", v)] = f"<{k}>"
        elif k.endswith("role_id"):
            m[("role", v)] = f"<{k}>"
        elif k.startswith("e_"):
            m[("enrollment", v)] = f"<{k}>"
        elif k.startswith("pairing"):
            m[("pairing", v)] = f"<{k}>"
        else:
            m[("user", v)] = f"<{k}>"
    return m

def normalize(obj, id_map, new_ids):
    if isinstance(obj, dict):
        out = {}
        for k, v in obj.items():
            if k in ("created_at", "updated_at") and isinstance(v, str) and TS_RE.match(v):
                out[k] = "<TS>"
            elif k == "last_activity_at":
                # Rails' ApplicationController after_action :update_enrollment_last_activity_at
                # touches the caller's enrollment timestamp on course requests; Rust omits it.
                out[k] = "<LAST_ACTIVITY_AT>"
            elif (k == "id" or k.endswith("_id")) and isinstance(v, int):
                kind = kind_for_key(k)
                if (kind, v) in id_map:
                    out[k] = id_map[(kind, v)]
                else:
                    out[k] = new_ids.setdefault((kind, v), f"<new_{kind}_{len(new_ids)}>")
            elif k == "html_url" and isinstance(v, str):
                out[k] = re.sub(r"/(users|grades)/\d+", r"/\1/<UID>", re.sub(r"/courses/\d+", "/courses/<CID>", v))
            else:
                out[k] = normalize(v, id_map, new_ids)
        return out
    if isinstance(obj, list):
        return [normalize(x, id_map, new_ids) for x in obj]
    return obj

def diff_writes(rails_res_path, rust_res_path, rails_db_path, rust_db_path, rails_setup_path, rust_setup_path):
    ra = json.load(open(rails_res_path))
    rb = json.load(open(rust_res_path))
    map_a = build_id_map(json.load(open(rails_setup_path)))
    map_b = build_id_map(json.load(open(rust_setup_path)))
    new_a, new_b = {}, {}
    same = diffs = 0
    for a, b in zip(ra, rb):
        probs = []
        if a["status"] != b["status"]:
            probs.append(f"status rails={a['status']} rust={b['status']}")
        if a["content_type"] != b["content_type"]:
            probs.append(f"content_type rails={a['content_type']!r} rust={b['content_type']!r}")
        na = normalize(a["body"], map_a, new_a)
        nb = normalize(b["body"], map_b, new_b)
        if na != nb:
            probs.append(f"body differs:\n    rails: {json.dumps(na)[:600]}\n    rust : {json.dumps(nb)[:600]}")
        if probs:
            diffs += 1
            print(f"WRITE DIFF {a['name']}\n  " + "\n  ".join(probs))
        else:
            same += 1

    da = json.load(open(rails_db_path))
    db = json.load(open(rust_db_path))
    for table in sorted(set(da.keys()) | set(db.keys())):
        if da.get(table) != db.get(table):
            diffs += 1
            print(f"DB DIFF table={table}\n  rails: {json.dumps(da.get(table))[:600]}\n  rust : {json.dumps(db.get(table))[:600]}")
        else:
            same += 1

    print(f"writes+db: {same} same, {diffs} differ, {same + diffs} total")
    sys.exit(1 if diffs else 0)

if __name__ == "__main__":
    mode = sys.argv[1]
    if mode == "reads":
        run_reads(sys.argv[2], sys.argv[3], json.load(open(sys.argv[4])))
    elif mode == "writes-run":
        run_writes(sys.argv[2], json.load(open(sys.argv[3])), sys.argv[4])
    elif mode == "writes-diff":
        diff_writes(sys.argv[2], sys.argv[3], sys.argv[4], sys.argv[5], sys.argv[6], sys.argv[7])
    else:
        raise SystemExit(f"unknown mode: {mode}")
