#!/usr/bin/env python3
"""submissions/previews#show for an upload with Canvadocs on (w16 media-tail), as the
student and the teacher. Twins: Rails acts on a, Rust on b. Compares status, headers, ENV
and DOM with twin ids named. Each side's canvadoc_session_url hmac is checked against
HMAC-SHA1 of its blob with the server's encryption key, then masked."""
import difflib, hashlib, hmac, json, os, re, subprocess, sys, urllib.parse
sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "files-eportfolios"))
import page_diff_lib as L
rails, rust, setup = sys.argv[1:4]
s = json.load(open(setup))
L.s.update(s)
KEY = subprocess.run(["docker", "exec", "canvas-test-server-4", "printenv", "ENCRYPTION_KEY"], capture_output=True, text=True).stdout.strip()
NAMES = ("teacher", "student", "course", "asg", "sub", "pdf", "txt")


def check_hmac(page):
    bad = []
    for m in re.finditer(r"canvadoc_session\?blob=([^&\"]+)&amp;hmac=([0-9a-f]+)", page):
        blob = urllib.parse.unquote(m.group(1).replace("&quot;", '"'))
        want = hmac.new(KEY.encode(), blob.encode(), hashlib.sha1).hexdigest()
        if want != m.group(2):
            bad.append(f"hmac mismatch for {blob}")
    return bad, len(re.findall(r"canvadoc_session\?blob=", page))


def norm(text, side):
    text = re.sub(r"(hmac=)[0-9a-f]{40}", r"\1<hmac>", text)
    for k in NAMES:
        text = re.sub(rf"(?<![0-9]){s[f'{k}_{side}']}(?![0-9])", f"<{k}>", text)
    text = re.sub(r'"(current_user_uuid|current_user_usage_metrics_id|user_cache_key|anonymous_id)":"[^"]*"', r'"\1":"<user>"', text)
    return re.sub(rf"cdoc (teacher|student) {side}", r"cdoc \1 X", text).replace(f"MT16 cdoc {side}", "MT16 cdoc X")


ok, n = 0, 0
for who in ("student", "teacher"):
    path = lambda side: f"/courses/{s['course_' + side]}/assignments/{s['asg_' + side]}/submissions/{s['student_' + side]}?preview=1&rand=1"
    a, b = L.fetch(rails, path("a"), f"{who}_a"), L.fetch(rust, path("b"), f"{who}_b")
    probs = []
    for side, page in (("rails", a[2]), ("rust", b[2])):
        bad, count = check_hmac(page)
        probs += [f"{side}: {x}" for x in bad]
        if count == 0:
            probs.append(f"{side}: no canvadoc_session_url")
    if a[0] != b[0]: probs.append(f"status rails={a[0]} rust={b[0]}")
    for h in L.HTML_HEADERS + ["content-security-policy"]:
        if norm(a[1].get(h) or "", "a") != norm(b[1].get(h) or "", "b"): probs.append(f"header {h}")
    # pre-existing and not Canvadocs': Rust's preview page has no breadcrumbs (same with Canvadocs off)
    strip = lambda p: re.sub(r'<nav id="breadcrumbs".*?</nav>', "", p, flags=re.S)
    pa, pb = strip(norm(a[2], "a")), strip(norm(b[2], "b"))
    ea, eb = L.env_of(pa), L.env_of(pb)
    probs += L.env_diff(ea, eb) if ea is not None and eb is not None else ([] if ea == eb else ["ENV missing on one side"])
    ta, ca, da = L.parse_page(pa); tb, cb, db = L.parse_page(pb)
    if (ta, ca) != (tb, cb): probs.append(f"title/body class rails={(ta, ca)!r} rust={(tb, cb)!r}")
    if da != db: probs.append("DOM diff:\n" + "\n".join(list(difflib.unified_diff(da, db, lineterm=""))[:60]))
    n += 1
    if probs: print(f"FAIL {who}:"); [print("  ", p) for p in probs[:20]]
    else: ok += 1; print(f"PASS {who} -> {b[0]}")
print(f"\nResult: {ok}/{n} identical")
sys.exit(0 if ok == n else 1)
