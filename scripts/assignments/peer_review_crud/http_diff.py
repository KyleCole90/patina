#!/usr/bin/env python3
"""Parity for peer_review sub-assignment CRUD, overrides, group_category_id,
and edit page peer_review_dates + non_collaborative group overrides.
Usage: http_diff.py RAILS_URL RUST_URL FIXTURES_JSON NOW"""
import json, re, sys, urllib.error, urllib.request

rails, rust, fx, now = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3])), sys.argv[4]

def send_json(base, method, path, who, payload):
    h = {
        "Host": "www.example.com",
        "Accept": "application/json",
        "Content-Type": "application/json",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": now,
        "X-Canvas-Test-Time-Frozen": "1",
    }
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(fx[who])
    data = json.dumps(payload).encode("utf-8") if payload is not None else None
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=data, headers=h, method=method), timeout=60)
        return r.status, json.loads(r.read().decode("utf-8"))
    except urllib.error.HTTPError as e:
        raw = e.read().decode("utf-8", "replace")
        try:
            return e.code, json.loads(raw)
        except Exception:
            return e.code, raw

def fetch_html(base, path, who):
    h = {
        "Host": "www.example.com",
        "Accept": "text/html,application/xhtml+xml",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": now,
        "X-Canvas-Test-Time-Frozen": "1",
    }
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(fx[who])
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h), timeout=60)
        return r.status, r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode("utf-8", "replace")

def norm_asg(obj):
    if not isinstance(obj, dict):
        return obj
    d = {}
    for k, v in obj.items():
        if k in (
            "id", "position", "created_at", "updated_at", "html_url",
            "submissions_download_url", "speed_grader_url", "lti_context_id",
            "secure_params", "parent_assignment_id",
        ) and v is not None:
            d[k] = f"<{k}>"
        elif k == "peer_review_sub_assignment" and isinstance(v, dict):
            d[k] = norm_asg(v)
        elif k == "overrides" and isinstance(v, list):
            d[k] = [norm_ov(x) for x in v]
        else:
            d[k] = v
    return d

def norm_ov(ov):
    if not isinstance(ov, dict):
        return ov
    d = dict(ov)
    for k in ("id", "assignment_id", "parent_override_id"):
        if k in d and d[k] is not None:
            d[k] = f"<{k}>"
    if isinstance(d.get("peer_review_dates"), dict):
        prd = dict(d["peer_review_dates"])
        if prd.get("id") is not None:
            prd["id"] = "<id>"
        d["peer_review_dates"] = prd
    return d

def extract_env(html):
    m = re.search(r'ENV = (\{.*?\});\n', html, re.S)
    return json.loads(m.group(1)) if m else None

cid = fx["course_id"]
agid = fx["ag_id"]
sec_id = fx["section_id"]
gcat_id = fx["group_cat_id"]
tag_id = fx["diff_tag_id"]
stu_id = fx["student_id"]
rp = fx["rails"]
up = fx["rust"]

ok = 0
total = 0

def check_json(name, method, p_rails, p_rust, who, pay_rails, pay_rust=None):
    global ok, total
    total += 1
    sx, bx = send_json(rails, method, p_rails, who, pay_rails)
    sy, by = send_json(rust, method, p_rust, who, pay_rails if pay_rust is None else pay_rust)
    nx, ny = norm_asg(bx), norm_asg(by)
    if sx == sy and nx == ny:
        ok += 1
    else:
        print(f"DIFF {name}: status {sx}/{sy}")
        if isinstance(nx, dict) and isinstance(ny, dict):
            for k in sorted(set(nx) | set(ny)):
                if nx.get(k) != ny.get(k):
                    print(f"  [{k}] rails={nx.get(k)!r}\n       rust ={ny.get(k)!r}")
        else:
            print(f"  rails={str(nx)[:300]}\n  rust ={str(ny)[:300]}")

