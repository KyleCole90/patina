#!/usr/bin/env python3
"""Gate 1 HTTP differential + security/interoperability tests for `auth`.

Usage: http_diff.py RAILS_URL RUST_URL SETUP_JSON

Verifies:
  1. Read parity (status, headers, JSON body, default & canvas-string-ids)
  2. Write parity (tokens, communication_channels, pseudonyms, auth_providers, sso_settings)
  3. Bidirectional token & session cookie interoperability (Rust <-> Rails)
  4. OAuth2 authorization_code + PKCE S256 + refresh_token + revoke interop
  5. Failed-auth security refusals (wrong password, blank password, suspended pseudonym,
     deleted user, lockout/throttle, CSRF missing/forgery, open redirect in return_to,
     invalid OAuth2 client/secret/redirect_uri/code/PKCE, unauthorized API calls).
"""
import base64
import hashlib
import http.cookiejar
import json
import sys
import urllib.error
import urllib.parse
import urllib.request

rails_url, rust_url, setup_path = sys.argv[1], sys.argv[2], sys.argv[3]
S = json.load(open(setup_path))

HOST = "www.example.com"


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


OPENER = urllib.request.build_opener(NoRedirect())


def req(base, method, path, token=None, body=None, content_type=None, cookies=None, extra=None):
    headers = {"Host": HOST, "X-Canvas-Test-Reset": "1"}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    if cookies:
        headers["Cookie"] = "; ".join(f"{k}={v}" for k, v in cookies.items())
    data = None
    if body is not None:
        if isinstance(body, (dict, list)) and (content_type is None or "json" in content_type):
            data = json.dumps(body).encode("utf-8")
            headers["Content-Type"] = content_type or "application/json"
        elif isinstance(body, dict):
            data = urllib.parse.urlencode(body, doseq=True).encode("utf-8")
            headers["Content-Type"] = content_type
        elif isinstance(body, str):
            data = body.encode("utf-8")
            if content_type:
                headers["Content-Type"] = content_type
        else:
            data = body
            if content_type:
                headers["Content-Type"] = content_type
    if extra:
        headers.update(extra)
    r = urllib.request.Request(base + path, data=data, headers=headers, method=method)
    try:
        resp = OPENER.open(r, timeout=15)
        status = resp.status
        hdrs = resp.headers
        raw = resp.read()
    except urllib.error.HTTPError as e:
        status = e.code
        hdrs = e.headers
        raw = e.read()
    set_cookies = {}
    for sc in hdrs.get_all("Set-Cookie") or []:
        pair = sc.split(";", 1)[0]
        if "=" in pair:
            k, v = pair.split("=", 1)
            set_cookies[k.strip()] = v.strip()
    hmap = {k.lower(): v for k, v in hdrs.items()}
    return status, hmap, raw, set_cookies


def parse_json(raw):
    try:
        return json.loads(raw.decode("utf-8"))
    except Exception:
        return None


def norm(val, drop_keys=()):
    if isinstance(val, dict):
        return {k: norm(v, drop_keys) for k, v in val.items() if k not in drop_keys}
    if isinstance(val, list):
        return [norm(x, drop_keys) for x in val]
    return val


same = 0
diffs = 0
failures = []


def check(label, ok, detail=""):
    global same, diffs
    if ok:
        same += 1
    else:
        diffs += 1
        msg = f"FAIL [{label}]: {detail}"
        failures.append(msg)
        print(msg)


def diff_get(label, path, token=None, extra_list=(None, {"Accept": "application/json+canvas-string-ids"})):
    for extra in extra_list:
        a = req(rails_url, "GET", path, token=token, extra=extra)
        b = req(rust_url, "GET", path, token=token, extra=extra)
        tag = f"{label} {extra or ''}".strip()
        probs = []
        if a[0] != b[0]:
            probs.append(f"status rails={a[0]} rust={b[0]}")
        ja, jb = parse_json(a[2]), parse_json(b[2])
        if ja is not None or jb is not None:
            if ja != jb:
                probs.append(f"json differs:\n  rails={a[2][:400]!r}\n  rust ={b[2][:400]!r}")
        else:
            if a[0] in (301, 302, 303):
                if a[1].get("location") != b[1].get("location"):
                    probs.append(f"location rails={a[1].get('location')!r} rust={b[1].get('location')!r}")
        check(tag, not probs, "; ".join(probs))


# =====================================================================
# 1. READ PARITY
# =====================================================================
print("--- Section 1: Read parity ---")
root_id = S["root_account_id"]
s1 = S["student1"]
s2 = S["student2"]
adm = S["admin"]
prov = S["providers"]

diff_get("tokens#user_generated_tokens self", "/api/v1/users/self/user_generated_tokens", s1["token"])
diff_get("tokens#user_generated_tokens unauth", "/api/v1/users/self/user_generated_tokens", None)
diff_get("tokens#user_generated_tokens other forbidden", f"/api/v1/users/{s1['id']}/user_generated_tokens", s2["token"])
diff_get("tokens#show own", f"/api/v1/users/self/tokens/{s1['extra_token_id']}", s1["token"])
diff_get("tokens#show other forbidden", f"/api/v1/users/{s1['id']}/tokens/{s1['extra_token_id']}", s2["token"])
diff_get("tokens#show 404", "/api/v1/users/self/tokens/999999", s1["token"])

