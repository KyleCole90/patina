#!/usr/bin/env python3
"""Parse Rust server logs and report served='rust' vs fallbacks for `accounts` routes."""
import re, sys
from collections import Counter

ACCT_RX = re.compile(
    r'path="(?:/api/v1/(?:accounts(?:/[^/]+/(?:courses|settings|permissions|sub_accounts|admins|roles|account_notifications|users/[^/]+/account_notifications|csp_settings|reports|shared_brand_configs)|/[^/?]+(?:\.json)?|(?:\.json)?)?|horizon_accounts|manageable_accounts|course_accounts|manually_created_courses_account|acceptable_use_policy|settings/environment|permissions/(?:groups|[^/]+/[^/]+/help)|courses/[^/]+/csp_settings|shared_brand_configs/|services/kaltura)|/accounts/[^/]+/(?:sub_accounts|account_users|admin_tools|calendar_settings|settings|permissions|users|brand_configs|alerts))'
)
SERVED_RX = re.compile(r'served="(rust|proxy)"')
METHOD_RX = re.compile(r'method=([A-Z]+)')
PATH_RX = re.compile(r'path="([^"]+)"')
WHY_RX = re.compile(r'(?:why|fallback)="([^"]+)"')
ANSI_RX = re.compile(r'\x1b\[[0-9;]*m')

rust_count = 0
proxy_count = 0
reasons = Counter()
by_path = Counter()

last_why = None
for raw_line in sys.stdin:
    line = ANSI_RX.sub('', raw_line)
    if 'why="' in line or 'fallback="' in line:
        m = WHY_RX.search(line)
        if m:
            last_why = m.group(1)
    if 'served="' in line:
        sm = SERVED_RX.search(line)
        pm = PATH_RX.search(line)
        mm = METHOD_RX.search(line)
        if not (sm and pm):
            last_why = None
            continue
        if ACCT_RX.search(line):
            served = sm.group(1)
            norm_path = re.sub(r'/\d+', '/:id', pm.group(1))
            key = f"{mm.group(1) if mm else '?'} {norm_path}"
            if served == "rust":
                rust_count += 1
                by_path[(key, "rust")] += 1
            else:
                proxy_count += 1
                reasons[last_why or "(unrouted/unknown)"] += 1
                by_path[(key, "proxy")] += 1
        last_why = None

total = rust_count + proxy_count
pct = (100.0 * rust_count / total) if total else 0.0
print(f"Accounts requests: {rust_count} of {total} served by Rust ({pct:.1f}%), {proxy_count} proxied")
if reasons:
    print("Top fallback reasons:")
    for r, c in reasons.most_common(20):
        print(f"  {c:5d}  {r}")
print("By endpoint:")
for (k, s), c in sorted(by_path.items(), key=lambda x: (-x[1], x[0]))[:40]:
    print(f"  {c:5d}  {s:5s}  {k}")
