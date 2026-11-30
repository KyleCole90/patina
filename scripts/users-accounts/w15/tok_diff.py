import json, re, sys
sys.path.insert(0, __file__.rsplit("/", 1)[0])
from common import send
base, s = sys.argv[1], json.load(open(sys.argv[2]))
def norm(b):
    try: j = json.loads(b)
    except ValueError: return b
    t = json.dumps(j, sort_keys=True)
    t = re.sub(r'"(id|user_id|developer_key_id)": \d+', r'"\1": "X"', t)
    t = re.sub(r'"(created_at|updated_at|last_used_at|expires_at)": "[^"]*"', r'"\1": "T"', t)
    t = re.sub(r'"token_hint": "[^"]*"', '"token_hint": "H"', t)
    return t
out = []
for n, who, tid, meth in [("other refused", s["other"], s["t1"], "DELETE"),
                          ("id", s["who"], s["t1"], "DELETE"),
                          ("hint", s["who"], s["hint2"], "delete"),
                          ("put", s["who"], s["t3"], "PUT"),
                          ("bogus method", s["who"], s["t3"], "PATCHY")]:
    form = {"_method": meth}
    if meth == "PUT": form["token[purpose]"] = "renamed"
    st, ct, b = send(base, "POST", f"/api/v1/users/self/tokens/{tid}", who=who, form=form)
    out.append([n, [st, ct, norm(b)]])
print(json.dumps(out))
