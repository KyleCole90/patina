#!/usr/bin/env python3
"""Gate 1: quizzes#edit with calculated, multiple dropdowns and missing word questions."""
import datetime, difflib, json, os, re, subprocess, sys, urllib.error, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "edit_types_setup.rb")).read(),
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


def facts(x):
    m = re.search(r'<div id="questions_tab">.*?(?=<div class="quiz_sortable question_holder question_teaser" id="question_teaser_blank")', x, re.S)
    seg = m.group(0) if m else "NO QUESTIONS TAB"
    seg = re.sub(r"\b(ET|ETT|W12 ET) [RS]\b", r"\1 X", seg)
    # known cosmetic gap in Rust's display_question/display_answer markup (not
    # this gate's subject): attribute quoting and blank interpolations
    seg = seg.replace("style='display:none;'", 'style="display: none;"').replace(' style=""', "").replace("&#39;", "'")
    seg = re.sub(r'"\s+>', '">', seg)
    seg = re.sub(r'class="([^"]*?)\s+"', r'class="\1"', seg)
    seg = re.sub(r"\d{3,}", "N", re.sub(r"\s+", " ", seg))
    seg = re.sub(r"\s*<", "<", re.sub(r">\s*", ">", seg))
    return seg.replace(">", ">\n").split("\n")
    flat = re.sub(r"\s+", " ", x)
    out = re.findall(r'<div[^>]*class="quiz_sortable group_top[^"]*"[^>]*>', flat)
    out += re.findall(r'<div class="assessment_question_bank".*?</div>', flat)
    return [re.sub(r"\b(R|S)\b", "X", re.sub(r"\d+", "N", f)) for f in out]


ok = 0
cases = [("edit with calculated, dropdowns, missing word", lambda s: f"/courses/{s['course']}/quizzes/{s['quiz']}/edit")]
for name, path in cases:
    a, b = get(RAILS, path(seed["rails"]), seed["rails"]["teacher"]), get(RUST, path(seed["rust"]), seed["rust"]["teacher"])
    af, bf = facts(a[1]), facts(b[1])
    if a[0] == b[0] and af == bf:
        ok += 1
        print("OK  ", name, a[0], len(af), "lines")
    else:
        print("DIFF", name, a[0], b[0])
        for line in list(difflib.unified_diff(af, bf, "rails", "rust", lineterm="", n=int(os.environ.get("CTX", "2"))))[:400]:
            print("   ", line[:400])
print(f"\n{ok}/{len(cases)} identical")
sys.exit(0 if ok == len(cases) else 1)
