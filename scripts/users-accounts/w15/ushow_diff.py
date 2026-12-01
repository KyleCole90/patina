import json, sys
sys.path.insert(0, __file__.rsplit("/", 1)[0])
from common import send, squash
base, s = sys.argv[1], json.load(open(sys.argv[2]))
st, ct, b = send(base, "GET", f"/users/{s['u']}", who=s["admin"], accept="text/html")
print(json.dumps([["show", [st, ct, squash(b)]], ["state", s["e"]]]))
