import json, re, sys
sys.path.insert(0, __file__.rsplit("/", 1)[0])
from common import send, squash
base, s = sys.argv[1], json.load(open(sys.argv[2]))
def norm(b):
    b = squash(b)
    b = re.sub(r'(nonce|csrf_token|authenticity_token)[^>]*?(value|content)="[^"]*"', r'\1 X', b)
    b = re.sub(r'"(csrf|nonce|request_id|session_id|uuid)"\s*:\s*"[^"]*"', r'"\1":"X"', b)
    b = re.sub(r'\d{4}-\d\d-\d\dT[\d:.]+Z?', 'T', b)
    b = re.sub(r'\b\d{3,}\b', 'N', b)
    return b
U = f"/api/v1/courses/{s['c']}/users.json"
cases = [("page invalid", U + "?page=invalid", s["t"], "application/json"),
         ("page 0", U + "?page=0", s["t"], "application/json"),
         ("page -1", U + "?page=-1", s["t"], "application/json"),
         ("page 5", U + "?page=5", s["t"], "application/json"),
         ("outsider invalid", U + "?page=invalid", s["s"], "application/json"),
         ("anon invalid", U + "?page=invalid", None, "application/json"),
         ("profile null", "/profile/null?cartridge=http%3A%2F%2Fx%2Ffiles%2F1", s["t"], "text/html"),
         ("profile null anon", "/profile/null", None, "text/html"),
         ("profile null json", "/profile/null", s["t"], "application/json"),
         ("profile observees", "/profile/observees", s["t"], "text/html")]
out = []
for n, p, who, acc in cases:
    st, ct, b = send(base, "GET", p, who=who, accept=acc)
    out.append([n, [st, ct, norm(b)]])
print(json.dumps(out))
