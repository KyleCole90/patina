"""gradebooks#blank_submission (HTML, @headers = false, no authorization)."""
import re
DB_QUERIES = ["SELECT count(*) FROM error_reports"]

def cases(s):
    out = []
    for who in ["teacher_session", "student_session", "outsider_session", "admin_session", "teacher", None]:
        out += [(who, "GET", f"/courses/{s['c1']}/gradebook/blank_submission", None),
                (who, "GET", f"/courses/{s['c2']}/gradebook/blank_submission", None)]
    out += [("teacher_session", "GET", "/courses/999999/gradebook/blank_submission", None),
            ("teacher_session", "GET", f"/courses/{s['c1']}/gradebook/blank_submission?x=1", None)]
    return out

def mask(b):
    # per-request nonces and timings Rails varies between its own runs
    if isinstance(b, (bytes, str)):
        t = b.decode() if isinstance(b, bytes) else b
        t = re.sub(r'nonce="[^"]*"', 'nonce=""', t)
        t = re.sub(r'authenticity_token" value="[^"]+"', 'authenticity_token" value=""', t)
        t = re.sub(r'<meta name="csrf-token" content="[^"]+"', '<meta name="csrf-token" content=""', t)
        return t
    return b
