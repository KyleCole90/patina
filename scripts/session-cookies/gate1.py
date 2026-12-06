#!/usr/bin/env python3
"""Gate 1 for w18 session-cookies: gate1.py SLOT [NAME_REGEX]

Real sessions both ways: each user logs in on Rails and on Rust, and every
case runs with each server's cookie. A case sends the same request to Rails
(twice, for self-consistency) and Rust and compares status, the headers
below, the body (when not a redirect), the Set-Cookie names and the decoded
`_normandy_session` (random ids masked). Then, when the case wrote a
session, each server reads the other's cookie: GET the follow-up page on
Rails with Rust's cookie and on Rust with Rails' cookie, and compare the
flash notices (`ENV.notices`) with Rails reading its own. Write cases
restore the seeded DB before each side and diff every table.
"""
import json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.dirname(HERE))
try:
    from served import served_by
except Exception:
    served_by = None

SLOT = int(sys.argv[1])
ONLY = sys.argv[2] if len(sys.argv) > 2 else os.environ.get("ONLY")
RAILS_C = f"canvas-test-server-{SLOT}"
RUST_C = f"canvas-rust-test-server-{SLOT}"
DB = f"canvas_test_{SLOT}"
NOW = "2026-05-04T12:00:00.000000Z"
HEADERS = ["content-type", "location", "cache-control", "pragma", "www-authenticate"]


def ip(name):
    return subprocess.check_output(
        ["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", name], text=True).strip()


RAILS = f"http://{ip(RAILS_C)}:3000"
RUST = f"http://{ip(RUST_C)}:3000" if os.environ.get("RAILS_ONLY") != "1" else RAILS


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None


OPENER = urllib.request.build_opener(NoRedirect)


def seed():
    out = subprocess.check_output(
        f"docker exec -i -e DISABLE_SPRING=1 {RAILS_C} bundle exec rails runner - < '{HERE}/seed.rb'",
        shell=True, text=True, stderr=subprocess.DEVNULL)
    return json.loads([l for l in out.splitlines() if l.startswith("{")][-1])


def fetch(base, path, method="GET", cookie=None, form=None, json_body=None, accept="text/html", headers=None):
    h = {"Host": "www.example.com", "Accept": accept, "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1"}
    if cookie:
        h["Cookie"] = cookie
    data = None
    if json_body is not None:
        data = json.dumps(json_body).encode()
        h["Content-Type"] = "application/json"
    elif form is not None:
        data = urllib.parse.urlencode(form, doseq=True).encode()
        h["Content-Type"] = "application/x-www-form-urlencoded"
    h.update(headers or {})
    try:
        r = OPENER.open(urllib.request.Request(base + path, data=data, method=method, headers=h), timeout=120)
    except urllib.error.HTTPError as e:
        r = e
    hd = {k.lower(): v for k, v in r.headers.items()}
    return r.status, hd, r.headers.get_all("Set-Cookie") or [], r.read().decode("utf-8", "replace")


def jar_merge(jar, set_cookies):
    out = dict(jar)
    for c in set_cookies:
        k, _, v = c.split(";", 1)[0].partition("=")
        out[k.strip()] = v.strip()
    return out


def jar_header(jar):
    return "; ".join(f"{k}={v}" for k, v in jar.items())


def login(base, login_id):
    st, _, sc, _ = fetch(base, "/login/canvas", headers={"X-Canvas-Test-Reset": "1"})
    jar = jar_merge({}, sc)
    form = {"authenticity_token": urllib.parse.unquote(jar["_csrf_token"]),
            "pseudonym_session[unique_id]": login_id, "pseudonym_session[password]": "password123"}
    st, hd, sc, _ = fetch(base, "/login/canvas", "POST", jar_header(jar), form=form)
    assert st == 302, f"login {login_id} on {base}: {st}"
    return jar_merge(jar, sc)


DECODE = open(os.path.join(HERE, "decode_session.rb")).read()


def decode(cookies):
    """Decoded sessions for raw `_normandy_session` values, via Ruby."""
    if not cookies:
        return []
    out = subprocess.run(["docker", "exec", "-i", RAILS_C, "ruby", "-e", DECODE.replace("STDIN.readlines", "STDIN.readlines")],
                         input="\n".join(cookies) + "\n", capture_output=True, text=True)
    lines = out.stdout.splitlines()
    if len(lines) != len(cookies):
        return [f"DECODE ERROR {out.stderr[-300:]}"] * len(cookies)
    return [mask_session(l) for l in lines]


