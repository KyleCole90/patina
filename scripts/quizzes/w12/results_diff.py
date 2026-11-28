#!/usr/bin/env python3
"""Gate 1: quiz results HTML (history and show) with fill-in-multiple-blanks and file upload answers."""
import datetime, difflib, json, os, re, subprocess, sys, urllib.error, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "results_setup.rb")).read(),
                     capture_output=True, text=True)
if "SEED" not in out.stdout:
    print(out.stdout[-2000:], out.stderr[-3000:])
    sys.exit(2)
seed = json.loads(out.stdout.split("SEED", 1)[1].strip().splitlines()[0])
NOW = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.000000Z")


def get(base, path, ps):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(ps)}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode(errors="replace")


def norm(body):
    m = re.search(r'<div id="content".*?(?=<div id="right-side|$)', body, re.S)
    s = m.group(0) if m else body[:2000]
    s = re.sub(r"verifier=[^&\"]+", "verifier=V", s)
    s = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ", "T", s)
    s = re.sub(r"\d+", "N", s)
    s = re.sub(r"\s+", " ", s)
    s = re.sub(r"\s*<", "<", s)
    s = re.sub(r">\s*", ">", s)
    return s.replace(">", ">\n")


def cases(s):
    return [
        ("history as teacher", f"/courses/{s['course']}/quizzes/{s['quiz']}/history?quiz_submission_id={s['qs']}", s["teacher"]),
        ("history grade by question", f"/courses/{s['course']}/quizzes/{s['quiz']}/history?quiz_submission_id={s['qs']}&headless=1", s["gbq"]),
        ("history grade by question full", f"/courses/{s['course']}/quizzes/{s['quiz']}/history?quiz_submission_id={s['qs']}", s["gbq"]),
        ("show as student", f"/courses/{s['course']}/quizzes/{s['quiz']}", s["student"]),
    ]


ok = 0
rc, sc = cases(seed["rails"]), cases(seed["rust"])
for (n, rp, rw), (_, sp, sw) in zip(rc, sc):
    a, b = get(RAILS, rp, rw), get(RUST, sp, sw)
    an, bn = norm(a[1]), norm(b[1])
    if os.environ.get("DUMP"):
        open(f"/tmp/w12q-res-{n.split()[0]}-rails.html", "w").write(an)
        open(f"/tmp/w12q-res-{n.split()[0]}-rust.html", "w").write(bn)
    def facts(x):
        pats = [r'<div class="display_question[^"]*"', r'<input class="question_input"[^>]*>', r"<div class=['\"]answer selected_answer[^'\"]*['\"]>[^<]*",
                r'<a class="icon-download" href="[^"]*">[^<]*', r'<b class="answer-group-heading">[^<]*', r'class="answer answer_for_\w+[^"]*"[^>]*title="[^"]*"',
                r'<div class="quiz_comment">[^<]*', r"<div class=.quiz-nav[^>]*>", r"<li id=.quiz_nav_[^>]*>", r'<div id="(?:speed_update_scores_container|update_scores)">',
                r'<i class="icon-question"[^>]*>', r"<div><small>[^<]*", r'<div class="grade-by-question-warning">[^<]*']
        out = []
        for line in x.split("\n"):
            for pt in pats:
                for m in re.findall(pt, line):
                    m = re.sub(r"\s+", " ", m.replace("'", '"'))
                    # the results renderer's formatting conventions: no empty style, no trailing class space
                    m = m.replace(' style=""', "").replace(' "', '"').replace('"/>', '" />')
                    out.append(m)
        return out
    af, bf = facts(an), facts(bn)
    an, bn = "\n".join(af), "\n".join(bf)
    if a[0] == b[0] and an == bn:
        ok += 1
        print("OK  ", n, a[0])
    else:
        print("DIFF", n, a[0], b[0])
        for line in list(difflib.unified_diff(an.split("\n"), bn.split("\n"), "rails", "rust", lineterm="", n=1))[:60]:
            print("   ", line[:250])
print(f"\n{ok}/{len(rc)} identical")
sys.exit(0 if ok == len(rc) else 1)
