"""Use w24-grading's driver arguments. For extended, run seed.rb here after
w24-grading/seed.rb and pass its JSON output path as ARGV[0].
"""
from pathlib import Path
import runpy
import subprocess
import sys

driver = Path(__file__).resolve().parents[1] / "w24-grading"
sys.path.insert(0, str(driver))
from cases import Case, HTML, SETS


def core(seed):
    cases = []

    def add(name, path, who=None, **kwargs):
        cases.append(Case(name, path, who, write=True, **kwargs))

    for method in ("GET", "POST", "DELETE"):
        for accept in (HTML, "text/plain"):
            add(f"unknown {method} {accept[:9]}", "/missing-web-core-route", method=method, accept=accept)
    add("unknown xhr", "/missing-web-core-route", headers={"X-Requested-With": "XMLHttpRequest"})
    add("method override without matching route", "/missing-web-core-route", method="POST",
        headers={"X-HTTP-Method-Override": "DELETE"}, accept=HTML)
    for method in ("LINK", "UNLINK"):
        add(f"unknown verb {method}", "/missing-web-core-route", method="POST",
            headers={"X-HTTP-Method-Override": method}, accept=HTML)
    add("bad course segment", "/courses/1.a.b/assignments", accept=HTML)
    for who in (None, "teacher", "outsider"):
        path = f"/courses/{seed['course']}/assignments"
        add(f"locale and zone {who}", path + "?session_locale=fr&session_timezone=America%2FChicago", who, accept=HTML)
        add(f"invalid preferences {who}", path + "?session_locale=xx&session_timezone=not-a-zone", who, accept=HTML)
    for content, data in (("application/json", b'{"sample":"x"}'), ("application/json", b'{'),
                          ("text/plain", b"ignored"), ("multipart/form-data; boundary=abc", b"bad")):
        add(f"exempt POST {content} {len(data)}", "/api/lti/authorize_redirect", method="POST",
            raw_body=data, headers={"Content-Type": content}, accept=HTML)
    add("oversize nonmultipart upload", "/files_api", method="POST", raw_body=b"x" * ((32 << 20) + 1),
        headers={"Content-Type": "application/octet-stream"}, accept="application/json")
    add("respondus middleware disabled", "/api/respondus/soap", method="POST",
        raw_body=b"invalid", headers={"Content-Type": "text/xml"}, accept=HTML)
    return cases


def extended(seed):
    # The shared driver flushes the slot's Redis DB after each restore.
    import gate_db
    restore = gate_db.restore

    def restore_with_logout(db, snapshot, redis_db):
        restore(db, snapshot, redis_db)
        for key in seed["logout_keys"]:
            subprocess.run(["docker", "exec", gate_db.REDIS, "redis-cli", "-n", str(redis_db),
                            "SET", key, "1", "EX", "600"], check=True, stdout=subprocess.DEVNULL)

    gate_db.restore = restore_with_logout
    cases = []

    def add(name, path, who=None, **kwargs):
        cases.append(Case(name, path, who, write=True, **kwargs))

    for path in ("/robots.txt", "/robots%2Etxt", "/422", "/simple_response.json",
                 "/missing%20web%20asset", "/missing..asset"):
        add("static " + path, path, accept=HTML)
    add("static byte range", "/robots.txt", headers={"Range": "bytes=0-5"})
    add("gradebook redirect", f"/courses/{seed['course']}/gradebook2?x=1", accept=HTML)
    add("normalized path", "/api//v1/courses/", "teacher")
    add("static HEAD", "/robots.txt", method="HEAD")
    add("static POST", "/robots.txt", method="POST", accept=HTML)
    add("enabled Respondus GET", "/api/respondus/soap", accept=HTML)
    add("enabled Respondus malformed XML", "/api/respondus/soap", method="POST",
        raw_body=b"invalid", headers={"Content-Type": "text/xml"}, accept=HTML)
    upload = (b'--abc\r\nContent-Disposition: form-data; name="file"; filename="a.txt"\r\n'
              b'Content-Type: text/plain\r\n\r\n' + b'x' * ((32 << 20) + 1) + b'\r\n--abc--\r\n')
    add("oversize multipart without policy", "/files_api", method="POST", raw_body=upload,
        headers={"Content-Type": "multipart/form-data; boundary=abc"}, accept="application/json")
    add("multipart above buffer without policy", "/files_api", method="POST",
        raw_body=upload.replace(b"--abc--", b"x" * (32 << 20) + b"\r\n--abc--"),
        headers={"Content-Type": "multipart/form-data; boundary=abc"}, accept="application/json")
    path = f"/api/v1/courses/{seed['course']}/assignments"
    add("API above buffer", path, method="POST", raw_body=b" " * (32 << 20) + b"{}",
        headers={"Content-Type": "application/json"})
    for name, data in (("oversize API", b" " * ((1 << 20) + 1) + b"{}"), ("malformed API", b"{")):
        add(name, path, method="POST", raw_body=data, headers={"Content-Type": "application/json"})
    add("missing API parameter", path, "teacher", method="POST", json_body={})
    add("API without login", path)
    add("API unauthorized", path, "outsider")
    add("API invalid token", path, headers={"Authorization": "Bearer invalid"})
    for principal in ("local", "foreign", "masquerade"):
        add("services JWT " + principal, "/api/v1/courses", headers={
            "Authorization": "Bearer " + seed["jwt_" + principal], "X-Canvas-Test-Rcs-Host": "rcs.test",
        })
    for allow in ("true", "false"):
        headers = {"Authorization": "Bearer " + seed["token_" + allow]}
        for query in ("include[]=term&include[]=uuid&include[]=uuid", "include=term", "includes[]=term"):
            add(f"allow_includes={allow} {query}", "/api/v1/courses?" + query, headers=headers)
        add("scope refused " + allow, path + "?include[]=submission", headers=headers)
    for key, who in (("stale", "student"), ("cas", "teacher"), ("oidc", "teacher")):
        headers = {"Cookie": seed[key + "_cookie"]}
        add(key + " API", "/api/v1/courses", who, headers=headers, accept="application/json")
        for accept in (HTML, "application/json"):
            add(key + " page " + accept[:9], path.removeprefix("/api/v1"), who, headers=headers, accept=accept)
    return cases


SETS["extended"] = extended
SETS["core"] = core
runpy.run_path(str(driver / "diff.py"), run_name="__main__")
