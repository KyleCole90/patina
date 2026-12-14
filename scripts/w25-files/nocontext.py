"""files#show with `@context` nil (wave 25)."""
CASES = []
J2 = {"accept": "application/json"}


def get(name, path, who="teacher", **extra):
    CASES.append((name, "GET", path, who, extra))


def post(name, path, who="teacher", data="", **extra):
    CASES.append((name, "POST", path, who, {"data": data, **extra}))


ou = f"/users/{S['owner']}/files"
v = lambda k: f"verifier={S[k + '_uuid']}"
# another user's files URL, logged out: `@context = nil`
get("user url course pdf verifier", f"{ou}/{S['file']}?{v('file')}", None)
get("user url course swf verifier", f"{ou}/{S['swf']}?{v('swf')}", None)
get("user url course html verifier", f"{ou}/{S['chtml']}?{v('chtml')}", None)
get("user url course html fd_cookie_set", f"{ou}/{S['chtml']}?{v('chtml')}&fd_cookie_set=1", None)
get("user url course img verifier", f"{ou}/{S['cimg']}?{v('cimg')}", None)
get("user url course locked verifier", f"{ou}/{S['lockedf']}?{v('lockedf')}", None)
get("user url course pdf no verifier", f"{ou}/{S['file']}", None)
get("user url deleted course file", f"{ou}/{S['gone_c']}", None)
get("user url module item", f"{ou}/{S['file']}?{v('file')}&module_item_id=1", None)
# bare /files/:id, logged out
get("bare pdf verifier", f"/files/{S['file']}?{v('file')}", None)
get("bare html verifier", f"/files/{S['chtml']}?{v('chtml')}", None)
get("bare locked verifier", f"/files/{S['lockedf']}?{v('lockedf')}", None)
get("bare img verifier", f"/files/{S['cimg']}?{v('cimg')}", None)
# quiz submission files: no `get_context` branch
qs = "/quizzes/quiz_submissions/1/files"
for who in ("teacher", "owner", "other", None):
    get(f"qs page pdf {who}", f"{qs}/{S['file']}", who)
    get(f"qs page own pdf {who}", f"{qs}/{S['owner_file']}", who)
    get(f"qs page own txt {who}", f"{qs}/{S['owner_txt']}", who)
    get(f"qs json {who}", f"{qs}/{S['owner_file']}", who, **J2)
    get(f"qs inline get {who}", f"{qs}/{S['owner_file']}?inline=1", who)
    post(f"qs inline_view {who}", f"{qs}/{S['owner_file']}/inline_view", who)
    get(f"qs download own {who}", f"{qs}/{S['owner_file']}/download", who)
    get(f"qs download own txt {who}", f"{qs}/{S['owner_txt']}/download", who)
    get(f"qs download gone {who}", f"{qs}/{S['gone']}/download", who)
    get(f"qs download gone json {who}", f"{qs}/{S['gone']}/download", who, **J2)
    get(f"qs preview gone img {who}", f"{qs}/{S['gone_img']}/preview", who)
    get(f"qs page gone {who}", f"{qs}/{S['gone']}", who)
    get(f"qs page gone img preview {who}", f"{qs}/{S['gone_img']}?preview=1", who)
    get(f"qs page verifier {who}", f"{qs}/{S['file']}?{v('file')}", who)
    get(f"qs page html verifier {who}", f"{qs}/{S['chtml']}?{v('chtml')}", who)
    get(f"qs page locked {who}", f"{qs}/{S['lockedf']}?{v('lockedf')}", who)
    get(f"qs page missing {who}", f"{qs}/999999", who)
get("qs page owner txt fd", f"{qs}/{S['owner_txt']}?fd_cookie_set=1", "owner")
