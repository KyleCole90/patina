#!/usr/bin/env python3
"""Parse Rust server logs (ANSI-stripped) and report served='rust' vs fallbacks
for `accounts` group routes, matching exact (method, path) patterns."""
import csv
import os
import re
import sys
from collections import Counter, defaultdict

ANSI_RX = re.compile(r"\x1b\[[0-9;]*m")
SERVED_RX = re.compile(r'served="(rust|proxy)"')
METHOD_RX = re.compile(r"method=([A-Z]+)")
PATH_RX = re.compile(r'path="([^"]+)"')
WHY_RX = re.compile(r'(?:why|fallback)="([^"]+)"')

# Extra routes registered in accounts.rs beyond route-actions.tsv rows:
EXTRA_PORTED = [
    ("GET", "/api/v1/permissions/groups", "permissions_help#groups"),
    ("GET", "/api/v1/accounts/:account_id/users/:user_id/account_notifications/:id", "account_notifications#show_deprecated"),
    ("DELETE", "/api/v1/accounts/:account_id/users/:user_id/account_notifications/:id", "account_notifications#user_close_notification_deprecated"),
]


def path_to_regex(template: str) -> re.Pattern:
    # Handle optional glob suffix like (/accounts/:account_id/settings(/*full_path))
    has_glob = "(/*full_path)" in template
    base = template.replace("(/*full_path)", "")
    parts = base.split("/")
    out = []
    for p in parts:
        if not p:
            continue
        if p.startswith(":"):
            out.append(r"[^/?]+")
        else:
            out.append(re.escape(p))
    rx = "^/" + "/".join(out)
    if has_glob:
        rx += r"(?:/[^?]*)?"
    else:
        rx += r"(?:\.json)?"
    rx += r"(?:\?.*)?$"
    return re.compile(rx)


def load_routes():
    repo_root = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
    tsv = os.path.join(repo_root, "rust/docs/route-actions.tsv")
    acct_rs = os.path.join(repo_root, "rust/crates/web/src/routes/accounts.rs")

    with open(acct_rs) as f:
        src = f.read()
    body = src.split("pub fn routes() -> Router<AppState> {")[1].split("\n}\n")[0]
    registered = []
    for chunk in body.split(".route(")[1:]:
        m = re.match(r'\s*"([^"]+)"\s*,(.*)', chunk, re.S)
        if not m:
            continue
        path, rest = m.group(1), re.sub(r"//.*", "", m.group(2))
        methods = {
            meth.upper()
            for meth in ("get", "post", "put", "delete", "patch")
            if re.search(rf"\b{meth}\s*\(", rest)
        }
        norm = re.sub(r"\{[^}]+\}", ":x", path)
        registered.append((norm, methods))

    def is_ported(method, path):
        if method == "GET" and path == "/account_notifications":
            return True  # served via profile.rs
        norm = re.sub(r":[a-z_]+", ":x", path.replace("(/*full_path)", ""))
        return any(rn == norm and method in rm for rn, rm in registered)

    routes = []
    with open(tsv) as f:
        for row in csv.DictReader(f, delimiter="\t"):
            if row["group"] != "accounts":
                continue
            m = row["method"]
            p = row["path"]
            routes.append((m, path_to_regex(p), p, row["controller_action"], is_ported(m, p)))
    for m, p, act in EXTRA_PORTED:
        routes.append((m, path_to_regex(p), p, act, True))
    # Sort longer / more specific literal paths before parameterized catchalls
    routes.sort(key=lambda r: (-len(r[2].split("/")), r[2].count(":")))
    return routes


def main():
    routes = load_routes()
    rust_count = 0
    proxy_count = 0
    ported_rust = 0
    ported_proxy = 0
    unported_proxy = 0
    reasons = Counter()
    ported_reasons = Counter()
    by_route = Counter()
    pending_why = defaultdict(list)

    for raw_line in sys.stdin:
        line = ANSI_RX.sub("", raw_line)
        mm = METHOD_RX.search(line)
        pm = PATH_RX.search(line)
        if not (mm and pm):
            continue
        method = mm.group(1)
        path = pm.group(1)
        if 'fallback="' in line or 'why="' in line:
            wm = WHY_RX.search(line)
            if wm:
                pending_why[(method, path)].append(wm.group(1))
            continue
        sm = SERVED_RX.search(line)
        if not sm:
            continue
        served = sm.group(1)
        why = pending_why[(method, path)].pop(0) if pending_why[(method, path)] else None

        matched = None
        for rm, rrx, rtmpl, ract, rported in routes:
            if rm == method and rrx.match(path):
                matched = (rtmpl, ract, rported)
                break
        if not matched:
            continue
        rtmpl, ract, rported = matched
        key = f"{method} {rtmpl} ({ract})"
        if served == "rust":
            rust_count += 1
            if rported:
                ported_rust += 1
            by_route[(key, "rust")] += 1
        else:
            proxy_count += 1
            reason = why or ("unported route" if not rported else "(unrouted/unknown)")
            reasons[reason] += 1
            if rported:
                ported_proxy += 1
                ported_reasons[reason] += 1
            else:
                unported_proxy += 1
            by_route[(key, "proxy")] += 1

    total = rust_count + proxy_count
    pct = (100.0 * rust_count / total) if total else 0.0
    ptot = ported_rust + ported_proxy
    ppct = (100.0 * ported_rust / ptot) if ptot else 0.0
    print(f"All accounts routes: {rust_count} of {total} served by Rust ({pct:.1f}%), {proxy_count} proxied ({ported_proxy} ported fallback, {unported_proxy} unported)")
    print(f"Ported accounts routes: {ported_rust} of {ptot} served by Rust ({ppct:.1f}%), {ported_proxy} proxied")
    if ported_reasons:
        print("Top fallback reasons (ported routes):")
        for r, c in ported_reasons.most_common(20):
            print(f"  {c:5d}  {r}")
    if reasons:
        print("Top fallback reasons (all accounts routes):")
        for r, c in reasons.most_common(20):
            print(f"  {c:5d}  {r}")
    print("By route:")
    for (k, s), c in sorted(by_route.items(), key=lambda x: (-x[1], x[0]))[:50]:
        print(f"  {c:5d}  {s:5s}  {k}")


if __name__ == "__main__":
    main()
