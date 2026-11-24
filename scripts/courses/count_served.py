#!/usr/bin/env python3
"""Count served="rust" vs served="proxy" (and fallback reasons) for `courses`
routes from a canvas-rust-test-server log (stdin or file path)."""
import re
import sys
from collections import Counter, defaultdict

ANSI_RE = re.compile(r'\x1b\[[0-9;]*m')
SERVED_RE = re.compile(r'served="(rust|proxy)"\s+method=(\w+)\s+path="([^"]+)"\s+status=(\d+)')
FALLBACK_RE = re.compile(r'fallback="([^"]+)"\s+method=(\w+)\s+path="([^"]+)"')
ERROR_RE = re.compile(r'\bERROR\b')

def classify(method, path):
    p = path.split("?", 1)[0].rstrip("/") or "/"
    # Exclude routes owned by other groups under /courses/:id/*
    if re.match(r"^/api/v1/courses/[^/]+/(activity_stream/summary|enrollments|sections|assignments|modules|discussion_topics|announcements|quizzes|files|folders|pages|calendar_events|groups|group_categories|rubrics|outcome|grading_standards|custom_gradebook_columns|gradebook_history|analytics|blueprints|content_migrations|content_exports|external_tools|lti_apps|features|blackout_dates|course_pacing|smartsearch|polls|usage_rights|late_policy|live_assessments|submission)", p):
        return None
    if re.match(r"^/api/v1/courses/[^/]+/tabs/[^/]+$", p):
        return f"{method} /api/v1/courses/:id/tabs/:tab"
    if re.match(r"^/api/v1/courses/[^/]+/tabs$", p):
        return f"{method} /api/v1/courses/:id/tabs"
    if re.match(r"^/api/v1/(accounts|groups|users)/[^/]+/tabs(/[^/]+)?$", p):
        return f"{method} /api/v1/:ctx/:id/tabs"
    if re.match(r"^/api/v1/courses/[^/]+/settings$", p):
        return f"{method} /api/v1/courses/:id/settings"
    if re.match(r"^/api/v1/courses/[^/]+/users/[^/]+/progress$", p):
        return f"{method} /api/v1/courses/:id/users/:uid/progress"
    if re.match(r"^/api/v1/courses/[^/]+/users/[^/]+$", p):
        return f"{method} /api/v1/courses/:id/users/:uid"
    if re.match(r"^/api/v1/courses/[^/]+/(users|search_users)$", p):
        return f"{method} /api/v1/courses/:id/users"
    if re.match(r"^/api/v1/courses/[^/]+/(students|recent_students|student_view_student|content_share_users|link_validation|activity_stream|todo|effective_due_dates|bulk_user_progress|permissions|preview_html|reset_content|ping)$", p):
        tail = p.rsplit("/", 1)[1]
        return f"{method} /api/v1/courses/:id/{tail}"
    if re.match(r"^/api/v1/courses/[^/]+/convert_tag_overrides(/status)?$", p):
        return f"{method} /api/v1/courses/:id/convert_tag_overrides"
    if re.match(r"^/api/v1/courses/[^/]+/syllabus/accessibility/(scan|queue_scan)$", p):
        tail = p.rsplit("/", 1)[1]
        return f"{method} /api/v1/courses/:id/syllabus/accessibility/{tail}"
    if re.match(r"^/api/v1/courses/[^/]+/restore/[^/]+$", p):
        return f"{method} /api/v1/courses/:id/restore/:vid"
    if re.match(r"^/api/v1/courses/[^/]+$", p):
        return f"{method} /api/v1/courses/:id"
    if p == "/api/v1/courses":
        return f"{method} /api/v1/courses"
    if re.match(r"^/api/v1/users/[^/]+/courses$", p):
        return f"{method} /api/v1/users/:id/courses"
    if re.match(r"^/api/v1/accounts/[^/]+/courses/[^/]+$", p):
        return f"{method} /api/v1/accounts/:id/courses/:cid"
    if re.match(r"^/api/v1/accounts/[^/]+/courses$", p):
        return f"{method} /api/v1/accounts/:id/courses"
    if re.match(r"^/courses/[^/]+/(ping|users|users/prior|user_services|students|statistics|link_validator|settings|syllabus|details|confirm_action|copy|copy_course|undelete|conclude|unconclude|update_nav|enroll_users|student_view|test_student|enrollment_invitation)(/[^/]+)?$", p):
        parts = p.split("/")
        tail = parts[3] if len(parts) > 3 else ""
        return f"{method} /courses/:id/{tail}"
    if re.match(r"^/courses/[^/]+/(unenroll|conclude_user|unconclude_user)/[^/]+$", p):
        tail = p.split("/")[3]
        return f"{method} /courses/:id/{tail}/:eid"
    if re.match(r"^/groups/[^/]+/(users|user_services)$", p):
        tail = p.rsplit("/", 1)[1]
        return f"{method} /groups/:id/{tail}"
    if re.match(r"^/courses/[^/]+$", p):
        return f"{method} /courses/:id"
    if p == "/courses":
        return f"{method} /courses"
    return None

lines = open(sys.argv[1]).read().splitlines() if len(sys.argv) > 1 else sys.stdin.read().splitlines()

by_route = defaultdict(lambda: [0, 0])  # [rust, proxy]
reasons = Counter()
total_rust = total_proxy = errors = 0

for raw_line in lines:
    line = ANSI_RE.sub('', raw_line)
    if ERROR_RE.search(line):
        errors += 1
    m = FALLBACK_RE.search(line)
    if m:
        reason, method, path = m.groups()
        key = classify(method, path)
        if key:
            reasons[f"{key}: {reason}"] += 1
        continue
    m = SERVED_RE.search(line)
    if m:
        who, method, path, _status = m.groups()
        key = classify(method, path)
        if not key:
            continue
        if who == "rust":
            by_route[key][0] += 1
            total_rust += 1
        else:
            by_route[key][1] += 1
            total_proxy += 1

total = total_rust + total_proxy
pct = (100.0 * total_rust / total) if total else 0.0
print(f"Total courses requests: {total_rust}/{total} served by Rust ({pct:.1f}%), {total_proxy} proxied, {errors} ERROR lines")
print("\nBy route:")
for k, (r, p) in sorted(by_route.items(), key=lambda kv: -(kv[1][0] + kv[1][1])):
    t = r + p
    print(f"  {r:4d}/{t:<4d} ({100.0*r/t:5.1f}%)  {k}")
if reasons:
    print("\nTop fallback reasons:")
    for r, n in reasons.most_common(20):
        print(f"  {n:4d}  {r}")
