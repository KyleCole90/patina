"""Gate 1: assignments#new with submission_type_selection tools. Compared: status and
the page with per-request values and per-server ids masked. Usage: RAILS RUST SETUP DB"""
import difflib, json, re, sys, urllib.error, urllib.request
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
def get(base, path, p):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(p)}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h), timeout=90)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode()
VOL = [r'name="authenticity_token" value="[^"]*"', r'"AUTHENTICITY_TOKEN":"[^"]*"', r'"REQUEST_ID":"[^"]*"',
       r'content="[A-Za-z0-9+/=]{40,}"', r'"timeZoneOffset":-?\d+', r'"current_user_uuid":"[^"]*"',
       r'"current_user_usage_metrics_id":"[^"]*"', r'"user_cache_key":"[^"]*"', r'"secure_params":"[^"]*"',
       r'outcome_groups/\d+', r'"id":"\d+"(?=,\s*"(name|title|vendor_guid)")', r'"assignment_group_id":"\d+"', r'"ASSIGNMENT_GROUPS":\[\{"id":"\d+"']
def norm(t, side):
    for pat in VOL:
        t = re.sub(pat, "VOL", t)
    for k, v in S[side].items():
        t = re.sub(rf"(?<![\d.]){v}(?!\d)", k.upper(), t)
    t = re.sub(r"\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b", "UUID", t)
    return re.sub(r"\s+", " ", t).strip()
res = []
for base, side in ((RAILS, "rails"), (RUST, "rust")):
    w = S[side]
    st, body = get(base, f"/courses/{w['course']}/assignments/new", w["t"])
    res.append((st, norm(body, side)))
ok = res[0] == res[1]
print("SAME" if ok else "DIFF", res[0][0], res[1][0], "assignments#new")
if not ok:
    sa, sb = re.split(r"(?<=[>,])", res[0][1]), re.split(r"(?<=[>,])", res[1][1])
    print("\n".join(list(difflib.unified_diff(sa, sb, "rails", "rust", lineterm="", n=1))[:400]))
print(f"{int(ok)} of 1 identical")
sys.exit(0 if ok else 1)
