#!/usr/bin/env python3
"""Gate 1 for Get/UpdateAccountNotificationPreferences. Each side gets its own
identical user (the query writes default policies); ids are normalized."""
import json, re, sys, subprocess, urllib.request
RAILS, RUST, S = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/"), json.load(open(sys.argv[3]))
DOCS = "/tmp/w16docs/"
GET = open(DOCS + "get_account_notification_preferences.graphql").read()
UPD = open(DOCS + "update_account_notification_preferences.graphql").read()

def post(base, pid, op, doc, variables):
    body = json.dumps({"operationName": op, "query": doc, "variables": variables}).encode()
    req = urllib.request.Request(base + "/api/graphql", data=body, method="POST", headers={
        "Host": "www.example.com", "Content-Type": "application/json", "Accept": "application/json",
        "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0", "X-Canvas-Test-Pseudonym": str(pid)})
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("x-canvas-served-by", ""), r.read().decode()

def norm(text, side):
    s = S[side]
    for k in ("duid", "uid", "email", "push"):
        text = re.sub(r'"%d"' % s[k], '"<%s>"' % k, text)
    text = text.replace("_%s@" % side, "_SIDE@").replace("_d_%s@" % side, "_d_SIDE@").replace("push_%s" % side, "push_SIDE")
    return re.sub(r'"error_report_id":\s*"?\d+"?', '"error_report_id":"X"', text)

cases = []
def case(name, op, doc, mk):
    cases.append((name, op, doc, mk))
acct = str(S["account_id"])
for i in range(3):
    case(f"get #{i+1}", "GetAccountNotificationPreferences", GET, lambda s: {"accountId": acct, "userId": str(s["uid"])})
case("get other user", "GetAccountNotificationPreferences", GET, lambda s: {"accountId": acct, "userId": str(S["rust" if s is S["rails"] else "rails"]["uid"])})
case("get missing account", "GetAccountNotificationPreferences", GET, lambda s: {"accountId": "999999999", "userId": str(s["uid"])})
case("update send scores", "UpdateAccountNotificationPreferences", UPD, lambda s: {"accountId": acct, "sendScoresInEmails": True})
case("update policy", "UpdateAccountNotificationPreferences", UPD, lambda s: {"accountId": acct, "channelId": str(s["email"]), "category": "Submission_Comment", "frequency": "immediately"})
case("update policy again", "UpdateAccountNotificationPreferences", UPD, lambda s: {"accountId": acct, "channelId": str(s["email"]), "category": "Submission_Comment", "frequency": "immediately"})
case("update other channel", "UpdateAccountNotificationPreferences", UPD, lambda s: {"accountId": acct, "channelId": str(S["rust" if s is S["rails"] else "rails"]["email"]), "category": "Grading", "frequency": "never"})
case("update observed names", "UpdateAccountNotificationPreferences", UPD, lambda s: {"accountId": acct, "sendObservedNamesInNotifications": True})
for i in range(2):
    case(f"get after #{i+1}", "GetAccountNotificationPreferences", GET, lambda s: {"accountId": acct, "userId": str(s["uid"])})
case("get dangling notification", "GetAccountNotificationPreferences", GET, lambda s: {"accountId": acct, "userId": str(s["duid"]), "_pid": s["dpid"]})
ok = 0
for name, op, doc, mk in cases:
    va, vb = mk(S["rails"]), mk(S["rust"])
    pa, pb = va.pop("_pid", S["rails"]["pid"]), vb.pop("_pid", S["rust"]["pid"])
    a = post(RAILS, pa, op, doc, va)
    b = post(RUST, pb, op, doc, vb)
    na, nb = norm(a[2], "rails"), norm(b[2], "rust")
    try:
        same = a[0] == b[0] and json.loads(na) == json.loads(nb)
    except ValueError:
        same = a[0] == b[0] and na == nb
    ok += same
    print(("SAME " if same else "DIFF ") + f"{name}: {a[0]}/{b[0]} rust-side={b[1] or '?'} bytes={len(a[2])}/{len(b[2])}")
    if not same or "-v" in sys.argv:
        print("  rails:", na[:1500]); print("  rust: ", nb[:1500])
print(f"{ok}/{len(cases)} identical")
