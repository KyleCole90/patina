#!/usr/bin/env python3
"""Wave 15 Gate 1 for accepting student enrollment invitations through
GraphQL (AcceptEnrollmentInvitation / RejectEnrollmentInvitation) and REST
(enrollments/:id/accept and /reject): the response, and the enrollment's
workflow state, its enrollment_states row and whether the user was touched.
Twin courses. A section that ended is not invited by date.
Usage: http_diff.py SLOT"""
import base64, json, os, re, subprocess, sys, urllib.request, urllib.error
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '../..')); from served import rust_served  # noqa: E402
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "courses-groups"))
import pagediff
from pagediff import RAILS, RUST, RC, setup
HERE = os.path.dirname(os.path.abspath(__file__))

def send(base, path, pseudo, body=None):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(pseudo)}
    data = None
    if body is not None:
        h["Content-Type"] = "application/json"
        data = json.dumps(body).encode()
    try:
        r = pagediff.opener.open(urllib.request.Request(base + path, data=data, headers=h, method="POST"), timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    served = rust_served(r.headers)
    return r.status, r.read().decode(), served

def state(row, since):
    code = f'''e = Enrollment.find({row["enrollment"]}); s = EnrollmentState.find_by(enrollment_id: e.id)
sc = Score.where(enrollment_id: e.id).order(:course_score, :assignment_group_id, :grading_period_id).map {{ |x| [x.workflow_state, x.course_score, x.assignment_group_id.nil?, x.grading_period_id, x.current_score, x.final_score, x.unposted_current_score] }}
jobs = Delayed::Job.where("created_at > ?", Time.parse("{since}")).where("handler LIKE ? OR singleton LIKE ?", "%{row["user"]}%", "%{row["user"]}%").map {{ |j| j.tag }}.sort
fav = Favorite.where(user_id: {row["user"]}).count
puts JSON.generate([e.workflow_state, s && [s.state, s.state_is_current, s.access_is_current, s.restricted_access], User.find({row["user"]}).updated_at.year > 2001, sc, jobs, fav])'''
    out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner", code], stderr=subprocess.DEVNULL, text=True)
    return out.strip().splitlines()[-1]

def norm(text, d):
    for k, r in d["rows"].items():
        rid = base64.b64encode(f"Enrollment-{r['enrollment']}".encode()).decode()
        text = text.replace(rid, f"<{k}>").replace(r["uuid"], f"<{k}-uuid>")
        text = re.sub(rf"(?<!\d){r['enrollment']}(?!\d)", f"<{k}>", text)
    cid = base64.b64encode(f"Course-{d['course']}".encode()).decode()
    return re.sub(rf"(?<!\d){d['course']}(?!\d)", "<course>", text.replace(cid, "<course-id>"))

# the frontend's documents (Rust serves the operations it knows by their text)
MUT = {"accept": """
  mutation AcceptEnrollmentInvitation($enrollmentUuid: String!) {
    acceptEnrollmentInvitation(input: {enrollmentUuid: $enrollmentUuid}) {
      success
      enrollment {
        id
        course {
          id
          name
        }
      }
      errors {
        message
      }
    }
  }
""", "reject": """
  mutation RejectEnrollmentInvitation($enrollmentUuid: String!) {
    rejectEnrollmentInvitation(input: {enrollmentUuid: $enrollmentUuid}) {
      success
      enrollment {
        id
      }
      errors {
        message
      }
    }
  }
"""}
CASES = [("graphql accept student", "accept", "student", "gql"), ("graphql accept teacher", "accept", "teacher", "gql"),
         ("graphql accept student as other user", "accept", "student2", "gql-wrong-user")]
s = setup(f"{HERE}/accept_setup.rb")
ok = total = 0
for name, op, who, via in CASES:
    res = {}
    for side, base in (("rails", RAILS), ("rust", RUST)):
        d = s[side]; r = d["rows"][who]
        if via == "gql-wrong-user":
            st, txt, served = send(base, "/api/graphql", d["rows"]["teacher"]["pseudonym"], {"query": MUT[op], "variables": {"enrollmentUuid": r["uuid"]}})
        elif via == "gql":
            st, txt, served = send(base, "/api/graphql", r["pseudonym"], {"query": MUT[op], "variables": {"enrollmentUuid": r["uuid"]}})
        else:
            st, txt, served = send(base, f"/api/v1/courses/{d['course']}/enrollments/{r['enrollment']}/{op}", r["pseudonym"])
        res[side] = (st, norm(txt, d), state(r, d["since"]), served)
    a, b = res["rails"], res["rust"]
    good = a[:3] == b[:3] and b[3]
    total += 1; ok += good
    print(("same " if good else "DIFF ") + f"{name} status={a[0]} state={a[2]} served={'rust' if b[3] else 'fallback'}")
    if not good:
        print("  rails", a); print("  rust ", b)
print(f"{ok}/{total} identical")
sys.exit(ok != total)
