"""Gate 1: microfrontends release_tag_override GET (set) and DELETE/POST (clear).
Each server gets its own logged-in session (logins go to Rails); the effect is
read back by rendering / on Rails with the cookie each server returned.
Usage: RAILS RUST SETUP_JSON"""
import json, re, sys, urllib.error, urllib.parse, urllib.request
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
HOST = "www.example.com"
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k): return None
op = urllib.request.build_opener(NoRedirect)
def send(base, method, path, jar, data=None, extra=None):
    h = {"Host": HOST, "Accept": "text/html", "X-Canvas-Test-Reset": "1",
         "Cookie": "; ".join(f"{k}={v}" for k, v in jar.items())}
    h.update(extra or {})
    r = urllib.request.Request(base + path, headers=h, method=method, data=data)
    try: res = op.open(r, timeout=60)
    except urllib.error.HTTPError as e: res = e
    for c in res.headers.get_all("Set-Cookie") or []:
        k, v = c.split(";", 1)[0].split("=", 1)
        jar[k] = v
    return res.status, res.headers.get("Location"), res.read().decode("utf-8", "replace")
def login(uid):
    jar = {}
    _, _, body = send(RAILS, "GET", "/login/canvas", jar)
    m = re.search(r'name="authenticity_token" value="([^"]+)"', body)
    tok = m.group(1) if m else ""  # forgery protection is off in the test env
    form = urllib.parse.urlencode({"authenticity_token": tok, "pseudonym_session[unique_id]": uid, "pseudonym_session[password]": S["pw"]}).encode()
    st, loc, _ = send(RAILS, "POST", "/login/canvas", jar, form, {"Content-Type": "application/x-www-form-urlencoded"})
    assert st == 302, (st, loc)
    return jar
def indicator(jar):
    _, _, body = send(RAILS, "GET", "/", dict(jar))
    m = re.search(r'(<div[^>]*microfrontend[^>]*>.*?</form>)', body, re.S | re.I)
    tok = re.search(r'name="authenticity_token" value="([^"]+)"', body)
    return (re.sub(r'name="authenticity_token" value="[^"]+"', 'TOKEN', m.group(1)) if m else None), (tok.group(1) if tok else None)
base = "/api/v1/microfrontends/release_tag_override"
q1 = "?override[canvas_career_learner]=https://assets.instructure.com/test"
q2 = "?override[canvas_career_learning_provider]=https://assets.instructure.com/test2&override[canvas_career_learner]=https://assets.instructure.com/test1"
jars = {"rails": login(S["a"]), "rust": login(S["b"])}
srv = {"rails": RAILS, "rust": RUST}
steps = [("set one", "GET", base + q1, None), ("set two", "GET", base + q2, None),
         ("bad app", "GET", base + "?override[nope]=https://assets.instructure.com/x", None),
         ("bad host", "GET", base + "?override[canvas_career_learner]=https://evil.example.com/x", None),
         ("clear via form", "POST", base, "form"), ("clear again", "DELETE", base, "delete")]
same = total = 0
for name, method, path, kind in steps:
    out = {}
    for who in ("rails", "rust"):
        jar = jars[who]
        data, extra = None, {}
        if kind:
            _, tok = indicator(jar)
            if kind == "form":
                data = urllib.parse.urlencode({"_method": "delete", "authenticity_token": tok or ""}).encode()
                extra = {"Content-Type": "application/x-www-form-urlencoded", "Referer": f"http://{HOST}/courses"}
            else:
                extra = {"X-CSRF-Token": tok or "", "Referer": f"http://{HOST}/"}
        st, loc, body = send(srv[who], method, path, jar, data, extra)
        out[who] = (st, loc, body if st != 302 else "", indicator(jar)[0])
    ok = out["rails"] == out["rust"]
    total += 1; same += ok
    print("SAME" if ok else "DIFF", out["rails"][0], out["rust"][0], name, "| indicator:", (out["rails"][3] or "none")[:120].replace("\n", " "))
    if not ok:
        print("  rails", out["rails"]); print("  rust ", out["rust"])
# logged in by X-Canvas-Test-Pseudonym with no cookie, as selenium specs are:
# the store starts a new session (session_id, user_id, overrides)
hdr = {"X-Canvas-Test-Pseudonym": str(S["p"])}
fresh = {}
for who in ("rails", "rust"):
    jar = {}
    st, loc, _ = send(srv[who], "GET", base + q1, jar, None, hdr)
    names = sorted(jar)
    _, _, body = send(RAILS, "GET", "/", dict(jar), None, hdr)
    m = re.search(r'(<div[^>]*microfrontend[^>]*>.*?</form>)', body, re.S | re.I)
    ind = re.sub(r'name="authenticity_token" value="[^"]+"', 'TOKEN', m.group(1)) if m else None
    fresh[who] = (st, loc, names, ind)
total += 1; same += fresh["rails"] == fresh["rust"]
print("SAME" if fresh["rails"] == fresh["rust"] else "DIFF", "new session", fresh["rails"][:3], "" if fresh["rails"] == fresh["rust"] else fresh["rust"])
anon = [send(b, "GET", base + q1, {}) for b in (RAILS, RUST)]
total += 1; same += anon[0][:2] == anon[1][:2]
print("SAME" if anon[0][:2] == anon[1][:2] else "DIFF", anon[0][0], anon[1][0], "anonymous", anon[0][1], anon[1][1])
print(f"{same} of {total} identical")
sys.exit(0 if same == total else 1)
