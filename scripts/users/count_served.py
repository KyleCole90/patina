#!/usr/bin/env python3
"""Parse Rust server logs and report served='rust' vs fallbacks for `users` routes."""
import re, sys
from collections import Counter

USERS_RX = re.compile(
    r'path="(?:'
    r'/api/v1/users/(?:mobile_sessions|self/pandata_events_token|'
    r'[^/]+(?:"|\?|/(?:colors|settings|text_editor_preference|files_ui_version_preference|'
    r'new_user_tutorial_statuses|sessions|profile|avatars|custom_data|page_views|'
    r'observees|observers|observer_alerts|observer_alert_thresholds|observer_pairing_codes|'
    r'communication_channels/[^/]+/(?:notification_preference|[^/]+/notification_preference)|'
    r'merge_into|split)))'
    r'|/api/v1/accounts/[^/]+/(?:users|self_registration)(?:"|\?)'
    r'|/api/v1/comm_messages(?:"|\?)'
    r'|/images/users/'
    r'|/services(?:"|\?)'
    r'|/grades(?:"|\?)'
    r'|/grades_for_student(?:"|\?)'
    r'|/profile(?:"|\?|/(?:settings|communication|content_shares)(?:"|\?))'
    r'|/about/'
    r'|/register(?:_from_website)?(?:"|\?)'
    r'|/users(?:"|\?|/[^/]+(?:"|\?|/(?:manageable_courses|user_for_merge|messages|masquerade|admin_merge|teacher_activity|media_download)))'
    r'|/(?:courses|accounts)/[^/]+/(?:user_lists|invite_users)(?:"|\?)'
    r')'
)
SERVED_RX = re.compile(r'served="(rust|proxy)"')
METHOD_RX = re.compile(r'method=([A-Z]+)')
PATH_RX = re.compile(r'path="([^"]+)"')
STATUS_RX = re.compile(r'status=(\d+)')
WHY_RX = re.compile(r'(?:why|fallback|reason)="([^"]+)"')
ANSI_RX = re.compile(r'\x1b\[[0-9;]*m')

rust_count = 0
proxy_count = 0
errors = 0
reasons = Counter()
by_path = Counter()

last_why = None
for raw_line in sys.stdin:
    line = ANSI_RX.sub('', raw_line)
    if 'why="' in line or 'fallback="' in line or 'reason="' in line:
        m = WHY_RX.search(line)
        if m:
            last_why = m.group(1)
    if 'served="' in line:
        sm = SERVED_RX.search(line)
        pm = PATH_RX.search(line)
        mm = METHOD_RX.search(line)
        stm = STATUS_RX.search(line)
        if not (sm and pm):
            last_why = None
            continue
        if USERS_RX.search(line):
            served = sm.group(1)
            status = int(stm.group(1)) if stm else 0
            if status >= 500:
                errors += 1
            norm_path = re.sub(r'/\d+(?=/|$|\.)', '/:id', pm.group(1))
            norm_path = re.sub(r'/course_\d+', '/course_:id', norm_path)
            norm_path = re.sub(r'/images/users/[^/?]+', '/images/users/:key', norm_path)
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
print(f"Users requests: {rust_count} of {total} served by Rust ({pct:.1f}%), {proxy_count} proxied, {errors} 5xx")
if reasons:
    print("Top fallback reasons:")
    for r, c in reasons.most_common(25):
        print(f"  {c:5d}  {r}")
print("By endpoint:")
for (k, s), c in sorted(by_path.items(), key=lambda x: (-x[1], x[0])):
    print(f"  {c:5d}  {s:5s}  {k}")
