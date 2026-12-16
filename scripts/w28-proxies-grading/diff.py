"""Run with the w24 grading driver's arguments, using this directory's seed.rb."""
import runpy
import sys
from pathlib import Path

driver = Path(__file__).resolve().parents[1] / "w24-grading"
sys.path.insert(0, str(driver))
from cases import Case, HTML, SETS


def grading(s):
    course = f"/courses/{s['course']}"
    csv = course + "/gradebook_uploads"
    zip_path = course + f"/gradebook/submissions_upload/{s['assignment']}"
    cases = [Case("invalid grade suffix", course + "/grades/1.x.y", accept=HTML),
             Case("invalid course segment", course + ".xml/gradebook_uploads", method="POST", accept=HTML)]
    for path, label in [(csv, "CSV"), (zip_path, "ZIP")]:
        def post(name, who="teacher", body=b"", content="text/plain", **headers):
            cases.append(Case(f"{label} {name}", path, who, method="POST", accept=HTML, write=True,
                              raw_body=body, headers={"Content-Type": content, **headers}))
        post("missing CSRF", **{"X-Canvas-Test-Forgery": "1"})
        post("malformed multipart", body=b"bad", content="multipart/form-data; boundary=XYZ")
        post("bad JSON", body=b"{", content="application/json")
        post("non-form", body=b"nothing")
        post("pending OTP", None, Cookie=s["cookie"], **{"X-Requested-With": "XMLHttpRequest"})
        post("oversized raw body", body=b"x" * (((16 if label == "CSV" else 512) << 20) + 1),
             content="application/octet-stream")
        post("student", "student")
        post("anonymous", None)
    for path, who, oid in [(course, "teacher", s["lo"]), (f"/accounts/{s['root']}", "admin", s["alo"])]:
        for user, ident in [(who, oid), (who, 99999), ("student", oid), (None, oid)]:
            cases.append(Case(f"destroy {path} {ident} {user}", f"{path}/outcomes/{ident}", user,
                              method="DELETE", accept=HTML, write=True))
    return cases


SETS["grading"] = grading
runpy.run_path(str(driver / "diff.py"), run_name="__main__")
