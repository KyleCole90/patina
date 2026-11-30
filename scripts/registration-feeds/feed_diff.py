#!/usr/bin/env python3
"""Wave 14 gate 1: GET /feeds/announcements/:feed_code.atom (announcements#public_feed)."""
import json, re, sys, urllib.error, urllib.request
base, S = sys.argv[1], json.load(open(sys.argv[2]))
def norm(s):
    for k, v in S.items():
        if isinstance(v, str): s = s.replace(v, k.upper())
    # fresh setup per side: times and topic ids differ
    s = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d([+-]\d\d:\d\d|Z)", "TIME", s)
    s = re.sub(r"discussion_topic(s/|_)\d+", r"discussion_topic\1X", s)
    s = re.sub(r"tag:([^,]*),\d{4}-\d\d-\d\d:", r"tag:\1,DATE:", s)
    return re.sub(r"(?<![0-9a-zA-Z])\d{4,}(?![0-9a-zA-Z])", "N", s)
def go(path, who=None):
    h = {"Host": "127.0.0.1:3000", "X-Canvas-Test-Reset": "1"}
    if who: h["X-Canvas-Test-Pseudonym"] = str(S[who])
    try: r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h), timeout=60)
    except urllib.error.HTTPError as e: r = e
    return [r.status, r.headers.get("Content-Type"), norm(r.read().decode())]
out = [[k, go(p)] for k, p in [
    ("teacher atom", f"/feeds/announcements/enrollment_{S['e']}.atom"),
    ("student atom", f"/feeds/announcements/enrollment_{S['se']}.atom"),
    ("unpublished", f"/feeds/announcements/enrollment_{S['ue']}.atom"),
    ("bogus", "/feeds/announcements/enrollment_nope.atom"),
    ("deleted enrollment", f"/feeds/announcements/enrollment_{S['ge']}.atom"),
    ("observer", f"/feeds/announcements/enrollment_{S['oe']}.atom"),
]] + [["student atom, teacher logged in", go(f"/feeds/announcements/enrollment_{S['se']}.atom", "tp")]]
print(json.dumps(out))
