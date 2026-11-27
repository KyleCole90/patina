"""Gate 1: SIS ids in submissions_api#update/show and annotation_notification's
api_find on a non-numeric id, Rails vs Rust. Twin students (a: Rails, b: Rust)
for writes; reads go to both servers for the same student."""
import json, re, sys, urllib.parse, urllib.request, urllib.error
rails, rust, s = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
def req(base, method, path, who, form=None):
    h = {"Host": "www.example.com", "X-Canvas-Test-Pseudonym": str(s[who]), "X-Canvas-Test-Forgery": "0",
         "X-Canvas-Test-Domain-Root-Account": str(s["root"]), "X-Canvas-Test-Reset": "1"}
    data = urllib.parse.urlencode(form).encode() if form is not None else None
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=data, headers=h, method=method))
    except urllib.error.HTTPError as e:
        r = e
    body = r.read().decode()
    return r.status, body
def norm(t):
    t = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ", "T", t)
    t = t.replace(str(s["sa"]), "UID").replace(str(s["sb"]), "UID").replace(s["usa"], "USIS").replace(s["usb"], "USIS")
    return re.sub(r'"(id|preview_url)":("[^"]*"|\d+)', r'"\1":X', t)
c, a = s["course"], s["a"]
cases = [  # (who, method, path for side a/b, form)
    ("teacher", "PUT", lambda u, us: f"/api/v1/courses/sis_course_id:{s['csis']}/assignments/{a}/submissions/sis_user_id:{us}.json", {"submission[posted_grade]": "7"}),
    ("teacher", "PUT", lambda u, us: f"/api/v1/courses/{c}/assignments/{a}/submissions/sis_user_id:{us}", {"comment[text_comment]": "ok"}),
    ("teacher", "GET", lambda u, us: f"/api/v1/courses/sis_course_id:{s['csis']}/assignments/{a}/submissions/sis_user_id:{us}", None),
    ("teacher", "PUT", lambda u, us: f"/api/v1/courses/{c}/assignments/{a}/submissions/sis_user_id:nobody", {"submission[posted_grade]": "7"}),
    ("teacher", "PUT", lambda u, us: f"/api/v1/courses/sis_course_id:nope/assignments/{a}/submissions/{u}", {"submission[posted_grade]": "7"}),
    ("admin", "POST", lambda u, us: f"/api/v1/courses/{c}/assignments/invalid/submissions/{u}/annotation_notification", lambda u: {"author_id": str(u)}),
    ("teacher", "POST", lambda u, us: f"/api/v1/courses/{c}/assignments/invalid/submissions/{u}/annotation_notification", lambda u: {"author_id": str(u)}),
]
same = 0
for who, m, p, f in cases:
    fa, fb = (f(s["sa"]), f(s["sb"])) if callable(f) else (f, f)
    x = req(rails, m, p(s["sa"], s["usa"]), who, fa)
    y = req(rust, m, p(s["sb"], s["usb"]), who, fb)
    ok = (x[0], norm(x[1])) == (y[0], norm(y[1])); same += ok
    print("SAME" if ok else "DIFF", x[0], y[0], who, m, p("U", "S"))
    if not ok:
        a_, b_ = norm(x[1]), norm(y[1])
        i = next((k for k in range(min(len(a_), len(b_))) if a_[k] != b_[k]), min(len(a_), len(b_)))
        print("  rails:", a_[max(0, i-200):i+300]); print("  rust: ", b_[max(0, i-200):i+300])
print(f"{same} of {len(cases)} identical")
