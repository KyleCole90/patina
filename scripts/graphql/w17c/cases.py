"""graphql-c gate 1 case sets for timeparse/diff.py. `who` names a seed
pseudonym (`<who>_p`); None is logged out."""
import json, os, re, time
from dataclasses import dataclass, field

_d = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../graphql-discussions")
DOCS = {**json.load(open(f"{_d}/docs.json")), **json.load(open(f"{_d}/docs_mutations.json"))}
H = {"Accept": "application/json", "Content-Type": "application/json", "X-Canvas-Test-Forgery": "0"}


@dataclass
class Case:
    name: str
    path: str
    who: str = None
    method: str = "GET"
    headers: dict = field(default_factory=dict)
    form: dict = None
    write: bool = False
    rows: object = None
    raw_body: object = None


def gql(name, who, doc, variables, write):
    op = re.search(r"(?:query|mutation)\s+(\w+)", DOCS[doc]).group(1)
    body = json.dumps({"operationName": op, "query": DOCS[doc], "variables": variables})
    return Case(f"{name} {doc} {who}", "/api/graphql", who, "POST", H, None, write, None, body)


WHO = ["teacher", "student", "reader", "outsider", None]
MISSING = "987654"


def nf(s):
    out = []
    for who in WHO:
        for flavor in ("plain", "apollo"):
            m = lambda op, v, w=True: out.append(gql(op.split()[0], who, f"{op.split()[-1]}_{flavor}", v, w))
            m("missing UpdateDiscussionEntry", {"discussionEntryId": MISSING, "message": "<p>x</p>"})
            m("other UpdateDiscussionEntry", {"discussionEntryId": str(s["e2"]), "message": "<p>x</p>"})
            m("missing DeleteDiscussionEntry", {"id": MISSING})
            m("missing RestoreDeletedDiscussionEntry", {"discussionEntryId": MISSING})
            m("other RestoreDeletedDiscussionEntry", {"discussionEntryId": str(s["e2"])})
            m("own RestoreDeletedDiscussionEntry", {"discussionEntryId": str(s["e1"])})
            m("other DeleteDiscussionEntry", {"id": str(s["e2"])})
            m("missing UpdateDiscussionEntryParticipant", {"discussionEntryId": MISSING, "read": True})
            m("other UpdateDiscussionEntryParticipant", {"discussionEntryId": str(s["e2"]), "read": True})
            m("rate UpdateDiscussionEntryParticipant", {"discussionEntryId": str(s["e1"]), "rating": "liked"})
            m("empty UpdateDiscussionEntriesReadState", {"discussionEntryIds": [], "read": True})
            m("other UpdateDiscussionEntriesReadState", {"discussionEntryIds": [str(s["e2"])], "read": True})
            m("missing UpdateDiscussionTopicParticipant", {"discussionTopicId": MISSING, "expanded": True})
            m("create UpdateDiscussionTopicParticipant", {"discussionTopicId": str(s["t1"]), "expanded": True, "sortOrder": "asc"})
            m("other UpdateDiscussionTopicParticipant", {"discussionTopicId": str(s["t2"]), "expanded": True})
            m("missing CreateDiscussionEntry", {"discussionTopicId": MISSING, "message": "<p>x</p>"})
            m("other CreateDiscussionEntry", {"discussionTopicId": str(s["t2"]), "message": "<p>x</p>"})
            m("missing subscribeToDiscussionTopic", {"discussionTopicId": MISSING, "subscribed": True})
            m("other subscribeToDiscussionTopic", {"discussionTopicId": str(s["t2"]), "subscribed": False})
            m("missing UpdateAnnouncementReadState", {"discussionTopicId": MISSING, "read": True})
            m("other UpdateAnnouncementReadState", {"discussionTopicId": str(s["ann"]), "read": True})
            m("missing UpdateDiscussionTopic", {"discussionTopicId": MISSING, "title": "x"})
            m("perm UpdateDiscussionTopic", {"discussionTopicId": str(s["t1"]), "title": "x"})
            m("missing GetDiscussionQuery", {"discussionID": MISSING, "perPage": 20}, False)
            m("missing GetDiscussionTopicForEdit", {"discussionTopicId": MISSING}, False)
            m("missing GetDiscussionSubentriesQuery", {"discussionEntryID": MISSING, "first": 20}, False)
            m("missing GetDiscussionEntryAllRootEntriesQuery", {"discussionEntryID": MISSING}, False)
    return out


SETS = {"nf": nf}


def gd(s):
    out = []
    # the grade change audit has partitions for this month only
    now = {"X-Canvas-Test-Now": time.strftime("%Y-%m-%dT12:00:00.000000Z", time.gmtime())}
    for t in ("t_plain", "t_modplain", "t_sec", "t_vis", "t_mod", "t_top"):
        for who in ("teacher", "s1", "s2", "outsider", None):
            c = gql(f"{t} root", who, "CreateDiscussionEntry_apollo",
                    {"discussionTopicId": str(s[t]), "message": f"<p>{who} on {t}</p>"}, True)
            c.headers = {**c.headers, **now}
            out.append(c)
    return out


SETS["gd"] = gd


# GetDiscussionsQuery (context_modules_v2), as ui sends it; on seed_nf.rb.
DISCUSSIONS_DOC = """
  query GetDiscussionsQuery($courseId: ID!, $searchTerm: String, $after: String) {
    course: legacyNode(_id: $courseId, type: Course) {
      ... on Course {
        discussionsConnection(first: 25, after: $after, filter: {searchTerm: $searchTerm}) {
          nodes {
            _id
            id
            title
            published
          }
          pageInfo {
            hasNextPage
            hasPreviousPage
            endCursor
            startCursor
          }
        }
      }
    }
  }
"""


def dq(s):
    out = []
    for who in WHO:
        for term in (None, "T"):
            body = json.dumps({"operationName": "GetDiscussionsQuery", "query": DISCUSSIONS_DOC,
                               "variables": {"courseId": str(s["c1"]), "searchTerm": term, "after": None}})
            out.append(Case(f"GetDiscussionsQuery {term} {who}", "/api/graphql", who, "POST", H, None, False, None, body))
    return out


SETS["dq"] = dq