diff_get("comm_channels#index self", "/api/v1/users/self/communication_channels", s1["token"])
diff_get("comm_channels#index admin on student1", f"/api/v1/users/{s1['id']}/communication_channels", adm["token"])
diff_get("comm_channels#index student2 on student1", f"/api/v1/users/{s1['id']}/communication_channels", s2["token"])
diff_get("comm_channels#index unauth", f"/api/v1/users/{s1['id']}/communication_channels", None)

diff_get("pseudonyms#index user self", "/api/v1/users/self/logins", s1["token"])
diff_get("pseudonyms#index user admin", f"/api/v1/users/{s1['id']}/logins", adm["token"])
diff_get("pseudonyms#index user forbidden", f"/api/v1/users/{s1['id']}/logins", s2["token"])
diff_get("pseudonyms#index account admin", f"/api/v1/accounts/{root_id}/logins", adm["token"])
diff_get("pseudonyms#index account forbidden", f"/api/v1/accounts/{root_id}/logins", s1["token"])

diff_get("auth_providers#index admin", f"/api/v1/accounts/{root_id}/authentication_providers", adm["token"])
diff_get("auth_providers#index forbidden", f"/api/v1/accounts/{root_id}/authentication_providers", s1["token"])
diff_get("auth_providers#show saml admin", f"/api/v1/accounts/{root_id}/authentication_providers/{prov['saml_id']}", adm["token"])
diff_get("auth_providers#show cas admin", f"/api/v1/accounts/{root_id}/authentication_providers/{prov['cas_id']}", adm["token"])
diff_get("auth_providers#show canvas student", f"/api/v1/accounts/{root_id}/authentication_providers/canvas", s1["token"])
diff_get("auth_providers#show saml student forbidden", f"/api/v1/accounts/{root_id}/authentication_providers/{prov['saml_id']}", s1["token"])
diff_get("auth_providers#show 404 admin", f"/api/v1/accounts/{root_id}/authentication_providers/999999", adm["token"])
diff_get("auth_providers#show 403 student on missing", f"/api/v1/accounts/{root_id}/authentication_providers/999999", s1["token"])

diff_get("sso_settings#show admin", f"/api/v1/accounts/{root_id}/sso_settings", adm["token"])
diff_get("sso_settings#show forbidden", f"/api/v1/accounts/{root_id}/sso_settings", s1["token"])

diff_get("login#new redirect", "/login", None, extra_list=(None,))
diff_get("login#new bad id 404", "/login/nonexistent_provider_xyz", None, extra_list=(None,))


# =====================================================================
# 2. WRITE PARITY + BIDIRECTIONAL TOKEN INTEROP
# =====================================================================
print("--- Section 2: Write parity & bidirectional token interop ---")

# 2a. Token create/update/destroy + bidirectional Rails <-> Rust acceptance
r_tok = req(rails_url, "POST", "/api/v1/users/self/tokens", token=s1["token"],
            body={"token": {"purpose": "rails_minted_tok"}})
u_tok = req(rust_url, "POST", "/api/v1/users/self/tokens", token=s1["token"],
            body={"token": {"purpose": "rust_minted_tok"}})
check("tokens#create status", r_tok[0] == 200 and u_tok[0] == 200, f"rails={r_tok[0]} rust={u_tok[0]}")
rj, uj = parse_json(r_tok[2]) or {}, parse_json(u_tok[2]) or {}
check("tokens#create keys match", set(rj.keys()) == set(uj.keys()), f"rails={sorted(rj.keys())} rust={sorted(uj.keys())}")
rails_real_token = rj.get("visible_token")
rust_real_token = uj.get("visible_token")
check("tokens#create visible_token present", bool(rails_real_token) and bool(rust_real_token), f"r={bool(rails_real_token)} u={bool(rust_real_token)}")

# PROVE BIDIRECTIONAL TOKEN ACCEPTANCE:
if rust_real_token:
    use_rust_on_rails = req(rails_url, "GET", "/api/v1/users/self/user_generated_tokens", token=rust_real_token)
    check("INTEROP: Rust-issued API token accepted by Rails", use_rust_on_rails[0] == 200,
          f"status={use_rust_on_rails[0]} body={use_rust_on_rails[2][:200]!r}")
if rails_real_token:
    use_rails_on_rust = req(rust_url, "GET", "/api/v1/users/self/user_generated_tokens", token=rails_real_token)
    check("INTEROP: Rails-issued API token accepted by Rust", use_rails_on_rust[0] == 200,
          f"status={use_rails_on_rust[0]} body={use_rails_on_rust[2][:200]!r}")

# Update & destroy tokens on both
if rj.get("id") and uj.get("id"):
    ru = req(rails_url, "PUT", f"/api/v1/users/self/tokens/{rj['id']}", token=s1["token"],
             body={"token": {"purpose": "updated_purpose"}})
    uu = req(rust_url, "PUT", f"/api/v1/users/self/tokens/{uj['id']}", token=s1["token"],
             body={"token": {"purpose": "updated_purpose"}})
    check("tokens#update parity", ru[0] == 200 and uu[0] == 200 and (parse_json(ru[2]) or {}).get("purpose") == (parse_json(uu[2]) or {}).get("purpose"),
          f"rails={ru[0]} rust={uu[0]}")

    rd = req(rails_url, "DELETE", f"/api/v1/users/self/tokens/{rj['id']}", token=s1["token"])
    ud = req(rust_url, "DELETE", f"/api/v1/users/self/tokens/{uj['id']}", token=s1["token"])
    check("tokens#destroy parity", rd[0] == 200 and ud[0] == 200, f"rails={rd[0]} rust={ud[0]}")

    # Revoked Rust token must now be refused by Rails too
    if rust_real_token:
        rev_check = req(rails_url, "GET", "/api/v1/users/self/user_generated_tokens", token=rust_real_token)
        check("SECURITY: Deleted Rust token refused by Rails", rev_check[0] == 401, f"status={rev_check[0]}")