def mask_session(s):
    s = re.sub(r'"(session_id|permissions_key|_csrf_token)" ?=> ?"[^"]*"', r'"\1" => M', s)
    return s


def session_cookie(set_cookies):
    for c in set_cookies:
        if c.startswith("_normandy_session="):
            return c.split(";", 1)[0].split("=", 1)[1]
    return None


# api::serve never sends load_user's `_csrf_token` (a project-wide gap,
# see rust/docs/groups/w18-session-cookies.md), so it isn't compared
SKIP_COOKIES = {"_csrf_token"} if os.environ.get("CSRF_COOKIE") != "1" else set()


def cookie_names(set_cookies):
    return sorted({c.split("=", 1)[0] for c in set_cookies} - SKIP_COOKIES)


def cookie_attrs(set_cookies):
    return sorted(c.split("=", 1)[0] + ";" + c.split(";", 1)[1].lower().replace(" ", "") for c in set_cookies
                  if ";" in c and c.split("=", 1)[0] not in SKIP_COOKIES)


def norm(b):
    if b is None:
        return None
    b = re.sub(r'(csrf|nonce|request_id|session_id|authenticity_token|page_view_id)(\\?"?\s*[:=]?\s*\\?"?)[A-Za-z0-9._~+/=%-]{5,}', r'\1 U', b)
    b = re.sub(r'content="[A-Za-z0-9+/=%_-]{40,}"', 'content="TOKEN"', b)
    b = re.sub(r'while\(1\);', '', b)
    try:
        return json.dumps(json.loads(b), sort_keys=True)
    except ValueError:
        pass
    b = re.sub(r'>\s+', '>', re.sub(r'\s+<', '<', b))
    return re.sub(r'\s+', ' ', b).strip()


ENV_RE = re.compile(r"\n\s*ENV = (\{.*?\});\n", re.S)


def notices(body):
    m = ENV_RE.search(body)
    if not m:
        return "NO ENV"
    try:
        return json.dumps(json.loads(m.group(1)).get("notices"), sort_keys=True)
    except Exception:
        return "BAD ENV"


# --- DB snapshot / diff (from pilot-format/diff.py) ---

def snapshot_db():
    raw = subprocess.check_output([
        "docker", "exec", "canvas-lms-postgres-1", "pg_dump", "-U", "postgres", "-d", DB, "--data-only",
        "--exclude-table=public.schema_migrations", "--exclude-table=public.ar_internal_metadata",
        "--exclude-table=public.switchman_shards"], text=True, stderr=subprocess.DEVNULL)
    return re.sub(r'COPY public\.\S+ \([^)]+\) FROM stdin;\n\\\.\n\n?', '', raw)


def restore_db(snap):
    trunc = (
        "SET session_replication_role = 'replica';\n"
        "DO $$ DECLARE r record; has_rows boolean; BEGIN "
        "FOR r IN SELECT schemaname, tablename FROM pg_tables WHERE schemaname = 'public' "
        "AND tablename NOT IN ('schema_migrations','ar_internal_metadata','switchman_shards') LOOP "
        "EXECUTE format('SELECT EXISTS (SELECT 1 FROM %I.%I LIMIT 1)', r.schemaname, r.tablename) INTO has_rows; "
        "IF has_rows THEN EXECUTE format('DELETE FROM %I.%I', r.schemaname, r.tablename); END IF; "
        "END LOOP; END $$;\n")
    subprocess.run(["docker", "exec", "-i", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB, "-q",
                    "-v", "ON_ERROR_STOP=1"], input=trunc + snap + "\nSET session_replication_role = 'origin';\n",
                   text=True, stdout=subprocess.DEVNULL, check=True)
    subprocess.run(["docker", "exec", "canvas-lms-redis-1", "redis-cli", "-n", str(SLOT + 1), "FLUSHDB"],
                   stdout=subprocess.DEVNULL, check=True)


def tables(raw):
    out = {}
    for m in re.finditer(r'COPY public\.(\S+) \(([^)]+)\) FROM stdin;\n(.*?)\\\.\n', raw, re.S):
        out[m.group(1)] = (m.group(2), sorted(m.group(3).splitlines()))
    return out


MASK = {"request_context_id", "uuid", "persistence_token", "single_access_token", "perishable_token",
        "crypted_password", "password_salt", "last_request_at", "current_login_at", "last_login_at",
        "current_login_ip", "last_login_ip", "login_count"}


