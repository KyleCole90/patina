import json, re, sys
sys.path.insert(0, __file__.rsplit("/", 1)[0])
from common import send
base, s = sys.argv[1], json.load(open(sys.argv[2]))
def norm(b):
    try: j = json.loads(b)
    except ValueError: return b
    t = json.dumps(j, sort_keys=True)
    t = re.sub(r'"id": %d' % s["other"], '"id": "OTHER"', t)
    t = re.sub(r'"(id|user_id)": \d+', r'"\1": "X"', t)
    t = re.sub(r'"(created_at|updated_at)": "[^"]*"', r'"\1": "T"', t)
    t = re.sub(r'"uuid": "[^"]*"', '"uuid": "U"', t)
    return t
U = f"/api/v1/accounts/{s['root']}/users"
form = {"enable_sis_reactivation": "1", "user[name]": "Test User", "user[skip_registration]": "true",
        "pseudonym[unique_id]": "test@example.com", "pseudonym[password]": "password123", "pseudonym[sis_user_id]": "12345",
        "communication_channel[skip_confirmation]": "true"}
out = []
def go(n, who, f):
    st, ct, b = send(base, "POST", U, who=who, form=f)
    out.append([n, [st, ct, norm(b)]])
go("nobody refused", s["nobody"], form)
go("active sis", s["sa"], dict(form, **{"pseudonym[sis_user_id]": "777", "pseudonym[unique_id]": "act2@example.com"}))
go("reactivate", s["sa"], form)
print(json.dumps(out))
