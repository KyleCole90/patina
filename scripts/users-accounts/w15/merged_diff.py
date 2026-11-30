import json, re, sys
sys.path.insert(0, __file__.rsplit("/", 1)[0])
from common import send
base, s = sys.argv[1], json.load(open(sys.argv[2]))
ids = {str(v): k for k, v in s.items()}
def norm(b):
    try: j = json.loads(b)
    except ValueError: return b
    t = json.dumps(j, sort_keys=True)
    t = re.sub(r'\b(\d+)\b', lambda m: "<" + ids.get(m.group(1), "n") + ">", t)
    t = re.sub(r'"(created_at)": "[^"]*"', r'"\1": "T"', t)
    return t
out = []
for who in ("sa", "ra", "nobody"):
    for tgt in ("a", "b", "x", "y", "lone"):
        st, ct, b = send(base, "GET", f"/api/v1/users/{s[tgt]}", who=s[who])
        out.append([f"{who}->{tgt}", [st, ct, norm(b)]])
print(json.dumps(out))