# 2b. Communication channels create/destroy parity
r_cc = req(rails_url, "POST", "/api/v1/users/self/communication_channels", token=s1["token"],
           body={"communication_channel": {"address": "cc_rails_diff@example.com", "type": "email"}, "skip_confirmation": True})
u_cc = req(rust_url, "POST", "/api/v1/users/self/communication_channels", token=s1["token"],
           body={"communication_channel": {"address": "cc_rust_diff@example.com", "type": "email"}, "skip_confirmation": True})
check("comm_channels#create status", r_cc[0] == 200 and u_cc[0] == 200, f"rails={r_cc[0]} rust={u_cc[0]}")
rcj, ucj = parse_json(r_cc[2]) or {}, parse_json(u_cc[2]) or {}
check("comm_channels#create keys match", set(rcj.keys()) == set(ucj.keys()), f"rails={sorted(rcj.keys())} rust={sorted(ucj.keys())}")
if rcj.get("id") and ucj.get("id"):
    r_ccd = req(rails_url, "DELETE", f"/api/v1/users/self/communication_channels/{rcj['id']}", token=s1["token"])
    u_ccd = req(rust_url, "DELETE", f"/api/v1/users/self/communication_channels/{ucj['id']}", token=s1["token"])
    check("comm_channels#destroy status", r_ccd[0] == 200 and u_ccd[0] == 200, f"rails={r_ccd[0]} rust={u_ccd[0]}")

# 2c. Pseudonyms create/update/destroy parity
r_ps = req(rails_url, "POST", f"/api/v1/accounts/{root_id}/logins", token=adm["token"],
           body={"user": {"id": s1["id"]}, "login": {"unique_id": "ps_rails_diff@example.com", "password": "NewLoginPass1!"}})
u_ps = req(rust_url, "POST", f"/api/v1/accounts/{root_id}/logins", token=adm["token"],
           body={"user": {"id": s1["id"]}, "login": {"unique_id": "ps_rust_diff@example.com", "password": "NewLoginPass1!"}})
check("pseudonyms#create status", r_ps[0] == 200 and u_ps[0] == 200, f"rails={r_ps[0]} {r_ps[2][:200]!r} rust={u_ps[0]} {u_ps[2][:200]!r}")
rpj, upj = parse_json(r_ps[2]) or {}, parse_json(u_ps[2]) or {}
check("pseudonyms#create keys match", set(rpj.keys()) == set(upj.keys()), f"rails={sorted(rpj.keys())} rust={sorted(upj.keys())}")
if upj.get("id"):
    # Verify Rust-created pseudonym password works on RAILS login!
    r_login_rust_ps = req(rails_url, "POST", "/login/canvas",
                          body={"pseudonym_session[unique_id]": "ps_rust_diff@example.com", "pseudonym_session[password]": "NewLoginPass1!"},
                          content_type="application/x-www-form-urlencoded")
    check("INTEROP: Rust-hashed pseudonym password accepted by Rails login", r_login_rust_ps[0] == 302 and "_normandy_session" in r_login_rust_ps[3],
          f"status={r_login_rust_ps[0]} loc={r_login_rust_ps[1].get('location')!r}")
if rpj.get("id") and upj.get("id"):
    r_psu = req(rails_url, "PUT", f"/api/v1/accounts/{root_id}/logins/{rpj['id']}", token=adm["token"],
                body={"login": {"sis_user_id": "SIS_R_1"}})
    u_psu = req(rust_url, "PUT", f"/api/v1/accounts/{root_id}/logins/{upj['id']}", token=adm["token"],
                body={"login": {"sis_user_id": "SIS_U_1"}})
    check("pseudonyms#update status", r_psu[0] == 200 and u_psu[0] == 200, f"rails={r_psu[0]} rust={u_psu[0]}")
    r_psd = req(rails_url, "DELETE", f"/api/v1/users/{s1['id']}/logins/{rpj['id']}", token=adm["token"])
    u_psd = req(rust_url, "DELETE", f"/api/v1/users/{s1['id']}/logins/{upj['id']}", token=adm["token"])
    check("pseudonyms#destroy status", r_psd[0] == 200 and u_psd[0] == 200, f"rails={r_psd[0]} rust={u_psd[0]}")

# Duplicate unique_id refused (400)
r_dup = req(rails_url, "POST", f"/api/v1/accounts/{root_id}/logins", token=adm["token"],
            body={"user": {"id": s2["id"]}, "login": {"unique_id": s1["email"]}})
u_dup = req(rust_url, "POST", f"/api/v1/accounts/{root_id}/logins", token=adm["token"],
            body={"user": {"id": s2["id"]}, "login": {"unique_id": s1["email"]}})
check("pseudonyms#create duplicate refused", r_dup[0] == u_dup[0] == 400, f"rails={r_dup[0]} rust={u_dup[0]}")

# 2d. Authentication providers & SSO settings write parity
r_ap_bad = req(rails_url, "POST", f"/api/v1/accounts/{root_id}/authentication_providers", token=adm["token"],
               body={"auth_type": "invalid"})
