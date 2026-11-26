#!/usr/bin/env python3
"""Gate 1 HTTP parity for wave 7 graphql ops. Writes run on twin users."""
import json
import os
import urllib.error
import urllib.request

SPLIT_APOLLO = """
  mutation UpdateUserDiscussionsSplitscreenView($discussionsSplitscreenView: Boolean!) {
    __typename
    updateUserDiscussionsSplitscreenView(
      input: {discussionsSplitscreenView: $discussionsSplitscreenView}
    ) {
      user {
        discussionsSplitscreenView
        __typename
      }
      __typename
    }
  }
"""
TP_PLAIN = """
  mutation UpdateDiscussionTopicParticipant(
    $discussionTopicId: ID!
    $sortOrder: DiscussionSortOrderType
    $expanded: Boolean
    $summaryEnabled: Boolean
    $preferredLanguage: PreferredLanguageType
  ) {
    updateDiscussionTopicParticipant(
      input: {discussionTopicId: $discussionTopicId, sortOrder: $sortOrder, expanded: $expanded, summaryEnabled: $summaryEnabled, preferredLanguage: $preferredLanguage}
    ) {
      discussionTopic {
        id
        participant {
          id
          sortOrder
          expanded
          summaryEnabled
          preferredLanguage
        }
      }
    }
  }
"""
TP_APOLLO = TP_PLAIN.replace("preferredLanguage\n        }", "preferredLanguage\n          __typename\n        }\n        __typename").replace(
    "      }\n    }\n  }\n", "      }\n      __typename\n    }\n  }\n")
SPLIT_PLAIN = SPLIT_APOLLO.replace("        __typename\n", "").replace("      __typename\n", "")


def post(base, pseudonym, op, query, variables, served=None):
    body = json.dumps({"operationName": op, "query": query, "variables": variables}).encode()
    h = {"Host": "www.example.com", "Content-Type": "application/json",
         "Accept": "application/json", "X-Canvas-Test-Forgery": "0", "X-Canvas-Test-Reset": "1"}
    if pseudonym is not None:
        h["X-Canvas-Test-Pseudonym"] = str(pseudonym)
    req = urllib.request.Request(f"{base}/api/graphql", data=body, headers=h, method="POST")
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
            return r.status, r.headers.get("content-type"), r.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.headers.get("content-type"), e.read().decode()


def main():
    rails, rust = os.environ["RAILS_URL"], os.environ["RUST_URL"]
    fx = json.loads(os.environ["FIXTURES_JSON"])
    passed = total = 0

    def twin(label, key, op, q, v):
        nonlocal passed, total
        total += 1
        a = post(rails, fx[f"{key}_r"]["pseudonym_id"], op, q, v)
        b = post(rust, fx[f"{key}_u"]["pseudonym_id"], op, q, v)
        ok = a == b
        passed += ok
        print(f"{'PASS' if ok else 'FAIL'}  {label}" + ("" if ok else f"\n  rails={a}\n  rust ={b}"))

    for key in ("fresh", "prefs"):
        twin(f"splitscreen {key} apollo false", key, "UpdateUserDiscussionsSplitscreenView", SPLIT_APOLLO, {"discussionsSplitscreenView": False})
        twin(f"splitscreen {key} plain true", key, "UpdateUserDiscussionsSplitscreenView", SPLIT_PLAIN, {"discussionsSplitscreenView": True})
        twin(f"splitscreen {key} apollo true again", key, "UpdateUserDiscussionsSplitscreenView", SPLIT_APOLLO, {"discussionsSplitscreenView": True})
    total += 1
    a = post(rails, None, "UpdateUserDiscussionsSplitscreenView", SPLIT_APOLLO, {"discussionsSplitscreenView": True})
    b = post(rust, None, "UpdateUserDiscussionsSplitscreenView", SPLIT_APOLLO, {"discussionsSplitscreenView": True})
    passed += a == b
    print(f"{'PASS' if a == b else 'FAIL'}  splitscreen unauthenticated" + ("" if a == b else f"\n  {a}\n  {b}"))

    def topic(label, role, key, q, v):
        nonlocal passed, total
        total += 1
        pid = fx[role]["pseudonym_id"]
        a = post(rails, pid, "UpdateDiscussionTopicParticipant", q, dict(v, discussionTopicId=str(fx[f"{key}_r"])))
        b = post(rust, pid, "UpdateDiscussionTopicParticipant", q, dict(v, discussionTopicId=str(fx[f"{key}_u"])))
        # ids differ between twins; compare with the twin's ids masked
        import base64, re
        def mask(r):
            body = r[2]
            for m in set(re.findall(r'"id":"([A-Za-z0-9=+/]+)"', body)):
                body = body.replace(m, "ID")
            return (r[0], r[1], body)
        ok = mask(a) == mask(b) and len(a[2]) > 0
        passed += ok
        print(f"{'PASS' if ok else 'FAIL'}  {label}" + ("" if ok else f"\n  rails={a}\n  rust ={b}"))

    for role in ("teacher", "student"):
        topic(f"tp {role} asc apollo", role, "topic", TP_APOLLO, {"sortOrder": "asc"})
        topic(f"tp {role} expanded plain", role, "topic", TP_PLAIN, {"expanded": True})
        topic(f"tp {role} expanded null + lang", role, "topic", TP_APOLLO, {"expanded": None, "preferredLanguage": "FR"})
        topic(f"tp {role} summary + desc", role, "topic", TP_APOLLO, {"summaryEnabled": True, "sortOrder": "desc"})
        topic(f"tp {role} no-op", role, "topic", TP_APOLLO, {})
        topic(f"tp {role} locked", role, "locked", TP_APOLLO, {"sortOrder": "desc", "expanded": False})
        topic(f"tp {role} no participant (fallback)", role, "nopart", TP_APOLLO, {"sortOrder": "asc"})
    topic("tp outsider refused (fallback)", "outsider", "topic", TP_APOLLO, {"sortOrder": "asc"})
    print(f"{passed}/{total} identical")


main()