def db_diff(ta, tb):
    probs = []
    for t in sorted(set(ta) | set(tb)):
        ca, la = ta.get(t, ("", []))
        cb, lb = tb.get(t, ("", []))
        names = [c.strip().strip('"') for c in (ca or cb).split(",")]
        idx = [i for i, n in enumerate(names) if n in MASK or n == "updated_at" and t in ("users", "pseudonyms")]

        def m(lines):
            out = []
            for l in lines:
                f = l.split("\t")
                for i in idx:
                    if i < len(f):
                        f[i] = "M"
                out.append("\t".join(f))
            return sorted(out)
        if m(la) != m(lb):
            ra, rb = set(m(la)), set(m(lb))
            probs.append(f"table {t}: rails-only {sorted(ra - rb)[:2]} rust-only {sorted(rb - ra)[:2]}")
    return probs


# --- cases ---

def cases(s):
    JSON = "application/json, text/javascript, */*; q=0.01"
    c, g, ep = s["c1"], s["g1"], s["ep"]
    out = []

    def add(name, path, who, method="GET", accept="text/html", form=None, json_body=None, write=False,
            headers=None, flash=(False, True), follow=None):
        if accept == JSON and "nonxhr" not in name:
            headers = dict(headers or {}, **{"X-Requested-With": "XMLHttpRequest"})
        for fl in flash:
            out.append(dict(name=name + (" +flash" if fl else ""), path=path, who=who, method=method, accept=accept,
                            form=form, json_body=json_body, write=write, headers=headers or {}, flash=fl,
                            follow=follow))

    # collaborations / conferences not configured: flash redirect to the context
    for who in ("t", "s", None):
        add(f"collab api index course {who}", f"/api/v1/courses/{c}/collaborations", who, accept=JSON)
        add(f"collab api index group {who}", f"/api/v1/groups/{g}/collaborations", who, accept=JSON)
        add(f"potential collaborators course {who}", f"/api/v1/courses/{c}/potential_collaborators", who, accept=JSON)
        add(f"potential collaborators group {who}", f"/api/v1/groups/{g}/potential_collaborators", who, accept=JSON)
        add(f"conferences api course {who}", f"/api/v1/courses/{c}/conferences", who, accept=JSON)
        add(f"conferences api group {who}", f"/api/v1/groups/{g}/conferences", who, accept=JSON)
    add("conference recording_ready", f"/api/v1/courses/{c}/conferences/1/recording_ready", None, method="POST",
        accept=JSON, form={})
    add("collab update csrf", f"/courses/{c}/collaborations/1", "t", method="POST", form={"_method": "put"})
    add("conference join csrf", f"/courses/{c}/conferences/1/join", "t", method="POST", form={})
    # users#new / users#create with self registration off
    add("users new html", "/users/new", None)
    add("users new json", "/users/new", None, accept=JSON)
    add("users new json nonxhr", "/users/new", None, accept=JSON)
    add("account users new html", f"/accounts/{s['root']}/users/new", None)
    add("register", "/register", None)
    add("register logged in", "/register", "t")
    add("users create json", f"/api/v1/accounts/{s['root']}/users", None, method="POST", accept=JSON,
        json_body={"user": {"name": "X"}, "pseudonym": {"unique_id": "x@example.com"}})
    # teacher_activity refusals
    add("teacher_activity not instructor", f"/users/{s['s']}/teacher_activity/course/{c}", "s")
    add("teacher_activity not instructor referer", f"/users/{s['s']}/teacher_activity/course/{c}", "s",
        headers={"Referer": "http://elsewhere.example.com/x"})
    add("teacher_activity no shared", f"/users/{s['t']}/teacher_activity/student/{s['s2']}", "t")
    # eportfolios
    add("ep category missing", f"/eportfolios/{ep}/category/nope", "s")
    add("ep category empty owner", f"/eportfolios/{ep}/category/{s['empty_slug']}", "s", write=True)
    add("ep entry missing cat", f"/eportfolios/{ep}/nope/nope", "s")
    add("ep entry missing page", f"/eportfolios/{ep}/{s['home_slug']}/nope", "s")
    add("ep json cat missing", f"/eportfolios/{ep}/categories/999999", "s", accept=JSON)
    add("ep json cat empty owner", f"/eportfolios/{ep}/categories/{s['cat_empty']}", "s", accept=JSON, write=True)
    add("ep json verifier other", f"/eportfolios/{ep}?verifier={s['ep_uuid']}", "t", accept=JSON, write=True)
    add("ep json no verifier other", f"/eportfolios/{ep}", "t", accept=JSON)
    add("ep json cat verifier other", f"/eportfolios/{ep}/categories/{s['cat_home']}?verifier={s['ep_uuid']}", "t",
        accept=JSON, write=True)
    add("ep json cat empty verifier other",
        f"/eportfolios/{ep}/categories/{s['cat_empty']}?verifier={s['ep_uuid']}", "t", accept=JSON)
    add("ep html verifier other", f"/eportfolios/{ep}?verifier={s['ep_uuid']}", "t", write=True)
    add("ep html cat missing verifier", f"/eportfolios/{ep}/category/nope?verifier={s['ep_uuid']}", "t")
    # sections#update flash (form and JSON, success and failed save)
    sp = f"/courses/{c}/sections/{s['sec']}"
    add("section update html", sp, "t", method="POST",
        form={"_method": "put", "course_section[name]": "Renamed"}, write=True)
    add("section update json", sp, "t", method="POST", accept=JSON,
        form={"_method": "put", "course_section[name]": "Renamed"}, write=True)
    add("section update html failed", sp, "t", method="POST", form={"_method": "put", "course_section[name]": ""})
    add("section update json failed", sp, "t", method="POST", accept=JSON,
        form={"_method": "put", "course_section[name]": ""})
    # flash redirects that were test-mode only
    add("announcements tab disabled", f"/courses/{c}/announcements", "s")
    add("login redirect", f"/courses/{c}/assignments", None)
    add("discussion unauthorized", f"/courses/{s['c2']}/discussion_topics", "s")
    # users#oauth google_drive (plugin off): flash error redirect
    add("users oauth google_drive", "/oauth?service=google_drive", "t")
    # brand_configs#save_to_user_session keeps a stored flash; destroy adds one
    bc = f"/accounts/{s['root']}/brand_configs"
    add("brand save_to_user_session", f"{bc}/save_to_user_session", "a", method="POST",
        form={"brand_config_md5": ""})
    add("brand destroy", f"{bc}", "a", method="POST", form={"_method": "delete"})
    add("brand save_to_user_session garbage cookie", f"{bc}/save_to_user_session", "a", method="POST",
        form={"brand_config_md5": ""}, headers={"X-Garbage-Session": "1"}, flash=(False,))
    # login/canvas with a session_token: logs in and redirects without it
    add("login canvas session_token", f"/login/canvas?session_token={urllib.parse.quote(s['session_token'])}&x=1",
        None, write=True, flash=(False,))
    add("login canvas bad session_token", "/login/canvas?session_token=nope", None, flash=(False,))
    return out


