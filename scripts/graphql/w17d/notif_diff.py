#!/usr/bin/env python3
"""graphql-d gate 1: notification preferences errors and required variables.
Each side has its own identical user; ids are normalized."""
import json, sys, os
sys.path.insert(0, os.path.dirname(__file__))
from lib import Run, doc
rails, rust, S = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
GET = doc("get_account_notification_preferences.graphql")
UPD = doc("update_account_notification_preferences.graphql")
acct = str(S["account_id"])
R = Run(rails, rust)

def subs(side):
    s = S[side]
    return [(f'"{s["uid"]}"', '"<uid>"'), (f'"{s["email"]}"', '"<email>"'), (f"_{side}@example.com", "_SIDE@example.com")]

def case(name, op, q, mk, pid=None):
    va, vb = mk(S["rails"]), mk(S["rust"])
    pa = S["rails"]["pid"] if pid is None else pid
    pb = S["rust"]["pid"] if pid is None else pid
    R.pair(name, (pa, op, q, va), (pb, op, q, vb), subs("rails"), subs("rust"))

G, U = "GetAccountNotificationPreferences", "UpdateAccountNotificationPreferences"
case("get no userId", G, GET, lambda s: {"accountId": acct})
case("get no accountId", G, GET, lambda s: {"userId": str(s["uid"])})
case("get nothing", G, GET, lambda s: {})
case("get null userId", G, GET, lambda s: {"accountId": acct, "userId": None})
case("get logged out", G, GET, lambda s: {"accountId": acct, "userId": str(s["uid"])}, pid="")
case("update no accountId", U, UPD, lambda s: {"sendScoresInEmails": True})
case("update partial trio", U, UPD, lambda s: {"accountId": acct, "channelId": str(s["email"]), "sendScoresInEmails": True})
case("update partial trio 2", U, UPD, lambda s: {"accountId": acct, "category": "Grading", "frequency": "daily"})
case("update missing account", U, UPD, lambda s: {"accountId": "999999999", "sendScoresInEmails": True})
case("update other channel", U, UPD, lambda s: {"accountId": acct, "channelId": str(S["other_cc"]), "category": "Grading", "frequency": "never", "sendScoresInEmails": True})
case("update missing channel", U, UPD, lambda s: {"accountId": acct, "channelId": "999999999", "category": "Grading", "frequency": "never", "sendObservedNamesInNotifications": True})
case("update logged out", U, UPD, lambda s: {"accountId": acct, "sendScoresInEmails": False}, pid="")
case("get after", G, GET, lambda s: {"accountId": acct, "userId": str(s["uid"])})
R.done()
