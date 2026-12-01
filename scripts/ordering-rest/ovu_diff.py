"""Gate 1 for the ADHOC override update: each server updates its own copy of
the same fixture. Rails' student_ids must equal its pluck order read before the
request, Rust's its own, and the bodies must match with ids mapped. An outsider
is refused on both. Usage: RAILS RUST FIXTURES_JSON"""
import json, sys, urllib.error, urllib.request
RAILS, RUST, F = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
def call(base, path, p, body):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Pseudonym": str(p), "Content-Type": "application/json"}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=json.dumps(body).encode(), headers=h, method="PUT"), timeout=120)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode()
def norm(side, text):
    f = F[side]
    m = {f["ov"]: "OV", f["keep"]: "KEEP", **{s: f"S{i}" for i, s in enumerate(f["s"])}}
    try:
        v = json.loads(text)
    except ValueError:
        return text
    def walk(x):
        if isinstance(x, dict): return {k: (walk(v) if k not in ("assignment_id",) else "A") for k, v in x.items()}
        if isinstance(x, list): return [walk(i) for i in x]
        return m.get(x, x)
    return walk(v)
ok = 0
body = lambda side: {"assignment_override": {"student_ids": [F[side]["keep"]]}}
oa, ob = call(RAILS, F["rails"]["path"], F["rails"]["o"], body("rails")), call(RUST, F["rust"]["path"], F["rust"]["o"], body("rust"))
print("outsider", oa[0], ob[0], "SAME" if oa[0] == ob[0] and oa[1] == ob[1] else "DIFF"); ok += oa[0] == ob[0] and oa[1] == ob[1]
ra, rb = call(RAILS, F["rails"]["path"], F["rails"]["t"], body("rails")), call(RUST, F["rust"]["path"], F["rust"]["t"], body("rust"))
ja, jb = json.loads(ra[1]), json.loads(rb[1])
print("rails", ra[0], ja.get("student_ids"), "want", F["rails"]["order"])
print("rust ", rb[0], jb.get("student_ids"), "want", F["rust"]["order"])
c1 = ja.get("student_ids") == F["rails"]["order"]
c2 = jb.get("student_ids") == F["rust"]["order"]
c3 = ra[0] == rb[0] and norm("rails", ra[1]) == norm("rust", rb[1])
print("rails = its pluck order", c1, "| rust = its pluck order", c2, "| bodies equal (ids mapped)", c3)
if not c3: print(norm("rails", ra[1])); print(norm("rust", rb[1]))
ok += c1 and c2 and c3
print(f"{ok} of 2 identical")
sys.exit(0 if ok == 2 else 1)
