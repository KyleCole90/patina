#!/usr/bin/env python3
"""Gate 1: blueprint child quiz edit forms with locked content and points."""
import datetime, difflib, json, os, re, subprocess, sys, urllib.error, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "bp_edit_setup.rb")).read(),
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
    s = re.sub(r'name="authenticity_token" value="[^"]*"', 'name="authenticity_token" value="TOKEN"', s)
    s = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ", "T", s)
    s = re.sub(r"\d+", "N", s)
    s = re.sub(r"\s+", " ", s)
    s = re.sub(r"\s*<", "<", s)
    s = re.sub(r">\s*", ">", s)
    return s.replace(">", ">\n")


def facts(x):
    """The edit form's blueprint-lock surfaces (the rest of the page has known markup gaps)."""
    one = lambda pat: (re.search(pat, x, re.S) or [None])[0] if re.search(pat, x, re.S) else "MISSING " + pat[:30]
    out = [
        one(r'<div class="form-control title" id="quiz-title-container">.*?(?=<div style="margin: Npx N Npx;">)'),
        one(r'<div style="margin: Npx N Npx;">.*?(?=<fieldset>)'),
        "delete_quiz_link x%d" % x.count('class="delete_quiz_link"'),
        "add_question_link btn x%d" % x.count('class="add_question_link btn"'),
        "add_question_group_link x%d" % x.count('class="add_question_group_link btn"'),
        "edit_question_link x%d" % x.count('class="edit_question_link no-hover"'),
        "delete_question_link x%d" % x.count('class="delete_question_link no-hover"'),
        "edit_group_link x%d" % x.count('class="edit_group_link group_display no-hover"'),
        "delete_group_link x%d" % x.count('class="delete_group_link group_display no-hover"'),
        "collapse_link x%d" % x.count('class="collapse_link group_display no-hover"'),
    ]
    out += re.findall(r"<input name='quiz_group\[(?:pick_count|question_points)\]'[^>]*>", x)
    out += re.findall(r'<input aria-describedby="question_points_message"[^>]*>', x)
    return [re.sub(r"\s+", " ", f) for f in out]


def cases(s):
    names = ["content+points", "points", "content", "unrestricted"]
    edits = [(f"child edit {n}", f"/courses/{s['child']}/quizzes/{q}/edit") for n, q in zip(names, s["quizzes"])]
    shows = [(f"child show {n}", f"/courses/{s['child']}/quizzes/{q}") for n, q in zip(names, s["quizzes"])]
    return edits + shows


def show_facts(x):
    """The show page's blueprint-lock surfaces: delete link, lock forms, edit button."""
    return ["delete_quiz_link x%d" % x.count('class="delete_quiz_link"'),
            "disabled delete x%d" % x.count('<a class="disabled" tabindex="-N" role="menuitem" aria-disabled=true>'),
            "quiz_lock_form x%d" % x.count('id="quiz_lock_form"'), "quiz_unlock_form x%d" % x.count('id="quiz_unlock_form"'),
            "edit button x%d" % x.count("quiz-edit-button")]


ok = 0
rc, sc = cases(seed["rails"]), cases(seed["rust"])
for (n, rp), (_, sp) in zip(rc, sc):
    a, b = get(RAILS, rp, seed["rails"]["teacher"]), get(RUST, sp, seed["rust"]["teacher"])
    pick = show_facts if " show " in n else facts
    an = pick(norm(re.sub(r"\b(R|S)\b", "X", a[1])))
    bn = pick(norm(re.sub(r"\b(R|S)\b", "X", b[1])))
    if os.environ.get("DUMP"):
        open(f"/tmp/w12q-bpe-{n.split()[-1]}-rails.html", "w").write("\n".join(an))
        open(f"/tmp/w12q-bpe-{n.split()[-1]}-rust.html", "w").write("\n".join(bn))
    if a[0] == b[0] and an == bn:
        ok += 1
        print("OK  ", n, a[0])
    else:
        print("DIFF", n, a[0], b[0])
        for line in list(difflib.unified_diff(an, bn, "rails", "rust", lineterm="", n=1))[:40]:
            print("   ", line[:250])
print(f"\n{ok}/{len(rc)} identical")
sys.exit(0 if ok == len(rc) else 1)
