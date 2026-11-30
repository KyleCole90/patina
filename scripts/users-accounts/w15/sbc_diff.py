import json, sys
sys.path.insert(0, __file__.rsplit("/", 1)[0])
from common import send
base, s = sys.argv[1], json.load(open(sys.argv[2]))
r, out = s["root"], []
form = {"shared_brand_config[name]": "New", "shared_brand_config[brand_config_md5]": s["md5"]}
for n, m, p, f in [("create", "POST", f"/api/v1/accounts/{r}/shared_brand_configs", form),
                   ("update", "PUT", f"/api/v1/accounts/{r}/shared_brand_configs/{s['sbc']}", form),
                   ("destroy", "DELETE", f"/api/v1/shared_brand_configs/{s['sbc']}", None)]:
    out.append([n, send(base, m, p, form=f)])
out.append(["site_admins_at_setup", s["site_admins"]])
print(json.dumps(out))
