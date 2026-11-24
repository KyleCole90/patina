#!/usr/bin/env python3
"""Parse Rust proxy logs from slot 2 to rank GraphQL operations by requests
and generate rust/docs/groups/graphql-ops.tsv.

Usage:
  parse_ops.py <rust-server.log> [--since <ISO-UTC>] [--out rust/docs/groups/graphql-ops.tsv]
"""
import argparse
import re
from collections import Counter, defaultdict

ANSI_RE = re.compile(r"\x1b\[[0-9;]*m")
LOG_RE = re.compile(
    r'^(?P<ts>\S+Z)\s.*?(?P<kind>served="(?P<served>rust|proxy)")\s+'
    r'method=(?P<method>\S+)\s+path="(?P<path>[^"]*)"'
    r'(?:\s+status=(?P<status>\d+))?'
    r'(?:\s+example="(?P<example>[^"]*)")?'
    r'(?:\s+operationName="(?P<op>[^"]*)")?'
)

# Owning route group by primary GraphQL type / domain
GROUP_RULES = [
    # modules
    (r"Module|modules|ReorderModuleItems|SetModuleItemCompletion", "modules"),
    # discussions
    (r"Discussion|discussion|Announcement|PreferredLanguage|SplitScreen|Splitscreen", "discussions"),
    # speedgrader
    (r"SpeedGrader|CommentBank|ProvisionalGrade|UpdateUserGrade|SubmissionComment|StudentSubmissionComment", "speedgrader"),
    # gradebook
    (r"Gradebook|PostPolicy|PostAssignmentGrades|HideAssignmentGrades|OverrideScore|OverrideStatus|GradingStatus|GradeStatus", "gradebook"),
    # inbox / conversations
    (r"Conversation|Inbox|AddressBook|Recipients|Recipient", "inbox"),
    # outcomes-rubrics
    (r"Outcome|Rubric|FriendlyDescription|Proficiency|CalculationMethod", "outcomes-rubrics"),
    # assignments
    (r"Assignment|AllocationRule|PeerReview", "assignments"),
    # submissions
    (r"Submission|AutoGrade|Sticker|StudentEnteredScore", "submissions"),
    # dashboard / widget_dashboard
    (r"Widget|Dashboard|LearnerDashboard|AccountNotification|EnrollmentInvitation|CourseWork", "dashboard"),
    # files
    (r"Folder|File|MediaObject|UsageRight", "files"),
    # groups-collab
    (r"Group|group", "groups-collab"),
    # pages
    (r"Page|Wiki|BlockContent", "pages"),
    # quizzes
    (r"Quiz", "quizzes"),
    # lti
    (r"ExternalTool|Lti|Placement", "lti"),
    # enrollments
    (r"Enrollment|Section|Term|CoursePeople|Selective_Release|Instructor", "enrollments"),
    # courses
    (r"Course|course", "courses"),
    # users
    (r"User|NotificationPreferences|Profile|StudentContextCard", "users"),
    # accounts
    (r"Account|InternalSetting|InstitutionalTag", "accounts"),
    # audit
    (r"Audit|MutationLog", "audit"),
]


def classify_group(op: str) -> str:
    for pat, group in GROUP_RULES:
        if re.search(pat, op):
            return group
    return "graphql"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("log", help="Path to canvas-rust-test-server log file")
    ap.add_argument("--since", default="", help="Only count log lines with ts >= since")
    ap.add_argument("--out", default="", help="Write TSV output to this path")
    ap.add_argument("--ported", default="", help="Comma-separated list of ported operation names")
    ap.add_argument("--partial", default="", help="Comma-separated list of partially-ported operation names")
    args = ap.parse_args()

    ported_set = {s.strip() for s in args.ported.split(",") if s.strip()}
    partial_set = {s.strip() for s in args.partial.split(",") if s.strip()}

    op_counts = Counter()
    op_rust = Counter()
    op_proxy = Counter()
    op_specs = defaultdict(set)
    total = 0

    with open(args.log, errors="replace") as f:
        for raw in f:
            line = ANSI_RE.sub("", raw).strip()
            m = LOG_RE.match(line)
            if not m:
                continue
            if args.since and m.group("ts") < args.since:
                continue
            if m.group("path") not in ("/api/graphql", "/api/graphql.json"):
                continue
            op = m.group("op") or "<unknown>"
            served = m.group("served")
            ex = m.group("example") or ""
            spec_file = ex.split("[")[0] if ex else ""

            total += 1
            op_counts[op] += 1
            if served == "rust":
                op_rust[op] += 1
            else:
                op_proxy[op] += 1
            if spec_file:
                op_specs[op].add(spec_file)

    rows = []
    for op, count in op_counts.most_common():
        specs = sorted(op_specs[op])
        group = classify_group(op)
        if op in partial_set:
            status = "partial"
        elif op in ported_set:
            status = "ported"
        elif op_rust[op] > 0 and op_proxy[op] == 0:
            status = "ported"
        elif op_rust[op] > 0:
            status = "partial"
        else:
            status = "proxy"
        rows.append((op, count, len(specs), ",".join(specs), group, status, op_rust[op], op_proxy[op]))

    print(f"Total /api/graphql requests: {total} ({sum(op_rust.values())} rust, {sum(op_proxy.values())} proxy), unique ops: {len(rows)}")
    for op, count, nspec, _specs, group, status, nr, np in rows[:40]:
        print(f"  {count:5d} (rust={nr:4d} proxy={np:4d})  specs={nspec:2d}  [{group:16s}]  {status:7s}  {op}")

    if args.out:
        with open(args.out, "w") as out:
            out.write("operation\trequests\tspec_files\towning_group\tstatus\n")
            for op, count, nspec, specs, group, status, _nr, _np in rows:
                out.write(f"{op}\t{count}\t{nspec} ({specs})\t{group}\t{status}\n")
        print(f"Wrote {len(rows)} rows to {args.out}")


if __name__ == "__main__":
    main()
