#!/usr/bin/env python3
"""Gate 1 for page-tools: every page family the check suite reaches, for an
admin, a sub-account admin, a teacher, a student and a logged-out visitor,
on the fixture in setup.rb (TOOLS=1: many external tools; TOOLS=0: none).
Compares status, Location, ENV and the normalized HTML, records who served
each Rust response (served.py) and the rows each request wrote
(dbchanges.py: times and uuids masked, new rows named by insert order).

Usage: SLOT=3 TOOLS=1 pages_diff.py [case-substring...]
"""
import json, os, re, subprocess, sys, time, urllib.error, urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, ".."))
from served import rust_served

os.environ.setdefault("CANVAS_DB", f"canvas_test_{os.environ.get('SLOT', '3')}")
sys.path.insert(0, HERE)
import dbchanges as d

SLOT = int(os.environ.get("SLOT", "3"))
TOOLS = os.environ.get("TOOLS", "1")
# PT_TZ=1: setup.rb's time zone fixture; its fixed timestamps stay unmasked
PT_TZ = os.environ.get("PT_TZ", "0")
RAILS_C = f"canvas-test-server-{SLOT}"
RUST_C = f"canvas-rust-test-server-{SLOT}"
os.environ.setdefault("CANVAS_RUST_SERVER_NAME", RUST_C)


def ip(name):
    return subprocess.check_output(
        ["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", name], text=True
    ).strip()


RAILS = f"http://{ip(RAILS_C)}:3000"
RUST = f"http://{ip(RUST_C)}:3000"
# CONTROL=1 sends both sides to Rails: what differs then is harness noise
if os.environ.get("CONTROL") == "1":
    RUST = RAILS
ENV_RE = re.compile(r"\n\s*ENV = (\{.*?\});\n", re.S)


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):
        return None


OPENER = urllib.request.build_opener(NoRedirect)


def setup(mode, side=""):
    with open(os.path.join(HERE, "setup.rb")) as f:
        out = subprocess.run(
            ["docker", "exec", "-i", "-e", "DISABLE_SPRING=1", "-e", f"TOOLS={TOOLS}", "-e", f"PT_TZ={PT_TZ}", "-e", f"MODE={mode}",
             "-e", f"SIDE={side}", RAILS_C, "bin/rails", "runner", "-"],
            stdin=f, capture_output=True, text=True,
        )
    lines = [l for l in out.stdout.splitlines() if l.startswith("{")]
    if not lines:
        print(out.stdout[-2000:], out.stderr[-4000:])
        sys.exit("setup failed")
    return json.loads(lines[-1])


def fetch(base, path, pid):
    h = {"Host": "127.0.0.1:3000", "Accept": "text/html,application/xhtml+xml", "X-Canvas-Test-Reset": "1"}
    if pid:
        h["X-Canvas-Test-Pseudonym"] = str(pid)
    try:
        r = OPENER.open(urllib.request.Request(base + path, headers=h), timeout=120)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("Location"), r.read().decode("utf-8", errors="replace"), r.headers


def parse_env(body):
    m = ENV_RE.search(body)
    if not m:
        return None
    # rename() turned bare ids into <names>; quote them so the JSON parses
    text = re.sub(r'(?<=[:\[,])(<[^<>"\s]+>)(?=[,\]}])', r'"\1"', m.group(1))
    try:
        return json.loads(text)
    except ValueError:
        return {"<unparsed>": m.group(1)}


# conversation_cache_key, discussion_cache_key: encrypted with a random IV, differs between two Rails runs
PER_USER = {"conversation_cache_key", "discussion_cache_key", "user_cache_key", "current_user_uuid", "current_user_usage_metrics_id", "anonymous_id", "uuid"}


def mask(x):
    if isinstance(x, dict):
        return {k: ("PER_USER" if k in PER_USER else "JWT" if isinstance(v, str) and v.startswith("eyJ") else mask(v))
                for k, v in x.items()}
    if isinstance(x, list):
        return [mask(v) for v in x]
    return x


def env_diffs(a, b, path, depth=0):
    """The differing leaves of two ENV values (at most 4 levels down)."""
    if a == b:
        return []
    if depth < 4 and isinstance(a, dict) and isinstance(b, dict):
        out = []
        for k in list(a) + [k for k in b if k not in a]:
            out += env_diffs(a.get(k), b.get(k), f"{path}[{k}]", depth + 1)
        if not out:
            out = [(path + " (key order)", list(a), list(b))]
        return out
    return [(path, a, b)]


