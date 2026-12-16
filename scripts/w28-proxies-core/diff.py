"""Gate 1 cases. Use the w24-grading driver's arguments and seed.rb."""
from pathlib import Path
import runpy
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


SETS["core"] = core
runpy.run_path(str(driver / "diff.py"), run_name="__main__")
