#!/usr/bin/env python3
"""Gate 1 for the enrollment notifications."""
import json, re, sys, urllib.request, urllib.error, urllib.parse
rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
def req(base, side, who, method, path, q):
    d = s["sides"][side]
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Now": s["now"], "X-Canvas-Test-Time-Frozen": "1",
         "X-Requested-With": "XMLHttpRequest"}
    if who: h["X-Canvas-Test-Pseudonym"] = str(d[who])
    path = re.sub(r"\{(\w+)\}", lambda m: str(d[m.group(1)]), path)
    q = [(k, re.sub(r"\{(\w+)\}", lambda m: str(d[m.group(1)]), v)) for k, v in q]
    r = urllib.request.Request(f"{base}{path}", data=urllib.parse.urlencode(q).encode(), headers=h, method=method)
    try: resp = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e: resp = e
    return resp.status, resp.read().decode()
def norm(side, body):
    d = s["sides"][side]
    for k in sorted(d, key=lambda k: -len(str(d[k]))):
        if isinstance(d[k], int): body = re.sub(rf"(?<!\d){d[k]}(?!\d)", k.upper(), body)
    body = re.sub(r'"(id|user_id|course_section_id|associated_user_id|role_id|enrollment_term_id|root_account_id|sis_import_id)":\d+', r'"\1":N', body)
    body = re.sub(r'"(created_at|updated_at|last_activity_at|start_at|end_at)":"[^"]*"', r'"\1":"X"', body)
    body = re.sub(r'"uuid":"[^"]*"', '"uuid":"U"', body)
    body = re.sub(r'(courses|users)/\d+', r'\1/N', body)
    body = re.sub(r'"(communication_channel_id|pseudonym_id|account_id)":\d+', r'"\1":N', body)
    body = re.sub(r'grades/\d+', 'grades/N', body)
    body = re.sub(r'course_[A-Za-z0-9]{40}\.ics', 'course_U.ics', body)
    body = re.sub(r'\b(teacher|teachertwo|limited|invone|invtwo|prereg|act|quiet|obs|selfie|euone|eutwo|offeree|resend)[ab]\b', r'\1', body)
    return re.sub(r'\b(Course|Self|Offer|Other) [ab]\b', r'\1', body)
E = "/api/v1/courses/{course}/enrollments"
def enr(user, extra=()):
    return [("enrollment[user_id]", "{%s}" % user), ("enrollment[type]", "StudentEnrollment")] + list(extra)
N = ("enrollment[notify]", "true")
cases = [
    ("invitation, immediate", "tp", "POST", E, enr("inv1", [N])),
    ("invitation, daily policy", "tp", "POST", E, enr("inv2", [N])),
    ("registration", "tp", "POST", E, enr("prereg", [N])),
    ("notification (active)", "tp", "POST", E, enr("act", [N, ("enrollment[enrollment_state]", "active")])),
    ("no notify", "tp", "POST", E, enr("quiet")),
    ("observer active", "tp", "POST", E, [("enrollment[user_id]", "{obs}"), ("enrollment[type]", "ObserverEnrollment"), N]),
    ("invite again (no change)", "tp", "POST", E, enr("inv1", [N])),
    ("student refused", "sp", "POST", E, enr("quiet", [N])),
    ("logged out", None, "POST", E, enr("quiet", [N])),
    ("self enrollment (accepted)", "sp", "POST", "/api/v1/courses/{sc}/enrollments",
     [("enrollment[user_id]", "self"), ("enrollment[self_enrollment_code]", "{code}")]),
    ("enroll_users", "tp", "POST", "/courses/{course}/enroll_users",
     [("user_tokens[]", "{eu1}"), ("user_tokens[]", "{eu2}"), ("role_id", "{role}")]),
    ("offer", "tp", "PUT", "/api/v1/courses/{oc}", [("offer", "true")]),
    ("re_send invitation", "tp", "POST", "/confirmations/{rs}/re_send", [("enrollment_id", "{rse}")]),
]
ok = 0
for name, who, method, path, q in cases:
    a, b = req(rails, "a", who, method, path, q), req(rust, "b", who, method, path, q)
    same = a[0] == b[0] and norm("a", a[1]) == norm("b", b[1])
    ok += same
    print("SAME" if same else "DIFF", name, a[0], b[0])
    if not same:
        x, y = norm("a", a[1]), norm("b", b[1])
        i = next((i for i in range(min(len(x), len(y))) if x[i] != y[i]), min(len(x), len(y)))
        print("   at", i, x[max(0, i - 150):i + 200], "\n   vs", y[max(0, i - 150):i + 200])
print(f"{ok}/{len(cases)} identical")
for side in "ab": print("IDS", side, side)