u_ap_bad = req(rust_url, "POST", f"/api/v1/accounts/{root_id}/authentication_providers", token=adm["token"],
               body={"auth_type": "invalid"})
check("auth_providers#create invalid auth_type 400", r_ap_bad[0] == u_ap_bad[0] == 400 and parse_json(r_ap_bad[2]) == parse_json(u_ap_bad[2]),
      f"rails={r_ap_bad[0]} {r_ap_bad[2]!r} rust={u_ap_bad[0]} {u_ap_bad[2]!r}")

r_ap_c = req(rails_url, "POST", f"/api/v1/accounts/{root_id}/authentication_providers", token=adm["token"],
             body={"auth_type": "cas", "auth_base": "https://cas-r.example.com"})
u_ap_c = req(rust_url, "POST", f"/api/v1/accounts/{root_id}/authentication_providers", token=adm["token"],
             body={"auth_type": "cas", "auth_base": "https://cas-u.example.com"})
check("auth_providers#create cas status", r_ap_c[0] == 200 and u_ap_c[0] == 200, f"rails={r_ap_c[0]} rust={u_ap_c[0]}")
rapj, uapj = parse_json(r_ap_c[2]) or {}, parse_json(u_ap_c[2]) or {}
check("auth_providers#create cas keys match", set(rapj.keys()) == set(uapj.keys()), f"rails={sorted(rapj.keys())} rust={sorted(uapj.keys())}")
if rapj.get("id") and uapj.get("id"):
    # Changing auth_type refused (400)
    r_chg = req(rails_url, "PUT", f"/api/v1/accounts/{root_id}/authentication_providers/{rapj['id']}", token=adm["token"],
                body={"auth_type": "saml"})
    u_chg = req(rust_url, "PUT", f"/api/v1/accounts/{root_id}/authentication_providers/{uapj['id']}", token=adm["token"],
                body={"auth_type": "saml"})
    check("auth_providers#update change type 400", r_chg[0] == u_chg[0] == 400 and parse_json(r_chg[2]) == parse_json(u_chg[2]),
          f"rails={r_chg[0]} {r_chg[2]!r} rust={u_chg[0]} {u_chg[2]!r}")
    req(rails_url, "DELETE", f"/api/v1/accounts/{root_id}/authentication_providers/{rapj['id']}", token=adm["token"])
    req(rust_url, "DELETE", f"/api/v1/accounts/{root_id}/authentication_providers/{uapj['id']}", token=adm["token"])

# LDAP create (encrypts auth_password) + show + destroy parity, then clean up so root stays Canvas-only for login tests
r_ldap = req(rails_url, "POST", f"/api/v1/accounts/{root_id}/authentication_providers", token=adm["token"],
             body={"auth_type": "ldap", "auth_host": "127.0.0.1", "auth_filter": "(uid={{login}})", "auth_username": "u", "auth_password": "secret"})
u_ldap = req(rust_url, "POST", f"/api/v1/accounts/{root_id}/authentication_providers", token=adm["token"],
             body={"auth_type": "ldap", "auth_host": "127.0.0.1", "auth_filter": "(uid={{login}})", "auth_username": "u", "auth_password": "secret"})
rlj, ulj = parse_json(r_ldap[2]) or {}, parse_json(u_ldap[2]) or {}
check("auth_providers#create ldap parity",
      r_ldap[0] == u_ldap[0] == 200 and set(rlj.keys()) == set(ulj.keys()) and "auth_password" not in ulj and ulj.get("auth_over_tls") == "start_tls",
      f"rails={r_ldap[0]} rust={u_ldap[0]} ukeys={sorted(ulj.keys())}")
if rlj.get("id"):
    req(rails_url, "DELETE", f"/api/v1/accounts/{root_id}/authentication_providers/{rlj['id']}", token=adm["token"])
if ulj.get("id"):
    req(rust_url, "DELETE", f"/api/v1/accounts/{root_id}/authentication_providers/{ulj['id']}", token=adm["token"])

r_sso_bad = req(rails_url, "PUT", f"/api/v1/accounts/{root_id}/sso_settings", token=adm["token"],
                body={"sso_settings": {"login_help_url": "not a url at all"}})
u_sso_bad = req(rust_url, "PUT", f"/api/v1/accounts/{root_id}/sso_settings", token=adm["token"],
                body={"sso_settings": {"login_help_url": "not a url at all"}})
check("sso_settings invalid login_help_url 422", r_sso_bad[0] == u_sso_bad[0] == 422,
      f"rails={r_sso_bad[0]} rust={u_sso_bad[0]}")

r_sso_norm = req(rails_url, "PUT", f"/api/v1/accounts/{root_id}/sso_settings", token=adm["token"],
                 body={"sso_settings": {"login_help_url": "example.com/help"}})
u_sso_norm = req(rust_url, "PUT", f"/api/v1/accounts/{root_id}/sso_settings", token=adm["token"],
                 body={"sso_settings": {"login_help_url": "example.com/help"}})
check("sso_settings normalize URL parity", r_sso_norm[0] == u_sso_norm[0] == 200 and parse_json(r_sso_norm[2]) == parse_json(u_sso_norm[2]),
      f"rails={r_sso_norm[2]!r} rust={u_sso_norm[2]!r}")


# =====================================================================
# 3. SESSION COOKIE & LOGIN/LOGOUT BIDIRECTIONAL INTEROP
# =====================================================================
print("--- Section 3: Session cookie & login/logout interop ---")

