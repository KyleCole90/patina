#!/usr/bin/env python3
import json, sys, urllib.error, urllib.parse, urllib.request

rails_base, rust_base, setup_path = sys.argv[1:4]
d = json.load(open(setup_path))

def req(base, method, path, tok, body=None):
    hdrs = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Reset": "1"}
    if tok:
        hdrs["Authorization"] = f"Bearer {tok}"
    data = None
    if body is not None:
        hdrs["Content-Type"] = "application/x-www-form-urlencoded"
        data = urllib.parse.urlencode(body).encode()
    r = urllib.request.Request(f"{base}{path}", method=method, headers=hdrs, data=data)
    try:
        with urllib.request.urlopen(r, timeout=30) as resp:
            return resp.status, resp.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode("utf-8", "replace")

read_cases = [
    ("show_en_course", f"/api/v1/courses/{d['c_en']}", d["t_tok"]),
    ("settings_en_course", f"/api/v1/courses/{d['c_en']}/settings", d["t_tok"]),
    ("settings_is_course", f"/api/v1/courses/{d['c_is']}/settings", d["t_tok"]),
    ("users_en_course", f"/api/v1/courses/{d['c_en']}/users", d["t_tok"]),
    ("refused_settings_student", f"/api/v1/courses/{d['c_en']}/settings", d["s_tok"]),
    ("refused_anon", f"/api/v1/courses/{d['c_en']}/settings", None),
]

diffs = 0
for name, path, tok in read_cases:
    s1, b1 = req(rails_base, "GET", path, tok)
    s2, b2 = req(rust_base, "GET", path, tok)
    j1, j2 = json.loads(b1), json.loads(b2)
    if s1 == s2 and j1 == j2:
        print(f"PASS {name} ({s1})")
    else:
        diffs += 1
        print(f"FAIL {name}: rails={s1} rust={s2}\n  {j1}\n  {j2}")

# Update locale to "en", then clear to ""
for step, form in [("update_locale_en", {"course[locale]": "en"}), ("update_locale_clear", {"course[locale]": ""})]:
    s1, b1 = req(rails_base, "PUT", f"/api/v1/courses/{d['c_upd_rails']}", d["t_tok"], form)
    s2, b2 = req(rust_base, "PUT", f"/api/v1/courses/{d['c_upd_rust']}", d["t_tok"], form)
    j1, j2 = json.loads(b1), json.loads(b2)
    for j in (j1, j2):
        for k in ("id", "name", "course_code", "uuid", "created_at", "calendar"): j.pop(k, None)
    if s1 == s2 == 200 and j1 == j2:
        print(f"PASS {step} (locale={j2.get('locale')!r})")
    else:
        diffs += 1
        print(f"FAIL {step}: rails={s1} rust={s2}\n  {j1}\n  {j2}")

# Refused student update
s1, _ = req(rails_base, "PUT", f"/api/v1/courses/{d['c_en']}", d["s_tok"], {"course[locale]": "en"})
s2, _ = req(rust_base, "PUT", f"/api/v1/courses/{d['c_en']}", d["s_tok"], {"course[locale]": "en"})
if s1 == s2:
    print(f"PASS refused_update_student ({s1})")
else:
    diffs += 1
    print(f"FAIL refused_update_student: rails={s1} rust={s2}")

sys.exit(1 if diffs else 0)
