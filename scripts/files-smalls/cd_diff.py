#!/usr/bin/env python3
"""Gate 1 (HTTP parity) for Targets C & D."""
import json
import re
import sys
import urllib.error
import urllib.request

rails, rust, setup_path = sys.argv[1:4]
s = json.load(open(setup_path))
FROZEN_NOW = "2026-11-25T12:00:00Z"


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


opener = urllib.request.build_opener(NoRedirect())


def call(base, method, path, who=None, body=None, accept="application/json"):
    h = {
        "Host": "127.0.0.1:3000",
        "Accept": accept,
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": FROZEN_NOW,
        "X-Canvas-Test-Time-Frozen": "1",
    }
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s[f"{who}_p"])
    data = None
    if body is not None:
        h["Content-Type"] = "application/x-www-form-urlencoded"
        data = body.encode()
    req = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        r = opener.open(req, timeout=20)
        return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, {k.lower(): v for k, v in e.headers.items()}, e.read().decode("utf-8", "replace")


def norm_json(t, norm_record_ids=False):
    try:
        j = json.loads(t)
    except ValueError:
        return t

    def walk(x):
        if isinstance(x, dict):
            x.pop("error_report_id", None)
            if "upload_params" in x and isinstance(x["upload_params"], dict):
                up = x["upload_params"]
                if "key" in up:
                    up["key"] = re.sub(r"/0000/\d+/", "/0000/<id>/", up["key"].replace("/./", "/"))
                    up["Policy"] = up["Signature"] = "<derived>"
            if "upload_url" in x and isinstance(x["upload_url"], str):
                x["upload_url"] = re.sub(r"quota_exemption=[^&]+", "quota_exemption=<qe>", x["upload_url"])
                x["upload_url"] = re.sub(r"token=[^&]+", "token=<tok>", x["upload_url"])
            if "public_url" in x and isinstance(x["public_url"], str):
                x["public_url"] = re.sub(r"verifier=[^&]+", "verifier=<v>", x["public_url"])
            if norm_record_ids:
                for k in ("id", "uuid", "folder_id"):
                    if k in x and x[k] is not None:
                        x[k] = f"<{k}>"
                for k in ("url", "thumbnail_url", "location"):
                    if k in x and isinstance(x[k], str):
                        v = re.sub(r"/files/\d+", "/files/<id>", x[k])
                        v = re.sub(r"verifier=[^&]+", "verifier=<v>", v)
                        x[k] = v
            for k, v in list(x.items()):
                x[k] = walk(v)
        elif isinstance(x, list):
            return [walk(i) for i in x]
        return x

    return json.dumps(walk(j), sort_keys=True)


def check(label, method, rails_path, rust_path, who, expect_status, body=None,
          check_batch_hdr=False, norm_record_ids=False):
    a = call(rails, method, rails_path, who, body)
    b = call(rust, method, rust_path, who, body)
    probs = []
    if a[0] != b[0]:
        probs.append(f"status rails={a[0]} rust={b[0]}")
    if b[0] != expect_status:
        probs.append(f"expected status {expect_status}, got {b[0]}")
    if b[0] != 400 and a[1].get("content-type") != b[1].get("content-type"):
        probs.append(f"header content-type: rails={a[1].get('content-type')!r} rust={b[1].get('content-type')!r}")
    if check_batch_hdr:
        ha = a[1].get("x-conversation-batch-id")
        hb = b[1].get("x-conversation-batch-id")
        if not (ha and ha.isdigit() and hb and hb.isdigit()):
            probs.append(f"x-conversation-batch-id rails={ha!r} rust={hb!r}")
    na, nb = norm_json(a[2], norm_record_ids), norm_json(b[2], norm_record_ids)
    if na != nb:
        probs.append(f"body:\n  rails={na[:600]}\n  rust ={nb[:600]}")
    return probs


c, q = s["course"], s["quiz"]
sub, sub_att, other_att = s["sub"], s["sub_att"], s["other_att"]
st1, st2 = s["student"], s["student2"]