# 1. Edit page with peer_review_dates + non_collaborative group override
total += 1
sx, hx = fetch_html(rails, f"/courses/{cid}/assignments/{rp['asg_id']}/edit", "teacher")
sy, hy = fetch_html(rust, f"/courses/{cid}/assignments/{rp['asg_id']}/edit", "teacher")
ex, ey = extract_env(hx), extract_env(hy)
ovs_x = [norm_ov(o) for o in (ex or {}).get("ASSIGNMENT_OVERRIDES", [])]
ovs_y = [norm_ov(o) for o in (ey or {}).get("ASSIGNMENT_OVERRIDES", [])]
if sx == sy == 200 and ovs_x == ovs_y and norm_asg((ex or {}).get("ASSIGNMENT")) == norm_asg((ey or {}).get("ASSIGNMENT")):
    ok += 1
else:
    print(f"DIFF edit_pr_overrides: status {sx}/{sy}")
    if ovs_x != ovs_y:
        print(f"  OVERRIDES rails={ovs_x!r}\n            rust ={ovs_y!r}")
    ax, ay = norm_asg((ex or {}).get("ASSIGNMENT")), norm_asg((ey or {}).get("ASSIGNMENT"))
    if ax != ay:
        for k in sorted(set(ax or {}) | set(ay or {})):
            if (ax or {}).get(k) != (ay or {}).get(k):
                print(f"  ASSIGNMENT[{k}] rails={(ax or {}).get(k)!r} rust={(ay or {}).get(k)!r}")

# 2. Student refused on edit page
total += 1
sx, _ = fetch_html(rails, f"/courses/{cid}/assignments/{rp['asg_id']}/edit", "student")
sy, _ = fetch_html(rust, f"/courses/{cid}/assignments/{rp['asg_id']}/edit", "student")
if sx == sy == 401:
    ok += 1
else:
    print(f"DIFF edit_student_refused: status {sx}/{sy}")

# 3. Create with peer_reviews: true + base peer_review dates + group_category_id
check_json(
    "create_pr_base_and_group",
    "POST",
    f"/api/v1/courses/{cid}/assignments",
    f"/api/v1/courses/{cid}/assignments",
    "teacher",
    {
        "assignment": {
            "name": "PR Base Create",
            "assignment_group_id": agid,
            "points_possible": 25,
            "submission_types": ["online_text_entry"],
            "due_at": "2026-03-01T23:59:59Z",
            "unlock_at": "2026-02-01T00:00:00Z",
            "lock_at": "2026-03-20T23:59:59Z",
            "group_category_id": gcat_id,
            "peer_reviews": True,
            "peer_review_count": 3,
            "intra_group_peer_reviews": True,
            "anonymous_peer_reviews": True,
            "peer_review_submission_required": True,
            "peer_review": {
                "points_possible": 15,
                "grading_type": "points",
                "due_at": "2026-03-15T23:59:59Z",
            },
            "published": True,
        }
    },
)

# 4. Create with peer_reviews: true + section & diff-tag & adhoc overrides + peer_review_overrides
check_json(
    "create_pr_with_overrides",
    "POST",
    f"/api/v1/courses/{cid}/assignments",
    f"/api/v1/courses/{cid}/assignments",
    "teacher",
    {
        "assignment": {
            "name": "PR Override Create",
            "assignment_group_id": agid,
            "points_possible": 20,
            "submission_types": ["online_text_entry"],
            "only_visible_to_overrides": True,
            "peer_reviews": True,
            "peer_review_count": 2,
            "assignment_overrides": [
                {
                    "course_section_id": sec_id,
                    "due_at": "2026-03-16T23:59:59Z",
                    "unlock_at": "2026-02-16T00:00:00Z",
                    "lock_at": "2026-04-04T23:59:59Z",
                },
                {
                    "group_id": tag_id,
                    "due_at": "2026-03-17T23:59:59Z",
                },
                {
                    "student_ids": [stu_id],
                    "due_at": "2026-03-18T23:59:59Z",
                },
            ],
            "peer_review": {
                "points_possible": 10,
                "grading_type": "pass_fail",
                "peer_review_overrides": [
                    {"course_section_id": sec_id, "due_at": "2026-03-30T23:59:59Z"},
                    {"group_id": tag_id, "due_at": "2026-03-31T23:59:59Z"},
                    {"student_ids": [stu_id], "due_at": "2026-04-01T23:59:59Z"},
                ],
            },
            "published": True,
        }
    },
)

