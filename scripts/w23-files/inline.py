import base64

token = base64.b64encode(bytes(range(64))).decode()
headers = {"X-Canvas-Test-Forgery": "1", "Cookie": "_csrf_token=" + q({"v": token})[2:],
           "Origin": "http://www.example.com"}
valid = {**headers, "X-CSRF-Token": token}
CASES = []


def ping(name, file, viewer, csrf=valid, **options):
    path = f"/assignments/{S['assignment']}/files/{S.get(file, file)}/inline_view"
    CASES.append((name, "POST", path, viewer, {"headers": csrf, "accept": "*/*", **options}))


ping("student module", "pdf", "student")
ping("teacher module", "pdf", "teacher")
ping("student form", "pdf", "student", headers, data=q({"authenticity_token": token}))
ping("teacher upload", "upload", "teacher")
ping("student upload", "upload", "student", xhr=True, **J)
ping("other upload", "upload", "other")
ping("other module", "pdf", "other", **J)
ping("anonymous", "pdf", None)
ping("anonymous JSON", "pdf", None, **J)
ping("missing", 999999999, "teacher")
ping("missing anonymous", 999999999, None)
ping("deleted owner", "deleted", "student")
ping("deleted other", "deleted", "teacher")
ping("invalid", "pdf", "student", headers)
ping("invalid xhr", "pdf", "student", {**valid, "X-CSRF-Token": "bad"}, xhr=True)
ping("invalid text", "pdf", None, headers, accept="text/plain")

ping("deleted owner JSON", "deleted", "student", **J)
ping("video first", "video", "teacher")
ping("video pending", "pending", "teacher")
ping("video retry", "finished", "teacher")
ping("video refusal", "video", "other", **J)
ping("invalid id", "not-a-file", "teacher")
CASES.extend([
    ("course video", "GET", f"/courses/{c}/files/{S['video']}", "teacher", {}),
    ("user video JSON", "GET", f"/users/{S['student']}/files/{S['user_video']}", "student", J),
    ("course inline", "POST", f"/courses/{c}/files/{S['pdf']}/inline_view", "student", {"headers": valid}),
    ("course refusal", "POST", f"/courses/{c}/files/{S['pdf']}/inline_view", "other", {"headers": valid}),
    ("user inline", "POST", f"/users/{S['student']}/files/{S['own']}/inline_view", "student", {"headers": valid}),
    ("user show JSON", "GET", f"/users/{S['student']}/files/{S['own']}", "student", J),
    ("module item", "GET", f"/courses/{c}/files/{S['pdf']}?module_item_id=1", "student", {}),
    ("course download", "GET", f"/courses/{c}/files/{S['pdf']}/download", "teacher", {}),
])
HEADERS.extend(["access-control-allow-origin", "access-control-allow-credentials", "access-control-allow-methods"])

for name, urls, who in [
    ("RCE mixed routes", [f"/courses/{c}/assignments/{S['linked']}", "/not-a-route/123", None], "admin"),
    ("RCE URL scalar", "url", "admin"),
    ("RCE URL number", [123], "admin"),
    ("RCE unauthorized", [123], "other"),
    ("RCE logged out", [123], None),
    ("RCE too many", [123] * 101, "admin"),
]:
    body = json.dumps({"user_uuid": S["teacher_uuid"], "file_urls": urls})
    CASES.append((name, "POST", "/api/v1/rce_linked_file_instfs_ids", who, {**JPOST, "data": body}))

for name, verifier in {**S["tokens"], "malformed": "bad.token.value"}.items():
    path = f"/assignments/{S['assignment']}/files/{S['own']}/inline_view?verifier={verifier}"
    CASES.append((f"verifier {name}", "POST", path, None, {**J, "headers": valid}))

for name, location, file in [
    ("avatar", f"avatar_{S['student']}", S["own"]),
    ("wrong avatar", f"avatar_{S['teacher']}", S["own"]),
    ("avatar mismatch", f"avatar_{S['student']}", S["upload"]),
]:
    path = f"/assignments/{S['assignment']}/files/{file}/inline_view?location={location}"
    CASES.append((name, "POST", path, None, {**J, "headers": valid}))

CASES.extend([
    ("signed URL", "GET", f"/api/v1/files/{S['pdf']}/public_url", "teacher", J),
    ("signed URL forbidden", "GET", f"/api/v1/files/{S['pdf']}/public_url", "other", J),
    ("signed URL anonymous", "GET", f"/api/v1/files/{S['pdf']}/public_url", None, J),
    ("malformed download", "GET", f"/courses/{c}/files/bad/download", "student", {}),
    ("foreign download", "GET", f"/courses/{c}/files/999~{S['pdf']}/download", "student", {}),
])

for file in ("question_file", "comment", "private_note"):
    for who in ("student", "teacher", "other", None):
        ping(f"{file} {who}", file, who, **J)

for who in ("teacher", "other", None):
    path = f"/assignments/{S['assignment']}/files/{S['own']}/inline_view?location=assignment_{S['assignment']}"
    CASES.append((f"assignment location {who}", "POST", path, who, {**J, "headers": valid}))

for suffix, who in [
    ("", "student"), ("", "other"), ("", None), ("?inline=1", "student"), ("?inline=1", None),
]:
    CASES.append((f"course JSON {who}{suffix}", "GET", f"/courses/{c}/files/{S['pdf']}{suffix}", who, J))
CASES.extend([
    ("user JSON outsider", "GET", f"/users/{S['student']}/files/{S['own']}", "other", J),
    ("user JSON anonymous", "GET", f"/users/{S['student']}/files/{S['own']}", None, J),
    ("user JSON signed", "GET", f"/users/{S['student']}/files/{S['own']}?verifier={S['tokens']['owner']}", None, J),
    ("course anonymous deleted", "GET", f"/courses/{c}/files/{S['deleted']}", None, {}),
    ("bare inline", "GET", f"/files/{S['own']}?inline=1", "student", {}),
    ("bare JSON", "GET", f"/files/{S['own']}", "student", J),
])

for name, file, viewer, attrs in [
    ("create", "untimed", "teacher", {"minutes": "2.5"}),
    ("invalid", "untimed", "teacher", {"minutes": "bad"}),
    ("negative", "untimed", "teacher", {"minutes": -2}),
    ("update", "timed", "teacher", {"minutes": 15, "id": S["duration"]}),
    ("replace", "timed", "teacher", {"minutes": 8}),
    ("delete", "timed", "teacher", {"_destroy": True, "id": S["duration"]}),
    ("wrong file", "untimed", "teacher", {"id": S["duration"]}),
    ("ordinary", "pdf", "teacher", {"minutes": 30}),
    ("refused", "timed", "student", {"minutes": 30}),
    ("anonymous", "timed", None, {"minutes": 30}),
]:
    body = json.dumps({"estimated_duration_attributes": attrs})
    CASES.append((f"duration {name}", "PUT", f"/api/v1/files/{S[file]}", viewer, {**JPOST, "data": body}))
CASES.append(("duration read", "GET", f"/api/v1/files/{S['timed']}", "teacher", J))
