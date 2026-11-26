#!/usr/bin/env python3
"""Gate 1 for borderless LTI launches (external_tools#show display=borderless
and external_tools#sessionless_launch). Diffs status, headers, bundles, ENV,
and launch HTML structure between Rails and Rust on the same DB state."""
import difflib, json, re, sys, urllib.error, urllib.parse, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
HEADERS = ["content-type", "location", "cache-control"]
# Known global page/env.rs keys omitted on all Rust HTML pages
KNOWN_ENV_OMITTED = {"NEW_USER_TUTORIALS", "NEW_USER_TUTORIALS_ENABLED_AT_ACCOUNT"}


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None


opener = urllib.request.build_opener(NoRedirect)


def send(base, path, who, accept="text/html"):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]),
        "Accept": accept,
    }
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s[who + "_p"])
    try:
        r = opener.open(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()


def extract_page(raw: bytes):
    txt = raw.decode("utf-8", errors="replace").replace("&#x2f;", "/")
    env_m = re.search(r"ENV = (\{.*?\});\n", txt)
    env = json.loads(env_m.group(1)) if env_m else None
    if env is not None:
        for k in KNOWN_ENV_OMITTED:
            env.pop(k, None)
        if "LTI_TOOL_FORM_ID" in env:
            assert re.fullmatch(r"\d+", str(env["LTI_TOOL_FORM_ID"])), env["LTI_TOOL_FORM_ID"]
            env["LTI_TOOL_FORM_ID"] = "NUM"
    title_m = re.search(r"<title>(.*?)</title>", txt)
    bundles = re.findall(r"push\('([^']+)'\)", txt)
    has_body_tag = "<body" in txt
    wrapper = re.search(r'<div class="tool_content_wrapper[^>]*>', txt)
    form = re.search(r"<form [^>]*>", txt)
    iframe = re.search(r'<iframe[^>]*class="tool_launch"[^>]*>', txt)
    fwd = 'id="post_message_forwarding"' in txt

    def norm_tag(m):
        if not m:
            return None
        t = " ".join(m.group(0).split()).replace(" >", ">")
        t = re.sub(r'data-tool-wrapper-id="[^"]+"', 'data-tool-wrapper-id="UUID"', t)
        t = re.sub(r"tool_(form|content)_\d+", r"tool_\1_NUM", t)
        return t

    return {
        "title": title_m.group(1) if title_m else None,
        "bundles": bundles,
        "has_body_tag": has_body_tag,
        "has_forwarding_frame": fwd,
        "wrapper": norm_tag(wrapper),
        "form": norm_tag(form),
        "iframe": norm_tag(iframe),
        "env": env,
    }


def compare(label, a, b):
    probs = [f"status {a[0]} vs {b[0]}"] if a[0] != b[0] else []
    for h in HEADERS:
        if a[1].get(h) != b[1].get(h):
            probs.append(f"{h}: {a[1].get(h)!r} vs {b[1].get(h)!r}")
    if a[0] == 200 and b[0] == 200 and "text/html" in a[1].get("content-type", ""):
        pa, pb = extract_page(a[2]), extract_page(b[2])
        for k in ("title", "bundles", "has_body_tag", "has_forwarding_frame", "wrapper", "form", "iframe"):
            if pa[k] != pb[k]:
                probs.append(f"{k}:\n    rails={pa[k]!r}\n    rust ={pb[k]!r}")
        if pa["env"] != pb["env"]:
            ea, eb = pa["env"] or {}, pb["env"] or {}
            for k in sorted(set(ea) | set(eb)):
                if ea.get(k) != eb.get(k):
                    probs.append(f"ENV.{k}: {ea.get(k)!r} vs {eb.get(k)!r}")
    elif a[2] != b[2]:
        diff = list(
            difflib.unified_diff(
                a[2].decode("utf-8", "replace").splitlines(),
                b[2].decode("utf-8", "replace").splitlines(),
                fromfile="rails",
                tofile="rust",
                lineterm="",
                n=1,
            )
        )
        probs.append("body diff:\n" + "\n".join(diff[:30]))
    if probs:
        print(f"DIFF {label}\n  " + "\n  ".join(probs))
        return False
    return True


cid = s["course_id"]
rid = s["root_id"]
reqs = [
    ("teacher", f"/courses/{cid}/external_tools/{s['t_post']}?display=borderless&launch_type=post_grades"),
    ("admin", f"/courses/{cid}/external_tools/{s['t_post']}?display=borderless&launch_type=post_grades"),
    ("student", f"/courses/{cid}/external_tools/{s['t_post']}?display=borderless&launch_type=post_grades"),
    ("outsider", f"/courses/{cid}/external_tools/{s['t_post']}?display=borderless&launch_type=post_grades"),
    (None, f"/courses/{cid}/external_tools/{s['t_post']}?display=borderless&launch_type=post_grades"),
    ("teacher", f"/courses/{cid}/external_tools/{s['t_post']}?display=borderless&launch_type=discussion_topic_index_menu&placement=discussion_topic_index_menu"),
    ("teacher", f"/courses/{cid}/external_tools/{s['t_borderless_cfg']}"),
    ("student", f"/courses/{cid}/external_tools/{s['t_borderless_cfg']}"),
    ("teacher", f"/courses/{cid}/external_tools/{s['t_window']}?display=borderless"),
    ("teacher", f"/courses/{cid}/external_tools/{s['t_post']}?display=borderless&launch_type=course_navigation"),
    ("teacher", f"/courses/{cid}/external_tools/sessionless_launch?verifier=bogus"),
    (None, f"/courses/{cid}/external_tools/sessionless_launch?verifier=bogus"),
]

same, total = 0, 0
for who, path in reqs:
    total += 1
    if compare(f"{who} {path}", send(rails, path, who), send(rust, path, who)):
        same += 1

# Single-use sessionless_launch HTML tests (course & account)
for label, gen_path, who in [
    ("course sessionless teacher", f"/api/v1/courses/{cid}/external_tools/sessionless_launch?id={s['t_post']}", "teacher"),
    ("course sessionless student", f"/api/v1/courses/{cid}/external_tools/sessionless_launch?id={s['t_borderless_cfg']}", "student"),
    ("account sessionless admin", f"/api/v1/accounts/{rid}/external_tools/sessionless_launch?id={s['t_acct']}", "admin"),
]:
    total += 1
    r1 = send(rails, gen_path, who, accept="application/json")
    r2 = send(rails, gen_path, who, accept="application/json")
    u1 = urllib.parse.urlparse(json.loads(r1[2])["url"])
    u2 = urllib.parse.urlparse(json.loads(r2[2])["url"])
    p1 = u1.path + "?" + u1.query
    p2 = u2.path + "?" + u2.query
    a = send(rails, p1, who)
    b = send(rust, p2, who)
    b_replay = send(rust, p2, who)
    if b_replay[0] != 404:
        print(f"DIFF {label} replay: expected 404, got {b_replay[0]}")
    elif compare(label, a, b):
        same += 1

print(f"{same} of {total} identical")
sys.exit(0 if same == total else 1)