cases = [
    # Target C1: Quiz submission self/files
    ("quiz self/files student", "POST",
     f"/api/v1/courses/{c}/quizzes/{q}/submissions/self/files",
     f"/api/v1/courses/{c}/quizzes/{q}/submissions/self/files",
     "student", 200, "name=ans.txt&size=12&content_type=text%2Fplain", False, False),
    ("quiz self/files outsider refused", "POST",
     f"/api/v1/courses/{c}/quizzes/{q}/submissions/self/files",
     f"/api/v1/courses/{c}/quizzes/{q}/submissions/self/files",
     "outsider", 404, "name=ans.txt&size=12", False, False),
    ("quiz self/files anon refused", "POST",
     f"/api/v1/courses/{c}/quizzes/{q}/submissions/self/files",
     f"/api/v1/courses/{c}/quizzes/{q}/submissions/self/files",
     None, 401, "name=ans.txt&size=12", False, False),
    # Target C2: public_url.json?submission_id
    ("public_url.json sub teacher", "GET",
     f"/api/v1/files/{sub_att}/public_url.json?submission_id={sub}",
     f"/api/v1/files/{sub_att}/public_url.json?submission_id={sub}",
     "teacher", 200, None, False, False),
    ("public_url.json sub student", "GET",
     f"/api/v1/files/{sub_att}/public_url.json?submission_id={sub}",
     f"/api/v1/files/{sub_att}/public_url.json?submission_id={sub}",
     "student", 200, None, False, False),
    ("public_url.json sub outsider refused", "GET",
     f"/api/v1/files/{sub_att}/public_url.json?submission_id={sub}",
     f"/api/v1/files/{sub_att}/public_url.json?submission_id={sub}",
     "outsider", 403, None, False, False),
    ("public_url.json wrong att refused", "GET",
     f"/api/v1/files/{other_att}/public_url.json?submission_id={sub}",
     f"/api/v1/files/{other_att}/public_url.json?submission_id={sub}",
     "student", 403, None, False, False),
    # Target C3: create_success callbacks (ContentMigration, SisBatch, QuizSubmission)
    ("create_success ContentMigration", "GET",
     f"/api/v1/files/{s['cm_att_a']}/create_success?uuid={s['cm_uuid_a']}",
     f"/api/v1/files/{s['cm_att_b']}/create_success?uuid={s['cm_uuid_b']}",
     "teacher", 200, None, False, True),
    ("create_success SisBatch", "GET",
     f"/api/v1/files/{s['sis_att_a']}/create_success?uuid={s['sis_uuid_a']}",
     f"/api/v1/files/{s['sis_att_b']}/create_success?uuid={s['sis_uuid_b']}",
     "teacher", 200, None, False, True),
    ("create_success QuizSubmission", "GET",
     f"/api/v1/files/{s['qsub_att_a']}/create_success?uuid={s['qsub_uuid_a']}",
     f"/api/v1/files/{s['qsub_att_b']}/create_success?uuid={s['qsub_uuid_b']}",
     "student", 200, None, False, True),
    ("create_success bad uuid refused", "GET",
     f"/api/v1/files/{s['cm_att_a']}/create_success?uuid=wrong",
     f"/api/v1/files/{s['cm_att_b']}/create_success?uuid=wrong",
     "teacher", 400, None, False, False),
    # Target D: async conversation batch
    ("conversations async private", "POST",
     "/api/v1/conversations", "/api/v1/conversations",
     "teacher", 202,
     f"recipients[]={st1}&recipients[]={st2}&body=hello+async&subject=Subj&mode=async&group_conversation=false",
     True, False),
    ("conversations async web route", "POST",
     "/conversations", "/conversations",
     "teacher", 202,
     f"recipients[]={st1}&recipients[]={st2}&body=hello+web&subject=Subj&mode=async&group_conversation=false",
     True, False),
    ("conversations async anon refused", "POST",
     "/api/v1/conversations", "/api/v1/conversations",
     None, 401,
     f"recipients[]={st1}&recipients[]={st2}&body=nope&mode=async",
     False, False),
]

same = diffs = 0
for label, method, rp, up, who, expect, body, batch_hdr, norm_ids in cases:
    probs = check(label, method, rp, up, who, expect, body, batch_hdr, norm_ids)
    if probs:
        diffs += 1
        print(f"DIFF [{label}] {who} {method} {up}:")
        for p in probs:
            print("  " + p.replace("\n", "\n  "))
    else:
        same += 1
        print(f"OK   [{label}]")

print(f"\nSUMMARY: {same} of {same + diffs} identical ({diffs} diffs)")
sys.exit(1 if diffs else 0)
