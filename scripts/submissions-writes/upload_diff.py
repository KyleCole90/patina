"""Gate 1: web submissions#create with the form's attachments[*][uploaded_data]
names (files came through create_pending), Rails vs Rust on twin courses."""
import json, re, subprocess, sys, urllib.parse, urllib.request, urllib.error
rails, rust, s = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
def sql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", "canvas_test_5",
                           "-tA", "-c", q], capture_output=True, text=True).stdout.strip()
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k): return None
opener = urllib.request.build_opener(NoRedirect)
def post(base, c, name):
    h = {"Host": "www.example.com", "X-Canvas-Test-Pseudonym": str(c["p"]), "X-Canvas-Test-Forgery": "0",
         "X-Canvas-Test-Domain-Root-Account": str(s["root"]), "X-Canvas-Test-Reset": "1"}
    form = {"submission[submission_type]": "online_upload", "submission[attachment_ids]": str(c["att"]),
            "submission[comment]": "", "attachments[0][uploaded_data]": name}
    try:
        r = opener.open(urllib.request.Request(f"{base}/courses/{c['course']}/assignments/{c['a']}/submissions",
                                               data=urllib.parse.urlencode(form).encode(), headers=h, method="POST"))
    except urllib.error.HTTPError as e:
        r = e
    loc = (r.headers.get("Location") or "").replace(str(c["course"]), "C").replace(str(c["a"]), "A")
    row = sql(f"select workflow_state, submission_type, attempt, (attachment_ids = '{c['att']}') or attachment_ids is not null "
              f"from submissions where user_id={c['u']} and assignment_id={c['a']}")
    return r.status, loc, row
same = n = 0
for name in ("C:\\fakepath\\testfile4.txt", "testfile5.zip", "testfile4.txt"):
    x, y = post(rails, s["a"], name), post(rust, s["b"], name)
    ok = x == y; same += ok; n += 1
    print("SAME" if ok else "DIFF", name, x, y if not ok else "")
print(f"{same} of {n} identical")