# Login via Rust -> cookie accepted by Rails!
u_login = req(rust_url, "POST", "/login/canvas",
              body={"pseudonym_session[unique_id]": s1["email"], "pseudonym_session[password]": s1["password"]},
              content_type="application/x-www-form-urlencoded")
check("login/canvas Rust valid login 302", u_login[0] == 302 and "_normandy_session" in u_login[3],
      f"status={u_login[0]} loc={u_login[1].get('location')!r} cookies={list(u_login[3].keys())}")
rust_sess_cookies = u_login[3]
if "_normandy_session" in rust_sess_cookies:
    rails_reads_rust_sess = req(rails_url, "GET", "/api/v1/users/self/user_generated_tokens", cookies=rust_sess_cookies)
    check("INTEROP: Rust-issued _normandy_session accepted by Rails", rails_reads_rust_sess[0] == 200,
          f"status={rails_reads_rust_sess[0]} body={rails_reads_rust_sess[2][:200]!r}")

# Login via Rails -> cookie accepted by Rust!
r_login = req(rails_url, "POST", "/login/canvas",
              body={"pseudonym_session[unique_id]": s1["email"], "pseudonym_session[password]": s1["password"]},
              content_type="application/x-www-form-urlencoded")
check("login/canvas Rails valid login 302", r_login[0] == 302 and "_normandy_session" in r_login[3],
      f"status={r_login[0]} cookies={list(r_login[3].keys())}")
rails_sess_cookies = r_login[3]
if "_normandy_session" in rails_sess_cookies:
    rust_reads_rails_sess = req(rust_url, "GET", "/api/v1/users/self/user_generated_tokens", cookies=rails_sess_cookies)
    check("INTEROP: Rails-issued _normandy_session accepted by Rust", rust_reads_rails_sess[0] == 200,
          f"status={rust_reads_rails_sess[0]} body={rust_reads_rails_sess[2][:200]!r}")

# Logout via Rust invalidates session on both Rust & Rails
if "_normandy_session" in rust_sess_cookies:
    u_logout = req(rust_url, "DELETE", "/logout", cookies=rust_sess_cookies)
    check("logout Rust returns 302", u_logout[0] == 302, f"status={u_logout[0]}")
    post_logout_cookies = {**rust_sess_cookies, **u_logout[3]}
    after_logout_rails = req(rails_url, "GET", "/api/v1/users/self/user_generated_tokens", cookies=post_logout_cookies)
    after_logout_rust = req(rust_url, "GET", "/api/v1/users/self/user_generated_tokens", cookies=post_logout_cookies)
    check("SECURITY: Post-logout cookie refused by Rails & Rust", after_logout_rails[0] == 401 and after_logout_rust[0] == 401,
          f"rails={after_logout_rails[0]} rust={after_logout_rust[0]}")


# =====================================================================
# 4. OAUTH2 PROVIDER + PKCE S256 + REFRESH TOKEN + REVOKE INTEROP
# =====================================================================
print("--- Section 4: OAuth2 + PKCE S256 + refresh_token interop ---")
dk = S["dev_key"]
verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk-verifier-12345"
challenge = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode("ascii")).digest()).rstrip(b"=").decode("ascii")

import re
import time

# Wait >1s after DELETE /logout (which sets user.last_logged_out with sub-second precision,
# while _normandy_session cookie timestamps have 1-second resolution).
time.sleep(1.1)

# Re-login on Rust to get a fresh session for OAuth2 consent
u_login2 = req(rust_url, "POST", "/login/canvas",
               body={"pseudonym_session[unique_id]": s1["email"], "pseudonym_session[password]": s1["password"]},
               content_type="application/x-www-form-urlencoded")
oauth_cookies = dict(u_login2[3])

def extract_custom_csrf(html_bytes):
    m = re.search(rb'name="custom_csrf_token"[^>]*value="([^"]+)"', html_bytes)
    if not m:
        m = re.search(rb'value="([^"]+)"[^>]*name="custom_csrf_token"', html_bytes)
    return m.group(1).decode("utf-8") if m else None

qs = urllib.parse.urlencode({
    "client_id": dk["global_id"],
    "response_type": "code",
    "redirect_uri": dk["redirect_uri"],
    "state": "xyz_state_123",
    "code_challenge": challenge,
    "code_challenge_method": "S256",
})
auth_step = req(rust_url, "GET", f"/login/oauth2/auth?{qs}", cookies=oauth_cookies)
oauth_cookies.update(auth_step[3])
check("oauth2#auth redirects to confirm", auth_step[0] == 302 and "/login/oauth2/confirm" in (auth_step[1].get("location") or ""),
      f"status={auth_step[0]} loc={auth_step[1].get('location')!r}")

# Confirm step (served by Rails, reads Rust's session[:oauth2] cookie!)
confirm_step = req(rust_url, "GET", "/login/oauth2/confirm", cookies=oauth_cookies)
oauth_cookies.update(confirm_step[3])
custom_csrf = extract_custom_csrf(confirm_step[2])
check("INTEROP: oauth2#confirm reads Rust session[:oauth2] & emits custom_csrf_token",
      confirm_step[0] == 200 and bool(custom_csrf),
      f"status={confirm_step[0]} csrf={custom_csrf!r}")

# Accept with WRONG custom_csrf_token MUST be refused (400)!
bad_csrf = req(rust_url, "POST", "/login/oauth2/accept", cookies=oauth_cookies,
               body={"custom_csrf_token": "wrong_csrf_token"}, content_type="application/x-www-form-urlencoded")
