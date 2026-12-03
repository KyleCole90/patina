"""Gate 1 for find_tool's miss (external_tools#show and #resource_selection),
with a real session: log in, send the request, then load the course page.
Compared: status, Location, the cookies set, and whether the course page
shows the flash. Usage: RAILS RUST SETUP_JSON DB"""
import http.cookiejar, json, os, sys, urllib.error, urllib.parse, urllib.request
sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from served import rust_served
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None
def go(op, base, method, path, form=None):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Forgery": "0"}
    data = None
    if form is not None or method == "POST":
        data = urllib.parse.urlencode(form or {}).encode()
        h["Content-Type"] = "application/x-www-form-urlencoded"
    try:
        r = op.open(urllib.request.Request(base + path, data=data, headers=h, method=method), timeout=90)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers, r.read().decode(errors="replace")
FLASH = "find valid settings for this tool"
cases = [
    ("show 1.1 without course_navigation", "t", "/courses/{course}/external_tools/{t11}", "GET"),
    ("show missing tool", "t", "/courses/{course}/external_tools/999999", "GET"),
    ("show bogus placement", "s", "/courses/{course}/external_tools/{t11}?placement=bogus", "GET"),
    ("show student", "s", "/courses/{course}/external_tools/{t11}", "GET"),
    ("show outsider", "o", "/courses/{course}/external_tools/{t11}", "GET"),
    ("show logged out", None, "/courses/{course}/external_tools/{t11}", "GET"),
    ("resource_selection missing tool", "t", "/courses/{course}/external_tools/999999/resource_selection", "GET"),
    ("resource_selection 1.3 without placement", "t", "/courses/{course}/external_tools/{t13}/resource_selection", "GET"),
    ("resource_selection POST 1.3", "t", "/courses/{course}/external_tools/{t13}/resource_selection", "POST"),
    ("resource_selection 1.1 editor_button", "t", "/courses/{course}/external_tools/{t11}/resource_selection?placement=editor_button", "GET"),
]
same = 0
for name, who, path, method in cases:
    res, served = [], None
    for base, side in ((RAILS, "rails"), (RUST, "rust")):
        w = S[side]
        jar = http.cookiejar.CookieJar()
        op = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(jar), NoRedirect)
        if who:
            st, _, _ = go(op, base, "POST", "/login/canvas", {"pseudonym_session[unique_id]": f"nf_{who}_{side}_{w['tag']}@example.com",
                                                             "pseudonym_session[password]": "asdfasdf1"})
            assert st == 302, (side, who, st)
        st, h, body = go(op, base, method, path.format(**w))
        if base == RUST:
            served = "rust" if rust_served(h) else "proxy"
        loc = (h.get("Location") or "").replace(str(w["course"]), "C")
        cookies = sorted(c.split("=")[0] for c in h.get_all("Set-Cookie") or [])
        flash = None
        if st == 302 and "/courses/" in loc:
            _, _, nxt = go(op, base, "GET", f"/courses/{w['course']}")
            flash = FLASH in nxt
        res.append((st, loc, cookies, flash))
    ok = res[0] == res[1]
    same += ok
    print("SAME" if ok else "DIFF", served, name, res[0])
    if not ok:
        print("  rust", res[1])
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