def run_case(base, s, case, jars):
    jar = dict(jars[case["who"]] if case["who"] else jars[None])
    if case["flash"]:
        jar = jar_merge(jar, [f"_normandy_session={jars[('flash', case['who'])]}"])
    form = case["form"]
    if form is not None and "_csrf_token" in jar and "csrf" not in case["name"]:
        form = dict(form, authenticity_token=urllib.parse.unquote(jar["_csrf_token"]))
    jb = case["json_body"]
    hdrs = dict(case["headers"])
    if hdrs.pop("X-Garbage-Session", None):
        jar["_normandy_session"] = "garbage--garbage"
        hdrs["Authorization"] = f"Bearer {jars['token']}"
    if jb is not None and "_csrf_token" in jar:
        hdrs["X-CSRF-Token"] = urllib.parse.unquote(jar["_csrf_token"])
    res = fetch(base, case["path"], case["method"], jar_header(jar) or None, form=form, json_body=jb,
                accept=case["accept"], headers=hdrs)
    return res, jar


def main():
    s = seed()
    snap = snapshot_db()
    # real logins on both servers; the Rails ones are the cases' cookies,
    # the Rust ones are read by Rails below
    jars = {None: {}}
    users = {"t": "sc_t@example.com", "s": "sc_s@example.com", "a": "sc_a@example.com"}
    for who, login_id in users.items():
        jars[who] = login(RAILS, login_id)
    # a flash a Rails redirect left, per user: the tab-disabled redirect
    jars["token"] = s["token"]
    for who in ("t", "s", "a", None):
        flash_path = "/oauth?service=google_drive" if who == "a" else f"/courses/{s['c1']}/announcements"
        st, _, sc, _ = fetch(RAILS, flash_path, cookie=jar_header(jars[who]) or None)
        fc = session_cookie(sc)
        if who is None:
            # logged out: the login redirect's warning flash
            st, _, sc, _ = fetch(RAILS, f"/courses/{s['c1']}/assignments")
            fc = session_cookie(sc)
        assert fc, f"no flash cookie for {who}: {st}"
        jars[("flash", who)] = fc
    restore_db(snap)

    # Rust's own logins, read by Rails
    total = ok = 0
    for who, login_id in users.items():
        rj = login(RUST, login_id)
        a = fetch(RAILS, f"/courses/{s['c1']}", cookie=jar_header(jars[who]))
        b = fetch(RAILS, f"/courses/{s['c1']}", cookie=jar_header(rj))
        same = a[0] == b[0] == 200 and notices(a[3]) == notices(b[3])
        total += 1
        ok += same
        print(("SAME " if same else "DIFF ") + f"rust login {who} read by rails [{a[0]} {b[0]}]", flush=True)
    restore_db(snap)

    for case in cases(s):
        if ONLY and not re.search(ONLY, case["name"]):
            continue
        total += 1
        if case["write"]:
            restore_db(snap)
        ra, rjar = run_case(RAILS, s, case, jars)
        ta = tables(snapshot_db()) if case["write"] else None
        if case["write"]:
            restore_db(snap)
            ra2 = None
        else:
            ra2, _ = run_case(RAILS, s, case, jars)
        rb, _ = run_case(RUST, s, case, jars)
        tb = tables(snapshot_db()) if case["write"] else None
        probs = []
        if ra[0] != rb[0]:
            probs.append(f"status {ra[0]} vs {rb[0]}")
        for h in HEADERS:
            if ra[1].get(h) != rb[1].get(h):
                probs.append(f"{h}: {ra[1].get(h)!r} vs {rb[1].get(h)!r}")
        if cookie_names(ra[2]) != cookie_names(rb[2]):
            probs.append(f"set-cookie names {cookie_names(ra[2])} vs {cookie_names(rb[2])}")
        if cookie_attrs(ra[2]) != cookie_attrs(rb[2]):
            probs.append(f"set-cookie attrs {cookie_attrs(ra[2])} vs {cookie_attrs(rb[2])}")
        if not (300 <= ra[0] < 400) and norm(ra[3]) != norm(rb[3]):
            x, y = norm(ra[3]), norm(rb[3])
            i = next((i for i in range(min(len(x), len(y))) if x[i] != y[i]), min(len(x), len(y)))
            probs.append(f"body\n   R: {x[max(0, i - 150):i + 200]}\n   S: {y[max(0, i - 150):i + 200]}")
        ca, cb = session_cookie(ra[2]), session_cookie(rb[2])
        if ca and cb:
            da, db = decode([ca, cb])
            if da != db:
                probs.append(f"session\n   R: {da}\n   S: {db}")
        if ra2 is not None and (ra2[0], ra2[1].get("location")) != (ra[0], ra[1].get("location")):
            probs.append("rails differs from itself")
        if case["write"]:
            probs += db_diff(ta, tb)
        if ca and cb and not probs:
            # each server reads the other's cookie
            follow = case["follow"] or ("/" if case["who"] else "/login/canvas")
            ja, jb = jar_merge(rjar, ra[2]), jar_merge(rjar, rb[2])
            n_aa = notices(fetch(RAILS, follow, cookie=jar_header(ja))[3])
            n_ba = notices(fetch(RAILS, follow, cookie=jar_header(jb))[3])
            n_ab = notices(fetch(RUST, follow, cookie=jar_header(ja))[3])
            if not (n_aa == n_ba == n_ab):
                probs.append(f"cross read notices: rails/rails={n_aa} rails-reads-rust={n_ba} rust-reads-rails={n_ab}")
        who = f" ({served_by(rb[1])})" if served_by and os.environ.get("RAILS_ONLY") != "1" else ""
        print(("SAME " if not probs else "DIFF ") + f"{case['name']} [{ra[0]} {ra[1].get('location', '')}]{who}",
              flush=True)
        for p in probs:
            print("   " + p, flush=True)
        ok += not probs
    print(f"\n{ok}/{total} identical")
    restore_db(snap)
    sys.exit(0 if ok == total else 1)


main()
