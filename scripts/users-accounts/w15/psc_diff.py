import json, re, sys
sys.path.insert(0, __file__.rsplit("/", 1)[0])
from common import send
base, s = sys.argv[1], json.load(open(sys.argv[2]))
def norm(b):
    try: j = json.loads(b)
    except ValueError: return b
    t = json.dumps(j, sort_keys=True)
    t = re.sub(r'"(id|user_id|account_id)": \d+', r'"\1": "X"', t)
    t = re.sub(r'"(created_at|updated_at)": "[^"]*"', r'"\1": "T"', t)
    return t
P = lambda u: f"/users/{u}/pseudonyms"
cases = [
    ("admin new login", s["admin"], s["stu_user"], {"unique_id": "new_user", "password": "qwertyui1", "password_confirmation": "qwertyui1"}),
    ("admin no password", s["admin"], s["other_user"], {"unique_id": "other2"}),
    ("duplicate", s["admin"], s["other_user"], {"unique_id": "stu@example.com"}),
    ("student refused", s["stu"], s["other_user"], {"unique_id": "sneaky"}),
    ("mismatch", s["admin"], s["stu_user"], {"unique_id": "mm", "password": "qwertyui1", "password_confirmation": "nope"}),
    ("explicit account", s["admin"], s["stu_user"], {"unique_id": "acct", "account_id": str(s["root"])}),
    ("nothing", s["admin"], s["stu_user"], {"sis_user_idx": "a"}),
]
out = []
for n, who, uid, ps in cases:
    st, ct, b = send(base, "POST", P(uid), who=who, json_body={"pseudonym": ps})
    out.append([n, [st, ct, norm(b)]])
print(json.dumps(out))
