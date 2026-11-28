"""Gate 1: speedgrader provisional comment (web submissions#update), Rails vs Rust."""
import json, re, sys, urllib.parse, urllib.request, urllib.error
rails, rust, s = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
def post(base, c, form):
    h = {"Host": "www.example.com", "X-Canvas-Test-Pseudonym": str(c["p"]), "X-Canvas-Test-Forgery": "0",
         "X-Canvas-Test-Domain-Root-Account": str(s["root"]), "X-Canvas-Test-Reset": "1",
         "Accept": "application/json, text/javascript, */*; q=0.01", "X-Requested-With": "XMLHttpRequest"}
    form = {"_method": "PUT", "submission[assignment_id]": str(c["a"]), "submission[id]": str(c["u"]), **form}
    req = urllib.request.Request(f"{base}/courses/{c['course']}/assignments/{c['a']}/submissions/{c['u']}",
                                 data=urllib.parse.urlencode(form).encode(), headers=h, method="POST")
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode()
def norm(t, c):
    for k in ("course", "a", "u", "p"):
        t = t.replace(str(c[k]), k.upper())
    t = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ", "T", t)
    t = re.sub(r'"(id|anonymous_id|lti_id|lti_user_id|uuid|submission_id|provisional_grade_id|scorer_id|author_id|grader_id|user_id|assignment_id|root_account_id)": ?("[^"]*"|\d+)', r'"\1":X', t)
    return re.sub(r"\b\d{4,}\b", "N", t)
def walk(x, y, path="", ca=None, cb=None):
    if type(x) != type(y) or not isinstance(x, (dict, list)):
        if norm(json.dumps({path.rsplit(".",1)[-1]: x}), ca) != norm(json.dumps({path.rsplit(".",1)[-1]: y}), cb):
            print("   ", path, json.dumps(x)[:200], "|", json.dumps(y)[:200])
        return
    if isinstance(x, dict):
        if list(x) != list(y):
            print("   ", path, "keys", list(x), list(y))
        for k in sorted(set(x) | set(y)):
            walk(x.get(k), y.get(k), f"{path}.{k}", ca, cb)
    else:
        if len(x) != len(y):
            print("   ", path, "len", len(x), len(y))
        for i, (a_, b_) in enumerate(zip(x, y)):
            walk(a_, b_, f"{path}[{i}]", ca, cb)
same = n = 0
for role in ("teacher", "ta"):
    for form in ({"submission[comment]": "srsly", "submission[group_comment]": "0", "submission[draft_comment]": "false",
                  "submission[provisional]": "true"},):
        a, b = s[f"{role}_a"], s[f"{role}_b"]
        x, y = post(rails, a, form), post(rust, b, form)
        xn, yn = norm(x[1], a), norm(y[1], b)
        ok = (x[0], xn) == (y[0], yn); same += ok; n += 1
        print("SAME" if ok else "DIFF", x[0], y[0], role)
        if not ok:
            try:
                walk(json.loads(x[1]), json.loads(y[1]), "", a, b)
            except ValueError:
                print("  rails:", xn[:300]); print("  rust: ", yn[:300])
print(f"{same} of {n} identical")