def mask_time(m):
    """An ISO time as TIME. With PT_TZ only run-time stamps are masked, and
    they keep their offset; the fixture's own times are years away."""
    if PT_TZ != "1":
        return "TIME"
    year = int(m.group(0)[:4])
    return "TIME" + m.group(2) if abs(year - time.gmtime().tm_year) <= 1 else m.group(0)


def rename(text, names):
    """Each side's ids and email tags as shared names."""
    text = re.sub(r"-(rails|rust)@example", "-SIDE@example", text)
    # random per render: the preview iframe's `rand`, a file's signed sf_verifier
    text = re.sub(r"rand=\d+", "rand=RAND", text)
    text = re.sub(r"eyJ[A-Za-z0-9_\-]+\.[A-Za-z0-9_\-]+\.[A-Za-z0-9_\-]*", "JWT", text)
    text = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?(Z|[+-]\d\d:\d\d)", mask_time, text)
    for i in sorted((i for i in names if isinstance(i, str)), key=len, reverse=True):
        text = text.replace(i, names[i])
    for i in sorted((i for i in names if isinstance(i, int) and i >= 1_000_000), key=lambda i: -len(str(i))):
        # (`%2F` before an id in a URL-encoded path)
        text = re.sub(rf"(?:(?<![A-Za-z0-9.])|(?<=%2F)){i}(?![A-Za-z0-9]|\.\d)", names[i], text)
    return text


def normalize_html(body):
    body = ENV_RE.sub("\nENV = <CHECKED>;\n", body)
    body = re.sub(r"<!--.*?-->", "", body, flags=re.S)
    body = body.replace("&#x2f;", "/").replace("\\u0026", "&amp;")
    body = body.replace('href="http://127.0.0.1:3000/', 'href="/')
    body = re.sub(r'name="csrf-token" content="[^"]+"', 'name="csrf-token" content="CSRF"', body)
    body = re.sub(r'name="authenticity_token" value="[^"]+"', 'name="authenticity_token" value="CSRF"', body)
    body = re.sub(r"eyJ[A-Za-z0-9_\-]+\.[A-Za-z0-9_\-]+\.[A-Za-z0-9_\-]*", "JWT", body)
    body = re.sub(r"\s+>", ">", body)
    body = re.sub(r">\s+", ">", body)
    body = re.sub(r"\s+<", "<", body)
    body = re.sub(r"\s+", " ", body).strip()
    body = re.sub(r'class="([^"]*)"', lambda m: 'class="' + " ".join(m.group(1).split()) + '"', body)
    # both sides' sub-accounts share a name, so which one comes first (and
    # carries `selected`) depends on fixture order: sort such neighbours
    body = re.sub(r'(?:<option value="(<[^"]+>)"[^>]*>[^<]*</option>)(?:<option value="\1"[^>]*>[^<]*</option>)+',
                  lambda m: "".join(sorted(re.findall(r"<option.*?</option>", m.group(0)))), body)
    return body


COURSE = ["", "/assignments", "/assignments/{asg}", "/assignments/{asg}/edit", "/assignments/new",
          "/assignments/syllabus", "/assignments/{asg}/peer_reviews", "/assignments/{asg}/submissions/{student}",
          "/modules", "/modules/progressions", "/grades", "/grades/{student}", "/gradebook",
          "/gradebook/speed_grader?assignment_id={asg}", "/gradebook/history", "/gradebook_uploads/new", "/settings",
          "/users", "/users/{student}", "/files", "/files/{file}", "/pages", "/pages/pt-page", "/pages/pt-page/edit",
          "/discussion_topics", "/discussion_topics/{topic}", "/discussion_topics/{topic}/edit",
          "/discussion_topics/new", "/announcements", "/quizzes", "/quizzes/{quiz}", "/quizzes/{quiz}/edit",
          "/outcomes", "/rubrics", "/rubrics/{rubric}", "/external_tools", "/course_pacing", "/groups",
          "/content_migrations", "/collaborations", "/conferences", "/sections/{sec}", "/question_banks",
          "/calendar_events/new", "/calendar_events/{ev}/edit", "/copy", "/accessibility", "/grading_standards",
          "/ai_experiences"]
USER = ["/", "/profile", "/profile/settings", "/profile/communication", "/profile/content_shares", "/calendar",
        "/calendar2", "/conversations", "/courses", "/grades", "/files", "/users/self/files", "/services",
        "/dashboard-sidebar", "/users/{me}", "/eportfolios/{ep}", "/groups/{g}", "/groups/{g}/users",
        "/groups/{g}/files", "/groups/{g}/announcements", "/groups/{g}/discussion_topics", "/groups/{g}/pages",
        "/login", "/login/canvas"]