check("SECURITY: oauth2#accept rejects wrong custom_csrf_token (400)", bad_csrf[0] == 400,
      f"status={bad_csrf[0]} body={bad_csrf[2][:120]!r}")

# Accept on Rust with valid custom_csrf_token
accept_step = req(rust_url, "POST", "/login/oauth2/accept", cookies=oauth_cookies,
                  body={"custom_csrf_token": custom_csrf or ""}, content_type="application/x-www-form-urlencoded")
oauth_cookies.update(accept_step[3])
accept_loc = accept_step[1].get("location") or ""
check("oauth2#accept redirects with code & state",
      accept_step[0] == 302 and accept_loc.startswith(dk["redirect_uri"]) and "code=" in accept_loc and "state=xyz_state_123" in accept_loc,
      f"status={accept_step[0]} loc={accept_loc!r}")

code_vals = urllib.parse.parse_qs(urllib.parse.urlparse(accept_loc).query).get("code", [])
oauth_code = code_vals[0] if code_vals else None

if oauth_code:
    # Wrong PKCE verifier MUST be refused!
    bad_pkce = req(rust_url, "POST", "/login/oauth2/token",
                   body={
                       "grant_type": "authorization_code",
                       "client_id": dk["global_id"],
                       "client_secret": dk["api_key"],
                       "redirect_uri": dk["redirect_uri"],
                       "code": oauth_code,
                       "code_verifier": "wrong_verifier_value",
                   }, content_type="application/x-www-form-urlencoded")
    check("SECURITY: OAuth2 wrong PKCE verifier refused (400)", bad_pkce[0] == 400, f"status={bad_pkce[0]} body={bad_pkce[2]!r}")

    # Re-authorize for valid PKCE exchange (code is single-use)
    auth_step2 = req(rust_url, "GET", f"/login/oauth2/auth?{qs}", cookies=oauth_cookies)
    oauth_cookies.update(auth_step2[3])
    confirm_step2 = req(rust_url, "GET", "/login/oauth2/confirm", cookies=oauth_cookies)
    oauth_cookies.update(confirm_step2[3])
    custom_csrf2 = extract_custom_csrf(confirm_step2[2]) or ""
    accept_step2 = req(rust_url, "POST", "/login/oauth2/accept", cookies=oauth_cookies,
                       body={"custom_csrf_token": custom_csrf2}, content_type="application/x-www-form-urlencoded")
    code2 = (urllib.parse.parse_qs(urllib.parse.urlparse(accept_step2[1].get("location") or "").query).get("code") or [None])[0]

    tok_step = req(rust_url, "POST", "/login/oauth2/token",
                   body={
                       "grant_type": "authorization_code",
                       "client_id": dk["global_id"],
                       "client_secret": dk["api_key"],
                       "redirect_uri": dk["redirect_uri"],
                       "code": code2,
                       "code_verifier": verifier,
                   }, content_type="application/x-www-form-urlencoded")
    tj = parse_json(tok_step[2]) or {}
    check("oauth2#token PKCE S256 succeeds", tok_step[0] == 200 and bool(tj.get("access_token")) and bool(tj.get("refresh_token")),
          f"status={tok_step[0]} body={tok_step[2][:250]!r}")

    if tj.get("access_token"):
        # Rails MUST accept Rust-issued OAuth2 access_token!
        r_use_oa = req(rails_url, "GET", "/api/v1/users/self/user_generated_tokens", token=tj["access_token"])
        check("INTEROP: Rust-issued OAuth2 access_token accepted by Rails", r_use_oa[0] == 200,
              f"status={r_use_oa[0]} body={r_use_oa[2][:200]!r}")

        # Refresh token grant on Rust
        ref_step = req(rust_url, "POST", "/login/oauth2/token",
                       body={
                           "grant_type": "refresh_token",
                           "client_id": dk["global_id"],
                           "client_secret": dk["api_key"],
                           "refresh_token": tj["refresh_token"],
                       }, content_type="application/x-www-form-urlencoded")
        rfj = parse_json(ref_step[2]) or {}
        check("oauth2#token refresh_token succeeds", ref_step[0] == 200 and bool(rfj.get("access_token")),
              f"status={ref_step[0]} body={ref_step[2][:200]!r}")
        if rfj.get("access_token"):
            r_use_ref = req(rails_url, "GET", "/api/v1/users/self/user_generated_tokens", token=rfj["access_token"])
            check("INTEROP: Rust-issued refreshed OAuth2 token accepted by Rails", r_use_ref[0] == 200,
                  f"status={r_use_ref[0]}")

        # Revoke active (refreshed) token via DELETE /login/oauth2/token
        active_oa_tok = rfj.get("access_token") or tj["access_token"]
        rev_step = req(rust_url, "DELETE", "/login/oauth2/token", token=active_oa_tok)
        check("oauth2#delete_token returns 200", rev_step[0] == 200, f"status={rev_step[0]} body={rev_step[2]!r}")
        after_rev_rails = req(rails_url, "GET", "/api/v1/users/self/user_generated_tokens", token=active_oa_tok)
        check("SECURITY: Revoked OAuth2 token refused by Rails", after_rev_rails[0] == 401, f"status={after_rev_rails[0]}")


# =====================================================================
# 5. FAILED-AUTH SECURITY REFUSALS (PARITY ON EVERY ATTACK VECTOR)
# =====================================================================
print("--- Section 5: Failed-auth security refusals ---")

