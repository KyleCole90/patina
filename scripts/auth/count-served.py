#!/usr/bin/env python3
"""Parse Rust server logs and report served='rust' vs fallbacks for `auth` routes."""
import re, sys
from collections import Counter

AUTH_RX = re.compile(
    r'path="(?:'
    r'/api/v1/users/[^/]+/(?:user_generated_tokens|tokens(?:/[^/?"]+)?|communication_channels(?:/[^/?"]+(?:/[^/?"]+)?)?|logins(?:/[^/?"]+)?)'
    r'|/api/v1/users/reset_password'
    r'|/api/v1/accounts/[^/]+/(?:logins(?:/[^/?"]+)?|authentication_providers(?:/[^/?"]+(?:/restore)?)?|sso_settings)'
    r'|/accounts/[^/]+/(?:authentication_providers(?:/[^/?"]+(?:/(?:debugging|refresh_saml_metadata))?)?|sso_settings)'
    r'|/login(?:/[^?"]*)?'
    r'|/logout(?:\?|")'
    r'|/forgot_password'
    r'|/register(?:/[^?"]*)?'
    r'|/enroll/[^?"]+'
    r'|/confirmations/[^?"]+'
    r'|/communication_channels(?:/[^?"]*)?'
    r'|/users/[^/]+/pseudonyms'
    r')(?:[?"]|$)'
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
        if AUTH_RX.search(line):
            served = sm.group(1)
            norm_path = re.sub(r'/\d+', '/:id', pm.group(1).split('?', 1)[0])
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
print(f"Auth requests: {rust_count} of {total} served by Rust ({pct:.1f}%), {proxy_count} proxied")
if reasons:
    print("Top fallback reasons:")
    for r, c in reasons.most_common(20):
        print(f"  {c:5d}  {r}")
print("By endpoint:")
for (k, s), c in sorted(by_path.items(), key=lambda x: (-x[1], x[0])):
    print(f"  {c:5d}  {s:5s}  {k}")