ACCOUNT = ["", "/settings", "/users", "/external_tools", "/admin_tools", "/permissions", "/authentication_providers",
           "/grading_standards", "/developer_keys", "/outcomes", "/avatars", "/calendar_settings", "/question_banks",
           "/rubrics", "/sub_accounts", "/grading_settings"]
# who: (pseudonym key, user key); anon has no login
ROLES = {"ap": ("ap", "admin"), "sap": ("sap", "subadmin"), "tp": ("tp", "teacher"), "tap": ("tap", "ta"),
         "sp": ("sp", "student"), "op": ("op", "observer"), "anon": (None, "student")}


def tr_sorted(body):
    """Each table's rows sorted (users#grades' course_details tables have no tbody)."""
    rows = lambda m: m.group(1) + "".join(sorted(re.findall(r"<tr.*?</tr>", m.group(2), re.S))) + m.group(3)
    body = re.sub(r"(<tbody[^>]*>)(.*?)(</tbody>)", rows, body, flags=re.S)
    return re.sub(r"(<table class=\"course_details[^>]*>)(.*?)(</table>)", rows, body, flags=re.S)


def cases(s):
    """(name, path, pseudonym) for every role and page; names don't depend on the side."""
    tmpl = [f"/courses/{{c}}{p}" for p in COURSE]
    tmpl += [f"/courses/{{c2}}{p}" for p in ("", "/assignments", "/users", "/settings")]
    tmpl += [f"/courses/{{{k}}}{p}" for k in ("c4", "c5", "c6") for p in ("", "/settings", "/modules")]
    tmpl += USER
    tmpl += [f"/accounts/{{{k}}}{p}" for k in ("a", "sub") for p in ACCOUNT]
    out = []
    for who, (pk, uk) in ROLES.items():
        vals = {**s, "me": s[uk]}
        for t in tmpl:
            out.append((f"{who} {t}", t.format(**vals), s[pk] if pk else None))
    return out


HW = r"""
CREATE OR REPLACE FUNCTION pg_temp.hw() RETURNS SETOF text LANGUAGE plpgsql AS $$
DECLARE t text; m bigint;
BEGIN
  FOR t IN SELECT c.table_name FROM information_schema.columns c
           WHERE c.table_schema = 'public' AND c.column_name = 'id' AND c.data_type = 'bigint' LOOP
    EXECUTE format('SELECT coalesce(max(id), 0) FROM public.%I', t) INTO m;
    RETURN NEXT t || ' ' || m;
  END LOOP;
END $$;
SELECT * FROM pg_temp.hw();
"""
HIGH = {}


def users_now():
    """The fixture users' rows less updated_at, by id."""
    out = {}
    for line in d.psql("SELECT to_jsonb(u) - 'updated_at' FROM public.users u WHERE u.name LIKE 'pt\\_%';").splitlines():
        if line.startswith("{"):
            j = json.loads(line)
            out[j["id"]] = j
    return out


def drop_touches(ch, before):
    """Rails' `touch_context` stops for the whole process once any save skips
    it (`@@skip_touch_context ||= ...`), so whether a folder save touches its
    user differs between two Rails runs: a users row whose only change is
    updated_at is not compared."""
    rows = [r for r in ch.get("users", [])
            if {k: v for k, v in r.items() if k != "updated_at"} != before.get(r.get("id"))]
    if rows:
        ch["users"] = rows
    else:
        ch.pop("users", None)
    return ch


def rows_of(ch, names):
    """A request's row changes with the side's names; rows it inserted join
    the side's names (table and per-side count), so later pages agree."""
    for t, rs in sorted(ch.items()):
        for r in sorted(rs, key=lambda r: r.get("id") or 0):
            if isinstance(r.get("id"), int) and r["id"] not in names and r["id"] > HIGH.get(t, 0):
                n = sum(1 for v in names.values() if v.startswith(f"<{t}+"))
                names[r["id"]] = f"<{t}+{n}>"
    return json.loads(rename(json.dumps(d.normalize(ch, {i: v for i, v in names.items() if isinstance(i, int)}, mask_cols=("uuid",))), {}))