def assert_login_refused(label, form):
    extra = {"Accept": "application/json"}
    ra = req(rails_url, "POST", "/login/canvas", body=form, content_type="application/x-www-form-urlencoded", extra=extra)
    rb = req(rust_url, "POST", "/login/canvas", body=form, content_type="application/x-www-form-urlencoded", extra=extra)
    # Neither may return a logged-in session
    for srv_name, resp in (("rails", ra), ("rust", rb)):
        if "_normandy_session" in resp[3]:
            probe = req(rails_url, "GET", "/api/v1/users/self/user_generated_tokens", cookies=resp[3])
            if probe[0] == 200:
                check(f"SECURITY {label}", False, f"{srv_name} issued a logged-in session! status={resp[0]}")
                return
    check(f"SECURITY {label} (status rails={ra[0]} rust={rb[0]})",
          ra[0] == rb[0] == 400 and parse_json(ra[2]) == parse_json(rb[2]),
          f"rails={ra[0]} {ra[2][:180]!r} rust={rb[0]} {rb[2][:180]!r}")

assert_login_refused("wrong password", {"pseudonym_session[unique_id]": s2["email"], "pseudonym_session[password]": "WRONG_PASS!"})
assert_login_refused("blank password", {"pseudonym_session[unique_id]": s2["email"], "pseudonym_session[password]": ""})
assert_login_refused("nonexistent user", {"pseudonym_session[unique_id]": "nobody@example.com", "pseudonym_session[password]": "whatever"})
assert_login_refused("suspended pseudonym", {"pseudonym_session[unique_id]": S["suspended"]["email"], "pseudonym_session[password]": S["suspended"]["password"]})
assert_login_refused("deleted user", {"pseudonym_session[unique_id]": S["deleted"]["email"], "pseudonym_session[password]": S["deleted"]["password"]})

# CSRF forgery refused on POST /login/canvas (JSON -> 400), DELETE /logout (422), POST /login/oauth2/accept (422)
r_csrf_login = req(rails_url, "POST", "/login/canvas",
                   body={"pseudonym_session[unique_id]": s1["email"], "pseudonym_session[password]": s1["password"]},
                   content_type="application/x-www-form-urlencoded",
                   extra={"Accept": "application/json", "X-Canvas-Test-Forgery": "1"})
u_csrf_login = req(rust_url, "POST", "/login/canvas",
                   body={"pseudonym_session[unique_id]": s1["email"], "pseudonym_session[password]": s1["password"]},
                   content_type="application/x-www-form-urlencoded",
                   extra={"Accept": "application/json", "X-Canvas-Test-Forgery": "1"})
check("SECURITY CSRF forgery on POST /login/canvas",
      r_csrf_login[0] == u_csrf_login[0] == 400 and parse_json(r_csrf_login[2]) == parse_json(u_csrf_login[2]),
      f"rails={r_csrf_login[0]} {r_csrf_login[2]!r} rust={u_csrf_login[0]} {u_csrf_login[2]!r}")

# Trusted Referer parity (exact origin membership via format_referer; CSRF forgery active)
for label, ref_val, expect_accept in [
    ("trusted referer exact match", "https://trusted.example.com/login", True),
    ("trusted referer default port 443", "https://trusted.example.com:443/login", True),
    ("trusted referer suffix-extended host", "https://trusted.example.com.evil.com/login", False),
    ("trusted referer userinfo trick", "https://trusted.example.com@evil.com/login", False),
    ("trusted referer different port", "https://trusted.example.com:8443/login", False),
    ("trusted referer different scheme", "http://trusted.example.com/login", False),
]:
    form = {"pseudonym_session[unique_id]": s2["email"], "pseudonym_session[password]": s2["password"]}
    extra = {"Accept": "application/json", "X-Canvas-Test-Forgery": "1", "Referer": ref_val}
    ra = req(rails_url, "POST", "/login/canvas", body=form, content_type="application/x-www-form-urlencoded", extra=extra)
    rb = req(rust_url, "POST", "/login/canvas", body=form, content_type="application/x-www-form-urlencoded", extra=extra)
    if expect_accept:
        check(f"SECURITY {label} accepted",
              ra[0] == rb[0] == 200 and "_normandy_session" in ra[3] and "_normandy_session" in rb[3],
              f"rails={ra[0]} {ra[2][:120]!r} rust={rb[0]} {rb[2][:120]!r}")
    else:
        check(f"SECURITY {label} refused",
              ra[0] == rb[0] == 400 and parse_json(ra[2]) == parse_json(rb[2]) and "_normandy_session" not in rb[3],
              f"rails={ra[0]} {ra[2][:120]!r} rust={rb[0]} {rb[2][:120]!r}")

# Trusted referer WITH bogus authenticity_token MUST still be refused
ra_tr_bad_tok = req(rails_url, "POST", "/login/canvas",
                    body={"pseudonym_session[unique_id]": s2["email"], "pseudonym_session[password]": s2["password"], "authenticity_token": "bogus"},
                    content_type="application/x-www-form-urlencoded",
                    extra={"Accept": "application/json", "X-Canvas-Test-Forgery": "1", "Referer": "https://trusted.example.com/login"})
rb_tr_bad_tok = req(rust_url, "POST", "/login/canvas",
                    body={"pseudonym_session[unique_id]": s2["email"], "pseudonym_session[password]": s2["password"], "authenticity_token": "bogus"},
                    content_type="application/x-www-form-urlencoded",
                    extra={"Accept": "application/json", "X-Canvas-Test-Forgery": "1", "Referer": "https://trusted.example.com/login"})