# 5. Update existing PR assignment: change points, grading_type, count, and overrides
check_json(
    "update_pr_and_overrides",
    "PUT",
    f"/api/v1/courses/{cid}/assignments/{rp['asg_id']}",
    f"/api/v1/courses/{cid}/assignments/{up['asg_id']}",
    "teacher",
    {
        "assignment": {
            "name": "PR Updated",
            "peer_reviews": True,
            "peer_review_count": 4,
            "peer_review_submission_required": False,
            "due_at": "2026-03-02T23:59:59Z",
            "unlock_at": "2026-02-01T00:00:00Z",
            "lock_at": "2026-03-22T23:59:59Z",
            "assignment_overrides": [
                {
                    "id": rp["ov_sec_id"],
                    "course_section_id": sec_id,
                    "due_at": "2026-03-06T23:59:59Z",
                    "unlock_at": "2026-02-05T00:00:00Z",
                    "lock_at": "2026-03-26T23:59:59Z",
                }
            ],
            "peer_review": {
                "points_possible": 24,
                "grading_type": "points",
                "due_at": "2026-03-12T23:59:59Z",
                "peer_review_overrides": [
                    {
                        "id": rp["pr_ov_sec_id"],
                        "course_section_id": sec_id,
                        "due_at": "2026-03-18T23:59:59Z",
                    }
                ],
            },
        }
    },
    {
        "assignment": {
            "name": "PR Updated",
            "peer_reviews": True,
            "peer_review_count": 4,
            "peer_review_submission_required": False,
            "due_at": "2026-03-02T23:59:59Z",
            "unlock_at": "2026-02-01T00:00:00Z",
            "lock_at": "2026-03-22T23:59:59Z",
            "assignment_overrides": [
                {
                    "id": up["ov_sec_id"],
                    "course_section_id": sec_id,
                    "due_at": "2026-03-06T23:59:59Z",
                    "unlock_at": "2026-02-05T00:00:00Z",
                    "lock_at": "2026-03-26T23:59:59Z",
                }
            ],
            "peer_review": {
                "points_possible": 24,
                "grading_type": "points",
                "due_at": "2026-03-12T23:59:59Z",
                "peer_review_overrides": [
                    {
                        "id": up["pr_ov_sec_id"],
                        "course_section_id": sec_id,
                        "due_at": "2026-03-18T23:59:59Z",
                    }
                ],
            },
        }
    },
)

# 6. Update disabling peer_reviews -> soft-deletes peer_review_sub_assignment
check_json(
    "update_disable_peer_reviews",
    "PUT",
    f"/api/v1/courses/{cid}/assignments/{rp['asg_id']}",
    f"/api/v1/courses/{cid}/assignments/{up['asg_id']}",
    "teacher",
    {
        "assignment": {
            "peer_reviews": False,
            "peer_review_count": 0,
            "anonymous_peer_reviews": False,
            "intra_group_peer_reviews": False,
            "peer_review_submission_required": False,
        }
    },
)

# 7. Refused student POST & PUT
check_json(
    "student_create_pr_refused",
    "POST",
    f"/api/v1/courses/{cid}/assignments",
    f"/api/v1/courses/{cid}/assignments",
    "student",
    {"assignment": {"name": "Nope", "peer_reviews": True, "peer_review": {"points_possible": 5}}},
)
check_json(
    "student_update_pr_refused",
    "PUT",
    f"/api/v1/courses/{cid}/assignments/{rp['asg_id']}",
    f"/api/v1/courses/{cid}/assignments/{up['asg_id']}",
    "student",
    {"assignment": {"name": "Nope", "peer_reviews": True}},
)

print(f"{ok} of {total} identical")
sys.exit(0 if ok == total else 1)
