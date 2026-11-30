"""Gate 1: gradebooks#grade_summary score details rows (graph, title, stats) for a
teacher (sees graphs without statistics) and the student. Usage: RAILS RUST SETUP_JSON"""
import difflib, json, re, sys, urllib.error, urllib.request
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
def get(base, path, p):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(p)}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode()
def norm(x):
    x = re.sub(r"\s+", " ", x)
    x = re.sub(r">\s+", ">", x)
    x = re.sub(r"\s+<", "<", x)
    x = re.sub(r"\s+>", ">", x)
    return x.strip()
def details(html):
    html = norm(html)
    rows = re.findall(r'<tr id="grade_info_(\d+)".*?(?=<tr id="comments_thread_\1")', html, re.S)
    rows = re.findall(r'<tr id="grade_info_\d+".*?(?=<tr id="comments_thread_)', html, re.S)
    links = re.findall(r'<a href="#" class="toggle_score_details_link[^>]*>', html)
    links = [re.sub(r"\s+", " ", l) for l in links]
    return [norm(x) for x in links + rows]
c, sid = S["course"], S["student"]
cases = [("teacher", S["tp"], f"/courses/{c}/grades/{sid}"), ("student", S["sp"], f"/courses/{c}/grades")]
same = total = 0
for who, p, path in cases:
    a, b = get(RAILS, path, p), get(RUST, path, p)
    da, db = details(a[1]), details(b[1])
    ok = a[0] == b[0] and da == db
    total += 1; same += ok
    print("SAME" if ok else "DIFF", a[0], b[0], who, len(da), "rows")
    if not ok:
        print("\n".join(difflib.unified_diff(da, db, "rails", "rust", lineterm="", n=0))[:4000])
print(f"{same} of {total} identical")
sys.exit(0 if same == total else 1)
