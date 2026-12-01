#!/usr/bin/env python3
"""Gate 1: SpeedGrader comment with an uploaded file (PUT submissions/:id.text multipart)."""
import json, re, sys, urllib.request, urllib.error
rails, rust = sys.argv[1], sys.argv[2]
VERBOSE = len(sys.argv) > 3
s = json.load(sys.stdin)
B = "----WebKitFormBoundaryw16duf"
def body(fields, files):
    out = b""
    for k, v in fields:
        out += f'--{B}\r\nContent-Disposition: form-data; name="{k}"\r\n\r\n{v}\r\n'.encode()
    for k, name, ct, data in files:
        out += f'--{B}\r\nContent-Disposition: form-data; name="{k}"; filename="{name}"\r\nContent-Type: {ct}\r\n\r\n'.encode() + data + b"\r\n"
    return out + f"--{B}--\r\n".encode()
def put(base, side, who, student, comment, files, suffix=".text", iframe=False):
    d = s["sides"][side]
    fields = [("submission[assignment_id]", d["asg"]), ("submission[group_comment]", "0"), ("submission[comment]", comment),
              ("submission[draft_comment]", "false"), ("submission[user_id]", d[student])]
    # each side uploads its own bytes, so md5 dedupe stays within a side
    files = [(k, n, ct, data + side.encode()) for k, n, ct, data in files]
    h = {"Host": "www.example.com", "Accept": "application/json, text/javascript, */*; q=0.01", "X-Requested-With": "XMLHttpRequest",
         "Content-Type": f"multipart/form-data; boundary={B}",
         "X-Canvas-Test-Pseudonym": str(d[who])}
    if iframe:
        # ajaxJSONFiles' cloned form lacks handlingHTML5Files: a plain form POST
        fields.append(("_method", "PUT"))
        h["Accept"] = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"
        del h["X-Requested-With"]
    url = f"{base}/courses/{d['course']}/assignments/{d['asg']}/submissions/{d[student]}{suffix}"
    r = urllib.request.Request(url, data=body(fields, files), headers=h, method="POST" if iframe else "PUT")
    try: resp = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e: resp = e
    return resp.status, resp.headers.get("Content-Type"), resp.headers.get("Location"), resp.read().decode()
def norm(side, b):
    d = s["sides"][side]
    for k in ("course", "asg", "s1", "s2", "teacher"):
        b = re.sub(rf"(?<!\d){d[k]}(?!\d)", k.upper(), b)
    b = re.sub(r'"(id|attachment_id|folder_id|submission_id|context_id|grader_id|author_id|user_id|assignment_id)":\d+', r'"\1":0', b)
    b = re.sub(r'/(files|users)/\d+', r'/\1/0', b)
    b = re.sub(r'"root_attachment_id":\d+', '"root_attachment_id":"R"', b)
    b = re.sub(r'"md5":"[0-9a-f]+"', '"md5":"M"', b)
    # requests run on the real clock, so comments order by created_at as they do outside the gate
    b = re.sub(r'"20\d\d-\d\d-\d\dT[^"]*"', lambda m: m.group(0) if m.group(0).startswith('"2026-11-23') else '"NOW"', b)
    b = re.sub(r'(verifier|uuid)=[A-Za-z0-9]+', r'\1=V', b)
    b = re.sub(r'"(uuid|anonymous_id|lti_id|lti_user_id)":"[^"]*"', r'"\1":"X"', b)
    b = re.sub(r'(Teacher1|Student1|Student2|Course) [ab]', r'\1', b)
    return b
txt = ("text/plain", b"amazing file content\n")
cases = [
    ("teacher comment with a file", "teacher_p", "s1", "commenting", [("attachments[1][uploaded_data]", "amazing_file.txt", *txt)]),
    ("same file name again", "teacher_p", "s1", "again", [("attachments[0][uploaded_data]", "amazing_file.txt", *txt)]),
    ("iframe form post", "teacher_p", "s1", "framed", [("attachments[1][uploaded_data]", "framed.txt", *txt)], True),
    ("empty comment with a file", "teacher_p", "s1", "", [("attachments[2][uploaded_data]", "other.txt", *txt)]),
    ("student without a submission", "teacher_p", "s2", "to s2", [("attachments[1][uploaded_data]", "amazing_file.txt", *txt)]),
    ("student comments on own submission", "student_p", "s1", "mine", [("attachments[0][uploaded_data]", "s.txt", *txt)]),
    ("other student refused", "other_p", "s1", "x", [("attachments[0][uploaded_data]", "o.txt", *txt)]),
]
ok = 0
for name, who, student, comment, files, *iframe in cases:
    a, b = put(rails, "a", who, student, comment, files, iframe=bool(iframe)), put(rust, "b", who, student, comment, files, iframe=bool(iframe))
    na, nb = tuple(norm("a", str(x)) for x in a), tuple(norm("b", str(x)) for x in b)
    same = na == nb
    ok += same
    print("SAME" if same else "DIFF", name, a[0], b[0])
    if VERBOSE: print("   A", na[:3], na[3][:2500])
    if not same:
        print("   A", na[:3], "\n   B", nb[:3])
        x, y = na[3], nb[3]
        i = next((i for i in range(min(len(x), len(y))) if x[i] != y[i]), min(len(x), len(y)))
        print("   at", i, x[max(0, i - 150):i + 200], "\n   vs", y[max(0, i - 150):i + 200])
print(f"{ok}/{len(cases)} identical")
for side in "ab":
    d = s["sides"][side]
    print("IDS", side, d["course"], d["asg"])