def main():
    base = setup("base")
    print("tools:", len(base["tools"]))
    for line in d.psql(HW).splitlines():
        if re.fullmatch(r"\w+ \d+", line.strip()):
            t, m = line.split()
            HIGH[t] = int(m)
    sides, names = {}, {}
    for k in ("rails", "rust"):
        x = d.mark()
        sides[k] = setup("side", k)
        rows = d.changes(x)
        # every row the side created, named by table and insert order
        names[k] = {r["id"]: f"<{t}#{i}>" for t, rs in rows.items()
                    for i, r in enumerate(sorted(rs, key=lambda r: r.get("id") or 0)) if isinstance(r.get("id"), int)}
        names[k].update({v: f"<{n}>" for n, v in sides[k].items() if n != "a"})
        for t, rs in rows.items():
            HIGH[t] = max([HIGH.get(t, 0)] + [r["id"] for r in rs if isinstance(r.get("id"), int)])
        # and their random tokens (uuids, lti ids), for feeds and ENV
        names[k].update({r[c]: f"<{t}#{i}.{c}>" for t, rs in rows.items()
                         for i, r in enumerate(sorted(rs, key=lambda r: r.get("id") or 0))
                         for c in r if isinstance(r[c], str) and re.fullmatch(r"[A-Za-z0-9_\-]{20,}", r[c])})
    # the fixtures share the root account, so root lists (sub-accounts, admins)
    # show the other side's rows too: give them the same names as one's own
    names = {k: {**names[o], **names[k]} for k, o in (("rails", "rust"), ("rust", "rails"))}
    want = sys.argv[1:]
    same = served = 0
    total = 0
    reasons = {}
    for (name, path, pid), (_, upath, upid) in zip(cases(sides["rails"]), cases(sides["rust"])):
        if want and not any(w in name for w in want):
            continue
        total += 1
        before, x = users_now(), d.mark()
        r = fetch(RAILS, path, pid)
        r_rows = rows_of(drop_touches(d.changes(x), before), names["rails"])
        before, x = users_now(), d.mark()
        u = fetch(RUST, upath, upid)
        u_rows = rows_of(drop_touches(d.changes(x), before), names["rust"])
        r = (r[0], r[1] and rename(r[1], names["rails"]), rename(r[2], names["rails"]), r[3])
        u = (u[0], u[1] and rename(u[1], names["rust"]), rename(u[2], names["rust"]), u[3])
        row_diffs = d.diff(r_rows, u_rows)
        if os.environ.get("DUMP"):
            os.makedirs(os.environ["DUMP"], exist_ok=True)
            for side, body in (("rails", r[2]), ("rust", u[2])):
                with open(os.path.join(os.environ["DUMP"], re.sub(r"\W+", "_", name) + "." + side), "w") as f:
                    f.write(body)
        by_rust = rust_served(u[3])
        served += by_rust
        r_env, u_env = mask(parse_env(r[2])), mask(parse_env(u[2]))
        if name.endswith(" /grades"):
            # users#grades lists courses in an order two Rails runs don't share
            r, u = [(x[0], x[1], tr_sorted(x[2]), x[3]) for x in (r, u)]
        if re.search(r"/grades(/\{student\})?$", name):
            # courses_with_grades has no ORDER BY in Rails either: heap order
            for e in (r_env, u_env):
                if isinstance(e, dict) and isinstance(e.get("courses_with_grades"), list):
                    e["courses_with_grades"].sort(key=lambda c: json.dumps(c, sort_keys=True))
        ok = r[0] == u[0] and r[1] == u[1] and r_env == u_env and normalize_html(r[2]) == normalize_html(u[2]) and not row_diffs
        same += ok
        writes = ",".join(sorted(r_rows)) or "-"
        print(f"{'SAME' if ok else 'DIFF'} {r[0]} {u[0]} [{'rust' if by_rust else 'proxy'}] {name} | writes: {writes}")
        for line in row_diffs:
            print("  rows:", line)
        if not ok:
            if r[1] != u[1]:
                print("  location:", r[1], u[1])
            if isinstance(r_env, dict) and isinstance(u_env, dict):
                for path, a, b in env_diffs(r_env, u_env, "ENV"):
                    print(f"  {path}: rails={json.dumps(a)[:300]}\n      rust={json.dumps(b)[:300]}")
            x, y = normalize_html(r[2]), normalize_html(u[2])
            if x != y:
                i = next((i for i in range(min(len(x), len(y))) if x[i] != y[i]), min(len(x), len(y)))
                print("  rails:", x[max(0, i - 200):i + 200])
                print("  rust: ", y[max(0, i - 200):i + 200])
    print(f"\nTOOLS={TOOLS} PT_TZ={PT_TZ}: {same}/{total} identical, {served}/{total} served by Rust")
    sys.exit(0 if same == total else 1)


main()
