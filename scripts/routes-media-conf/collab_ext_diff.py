#!/usr/bin/env python3
"""XHR collaboration update (course + group) and HTML group collaboration update parity."""
import difflib, json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "files-eportfolios"))
import page_diff_lib as L
rails, rust, setup = sys.argv[1:4]
s = json.load(open(setup))
L.s.update(s)
BROWSER = "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,*/*;q=0.8"
COLS = "category,message,subject,url,user_id,email,during_tests,user_agent,request_method,http_env,account_id,comments,zendesk_ticket_id,data"
MASK = [
    (re.compile(r"^(request_id: ).*$", re.M), r"\1<rci>"),
    (re.compile(r"^(  hash: ).*$", re.M), r"\1<hash>"),
    (re.compile(r"^(hostname: ).*$", re.M), r"\1<host>"),
    (re.compile(r"^(pid: ).*$", re.M), r"\1<pid>"),
]


def psql(sql):
    return subprocess.run(
        ["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "canvas_test_4", "-At", "-F", "\x1f", "-c", sql],
        capture_output=True, text=True, check=True,
    ).stdout


def name(text, side):
    for k in ("cc_doc", "gc_doc", "gc_nodoc", "course", "group", "teacher", "student"):
        text = re.sub(rf"(?<![0-9a-f]){s[f'{k}_{side}']}(?![0-9a-f])", f"<{k}>", text)
    text = re.sub(r'"(current_user_uuid|current_user_usage_metrics_id|user_cache_key|anonymous_id)":"[^"]*"', r'"\1":"<user>"', text)
    text = re.sub(r"^HTTP_X_FORWARDED_FOR: .*\n", "", text, flags=re.M)
    for prefix in ("RMC collab teacher", "RMC collab student", "RMC collab", "RMC group", "Course Doc", "Group Doc", "Group NoDoc"):
        text = text.replace(f"{prefix} {side}", f"{prefix} X")
    text = re.sub(rf"doc_([cg])_{side}", r"doc_\1_X", text)
    text = re.sub(rf"/d/([cg])_{side}", r"/d/\1_X", text)
    text = re.sub(rf"rmcc([ts]){side}_", r"rmcc\1X_", text)
    return text


def post(base, side, ctx_kind, which, who, form, xhr=False):
    h = {
        "Host": "127.0.0.1:3000", "Accept": BROWSER, "User-Agent": "w16-rmc-diff", "Accept-Encoding": "identity",
        "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Now": L.FROZEN_NOW, "X-Canvas-Test-Time-Frozen": "1",
        "Content-Type": "application/x-www-form-urlencoded",
    }
    if who is not None:
        h["X-Canvas-Test-Pseudonym"] = str(s[f"{who}_{side}_p"])
    if xhr:
        h["X-Requested-With"] = "XMLHttpRequest"
    n = int(psql("select coalesce(max(id),0) from error_reports").strip())
    ctx_path = f"groups/{s['group_' + side]}" if ctx_kind == "group" else f"courses/{s['course_' + side]}"
    req = urllib.request.Request(
        f"{base}/{ctx_path}/collaborations/{s[which + '_' + side]}", headers=h, method="POST",
        data=urllib.parse.urlencode(form).encode(),
    )
    try:
        r = L.opener.open(req, timeout=120)
        res = r.status, {k.lower(): v for k, v in r.headers.items()}, r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        res = e.code, {k.lower(): v for k, v in e.headers.items()}, e.read().decode("utf-8", "replace")
    rows = psql(f"select {COLS} from error_reports where id > {n} order by id desc limit 1").rstrip("\n")
    for rx, rep in MASK:
        rows = rx.sub(rep, rows)
    collab = psql(f"select title, description, url, document_id, updated_at from collaborations where id = {s[which + '_' + side]}")
    collab = re.sub(r"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d(\.\d+)?", lambda m: m.group(0) if m.group(0).startswith("2026-11-25 12:00:00") else "<fixture>", collab)
    return res, name(rows, side), name(collab, side)


form = {"_method": "put", "collaboration[title]": "Edited", "collaboration[description]": "Desc", "user[]": ""}
cases = [
    ("course xhr doc", "course", "cc_doc", "teacher", True),
    ("group html doc", "group", "gc_doc", "teacher", False),
    ("group html nodoc", "group", "gc_nodoc", "teacher", False),
    ("group xhr doc", "group", "gc_doc", "teacher", True),
    ("group student refused", "group", "gc_doc", "student", False),
]
ok = 0
for label, ctx_kind, which, who, xhr in cases:
    (a, ra, ca), (b, rb, cb) = post(rails, "a", ctx_kind, which, who, form, xhr), post(rust, "b", ctx_kind, which, who, form, xhr)
    probs = []
    if a[0] != b[0]:
        probs.append(f"status rails={a[0]} rust={b[0]}")
    for hd in L.HTML_HEADERS + ["content-security-policy", "location"]:
        if name(a[1].get(hd) or "", "a") != name(b[1].get(hd) or "", "b"):
            probs.append(f"header {hd}: rails={a[1].get(hd)!r} rust={b[1].get(hd)!r}")
    if "json" in (a[1].get("content-type") or ""):
        na, nb = (re.sub(r"ID: \d+", "ID: <id>", x[2]) for x in (a, b))
        if na != nb:
            probs.append(f"JSON rails={na[:250]!r} rust={nb[:250]!r}")
    else:
        ea, eb = L.env_of(name(a[2], "a")), L.env_of(name(b[2], "b"))
        probs += L.env_diff(ea, eb) if ea is not None and eb is not None else ([] if ea == eb else ["ENV missing"])
        ta, xa, da = L.parse_page(name(a[2], "a"))
        tb, xb, db = L.parse_page(name(b[2], "b"))
        if (ta, xa) != (tb, xb):
            probs.append(f"title/class rails={(ta, xa)!r} rust={(tb, xb)!r}")
        if da != db:
            probs.append("DOM diff:\n" + "\n".join(list(difflib.unified_diff(da, db, lineterm=""))[:40]))
    if ra != rb:
        probs.append("ErrorReport diff:\n" + "\n".join(difflib.unified_diff(ra.split("\n"), rb.split("\n"), "rails", "rust", lineterm="")))
    if ca != cb:
        probs.append(f"collab rails={ca!r} rust={cb!r}")
    if probs:
        print(f"FAIL {label}:")
        for p in probs[:15]:
            print(" ", p)
    else:
        ok += 1
        print(f"PASS {label} -> {b[0]}")
print(f"\nResult: {ok}/{len(cases)} identical")
sys.exit(0 if ok == len(cases) else 1)