check("SECURITY trusted referer + bogus authenticity_token refused",
      ra_tr_bad_tok[0] == rb_tr_bad_tok[0] == 400 and parse_json(ra_tr_bad_tok[2]) == parse_json(rb_tr_bad_tok[2]),
      f"rails={ra_tr_bad_tok[0]} {ra_tr_bad_tok[2]!r} rust={rb_tr_bad_tok[0]} {rb_tr_bad_tok[2]!r}")

r_csrf_logout = req(rails_url, "DELETE", "/logout", extra={"X-Canvas-Test-Forgery": "1"})
u_csrf_logout = req(rust_url, "DELETE", "/logout", extra={"X-Canvas-Test-Forgery": "1"})
check("SECURITY CSRF forgery on DELETE /logout",
      r_csrf_logout[0] == u_csrf_logout[0] == 422,
      f"rails={r_csrf_logout[0]} rust={u_csrf_logout[0]}")

r_csrf_accept = req(rails_url, "POST", "/login/oauth2/accept", body={}, content_type="application/x-www-form-urlencoded",
                    extra={"X-Canvas-Test-Forgery": "1"})
u_csrf_accept = req(rust_url, "POST", "/login/oauth2/accept", body={}, content_type="application/x-www-form-urlencoded",
                    extra={"X-Canvas-Test-Forgery": "1"})
check("SECURITY CSRF forgery on POST /login/oauth2/accept",
      r_csrf_accept[0] in (400, 422) and u_csrf_accept[0] in (400, 422),
      f"rails={r_csrf_accept[0]} rust={u_csrf_accept[0]}")

# Open redirect in return_to MUST NOT redirect off-host
for evil in ["https://evil.com/phish", "//evil.com/phish", "javascript:alert(1)"]:
    rb = req(rust_url, "POST", "/login/canvas",
             body={"pseudonym_session[unique_id]": s1["email"], "pseudonym_session[password]": s1["password"], "redirect_to": evil},
             content_type="application/x-www-form-urlencoded")
    loc = rb[1].get("location") or ""
    check(f"SECURITY open redirect blocked ({evil})",
          "evil.com" not in loc and not loc.lower().startswith("javascript:"),
          f"status={rb[0]} location={loc!r}")

# OAuth2 invalid requests refused identically (fresh/unauth session)
dk_off = S["dev_key_off"]
for label, method, path, body in [
    ("OAuth2 unknown client_id", "GET", "/login/oauth2/auth?client_id=999999&response_type=code&redirect_uri=https://evil.com", None),
    ("OAuth2 mismatched redirect_uri", "GET", f"/login/oauth2/auth?client_id={dk['global_id']}&response_type=code&redirect_uri=https://evil.com/steal", None),
    ("OAuth2 wrong client_secret", "POST", "/login/oauth2/token", {"grant_type": "authorization_code", "client_id": dk["global_id"], "client_secret": "wrong", "code": "fake"}),
    ("OAuth2 GET deny 405", "GET", "/login/oauth2/deny", None),
]:
    ct = "application/x-www-form-urlencoded" if body is not None else None
    ra = req(rails_url, method, path, body=body, content_type=ct)
    rb = req(rust_url, method, path, body=body, content_type=ct)
    check(f"SECURITY {label}", ra[0] == rb[0] and ra[0] >= 400, f"rails={ra[0]} rust={rb[0]}")

# OAuth2 disabled developer key -> unauthorized_client redirect on both Rails & Rust
off_qs = urllib.parse.urlencode({"client_id": dk_off["global_id"], "response_type": "code", "redirect_uri": dk_off["redirect_uri"]})
ra_off = req(rails_url, "GET", f"/login/oauth2/auth?{off_qs}")
rb_off = req(rust_url, "GET", f"/login/oauth2/auth?{off_qs}")
check("SECURITY OAuth2 disabled dev_key unauthorized_client",
      ra_off[0] == rb_off[0] == 302 and "error=unauthorized_client" in (ra_off[1].get("location") or "") and "error=unauthorized_client" in (rb_off[1].get("location") or ""),
      f"rails={ra_off[0]} {ra_off[1].get('location')!r} rust={rb_off[0]} {rb_off[1].get('location')!r}")

# LoginRegistry lockout test (JSON so Rust handles every attempt natively!):
# 10 bad passwords for lockout user -> then even valid password is refused!
lk = S["lockout"]
for _ in range(10):
    req(rust_url, "POST", "/login/canvas",
        body={"pseudonym_session[unique_id]": lk["email"], "pseudonym_session[password]": "BadPass!"},
        content_type="application/x-www-form-urlencoded",
        extra={"Accept": "application/json"})
locked_try = req(rust_url, "POST", "/login/canvas",
                 body={"pseudonym_session[unique_id]": lk["email"], "pseudonym_session[password]": lk["password"]},
                 content_type="application/x-www-form-urlencoded",
                 extra={"Accept": "application/json"})
check("SECURITY LoginRegistry lockout refuses valid password after 10 failures",
      locked_try[0] == 400 and "Too many failed login attempts" in locked_try[2].decode("utf-8", "ignore"),
      f"status={locked_try[0]} body={locked_try[2]!r}")

print(f"\nSUMMARY: {same} passed, {diffs} failed")
sys.exit(1 if diffs else 0)
