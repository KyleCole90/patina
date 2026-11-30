#!/usr/bin/env python3
"""Gate 1 for announcement notifications through GraphQL Create/UpdateDiscussionTopic,
with the variables the edit UI sends."""
import json, os, re, sys, urllib.request, urllib.error
rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
here = os.path.dirname(os.path.abspath(__file__))
CREATE = open(os.path.join(here, "doc_create_topic_apollo.graphql")).read()
UPDATE = open(os.path.join(here, "doc_update_topic_apollo.graphql")).read()
COMMON = {"podcastEnabled": False, "discussionType": "threaded", "podcastHasStudentPosts": False, "published": True,
          "delayedPostAt": None, "lockAt": None, "assignment": None, "checkpoints": [], "groupCategoryId": None,
          "specificSections": "all", "requireInitialPost": False, "todoDate": None, "allowRating": False,
          "onlyGradersCanRate": False, "expandedLocked": False, "sortOrderLocked": False}
def gql(base, side, op, doc, v):
    d = s["sides"][side]
    v = json.loads(json.dumps(v).replace("ANN", str(d["ann"])).replace("COURSE", str(d["course"])))
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Now": s["now"],
         "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(d["pid"]), "X-Canvas-Test-Forgery": "0", "Content-Type": "application/json"}
    body = json.dumps({"operationName": op, "variables": v, "query": doc}).encode()
    r = urllib.request.Request(base + "/api/graphql", data=body, headers=h, method="POST")
    try: resp = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e: resp = e
    return resp.status, resp.read().decode()
def norm(side, body):
    d = s["sides"][side]
    for k in ("ann", "course"):
        body = re.sub(rf"(?<!\d){d[k]}(?!\d)", k.upper(), body)
    body = re.sub(r'"(_id|id)":"[^"]*"', r'"\1":"0"', body)
    body = re.sub(r'"(postedAt|createdAt|updatedAt|lastReplyAt)":"[^"]*"', r'"\1":"T"', body)
    return re.sub(r"Course [ab]", "C", body)
create = dict(COMMON, title="Announcement", message="<p>this is an announcement</p>", isAnnouncement=True, locked=True,
              expanded=True, sortOrder="asc", contextId="COURSE", contextType="Course", isAnonymousAuthor=False, anonymousState="off")
cases = [("create announcement (locked)", "CreateDiscussionTopic", CREATE, create),
         ("create announcement (unlocked)", "CreateDiscussionTopic", CREATE, dict(create, locked=False, message="<p>one</p><p>two</p>")),
         ("create rich announcement", "CreateDiscussionTopic", CREATE, dict(create, locked=False, message='<p>see <a href="/x">this</a></p>')),
         ("create delayed announcement", "CreateDiscussionTopic", CREATE, dict(create, locked=False, delayedPostAt="2026-12-01T12:00:00Z"))]
if True:  # the edit form's update, without and with notifyUsers
    upd = dict(COMMON, title="something", message="<p>hello my favorite section!Hi, this is my EDITED message</p>", locked=False,
               expanded=False, sortOrder="desc", discussionTopicId="ANN", removeAttachment=True)
    cases += [("update without notify", "UpdateDiscussionTopic", UPDATE, dict(upd, notifyUsers=False)),
              ("update with notify", "UpdateDiscussionTopic", UPDATE, dict(upd, notifyUsers=True))]
ok = 0
for name, op, doc, v in cases:
    a, b = gql(rails, "a", op, doc, v), gql(rust, "b", op, doc, v)
    same = a[0] == b[0] and norm("a", a[1]) == norm("b", b[1])
    ok += same
    print("SAME" if same else "DIFF", name, a[0], b[0])
    if not same:
        x, y = norm("a", a[1]), norm("b", b[1])
        i = next((i for i in range(min(len(x), len(y))) if x[i] != y[i]), min(len(x), len(y)))
        print("   at", i, x[max(0, i - 150):i + 200], "\n   vs", y[max(0, i - 150):i + 200])
print(f"{ok}/{len(cases)} identical")
for side in "ab": print("IDS", side, s["sides"][side]["course"])
