#!/usr/bin/env python3
"""Gate 1: discussion topic pages for a missing or deleted topic, and API page numbers below 1."""
import json, sys
from lib import run
rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
c, g = s["c"], s["g"]
cases = []
for ctx, live, gone in ((f"/courses/{c}", s["live"], s["gone"]), (f"/groups/{g}", s["gt"], s["gd"])):
    missing = live + 100000
    for suffix in ("", "/edit", "/insights"):
        for who in ("t", "s", "o"):
            cases.append((f"{who} {ctx} missing{suffix}", "GET", f"{ctx}/discussion_topics/{missing}{suffix}", s[who]))
        cases.append((f"anon {ctx} missing{suffix}", "GET", f"{ctx}/discussion_topics/{missing}{suffix}", None))
        for who in ("t", "s"):
            cases.append((f"{who} {ctx} deleted{suffix}", "GET", f"{ctx}/discussion_topics/{gone}{suffix}", s[who]))
    cases.append((f"t {ctx} missing xhr", "GET", f"{ctx}/discussion_topics/{missing}", s["t"], {"headers": {"X-Requested-With": "XMLHttpRequest"}}))
    cases.append((f"t {ctx} missing referer", "GET", f"{ctx}/discussion_topics/{missing}", s["t"], {"headers": {"Referer": "http://www.example.com/x"}}))
api = [f"/api/v1/courses/{c}/discussion_topics", f"/api/v1/courses/{c}/discussion_topics/{s['live']}/entries",
       f"/api/v1/courses/{c}/discussion_topics/{s['live']}/entries/{s['e']}/replies",
       f"/api/v1/courses/{c}/discussion_topics/{s['live']}/entry_list?ids[]={s['e']}",
       f"/api/v1/announcements?context_codes[]=course_{c}", f"/api/v1/courses/{c}/external_feeds",
       f"/api/v1/groups/{g}/discussion_topics"]
for p in api:
    sep = "&" if "?" in p else "?"
    for page in ("0", "-3", "abc", "1", "2", "99999999999999999999"):
        for who in ("t", "s"):
            cases.append((f"{who} {p} page={page}", "GET", f"{p}{sep}page={page}&per_page=1", s[who], {"accept": "application/json"}))
    cases.append((f"o {p} page=0", "GET", f"{p}{sep}page=0", s["o"], {"accept": "application/json"}))
run(rails, rust, cases)
print("IDS a 0"); print("IDS b 0")
