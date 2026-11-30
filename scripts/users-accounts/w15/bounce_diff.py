import json, re, sys
sys.path.insert(0, __file__.rsplit("/", 1)[0])
from common import send, squash
base, s = sys.argv[1], json.load(open(sys.argv[2]))
def norm(b):
    b = squash(b)
    b = re.sub(r'(authenticity_token|csrf_token)[^>]*?(value|content)="[^"]*"', r'\1 X', b)
    b = re.sub(r'\d{4}-\d\d-\d\dT[\d:.]+Z?', 'T', b)
    return b
out = []
for n, who in [("bouncing", s["who"]), ("again", s["who"]), ("plain", s["plain"])]:
    st, ct, b = send(base, "GET", "/profile/settings", who=who, accept="text/html")
    out.append([n, [st, ct, "bouncing_communication_channels" in b or "problem with one of your contact methods" in b, norm(b)]])
print(json.dumps(out))
