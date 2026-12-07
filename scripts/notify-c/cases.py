"""Case sets for diff.py. `who` names a seed pseudonym (`<who>_p`), None is logged out."""
import json, os
from dataclasses import dataclass, field

# the request clock: a week whose messages partition exists, not the seed's day
NOW = "2026-12-09T12:00:00.000000Z"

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
    gql: dict = None

JSON_H = {"Accept": "application/json"}
DOCS = json.load(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "../graphql-discussions/docs_mutations.json")))

def gql(name, who, op, variables):
    return Case(name, "/api/graphql", who, "POST", dict(JSON_H), write=True,
                gql={"operationName": op.split("_")[0], "query": DOCS[op], "variables": variables})

def disc(s):
    C = f"/api/v1/courses/{s['course']}"
    e = lambda tid, msg, **kw: {"discussionTopicId": str(tid), "message": msg, **kw}
    t = lambda title, msg, **kw: {"contextId": str(s["course"]), "contextType": "Course", "title": title, "message": msg, **kw}
    return [
        gql("gql s1 entry on topic", "s1", "CreateDiscussionEntry_plain", e(s["topic"], "<p>my take</p>")),
        gql("gql s1 reply to first", "s1", "CreateDiscussionEntry_plain", e(s["topic"], "<p>more</p>", parentEntryId=str(s["first"]))),
        gql("gql teacher entry on topic", "teacher", "CreateDiscussionEntry_plain", e(s["topic"], "<p>noted</p>")),
        gql("gql s1 entry on announcement", "s1", "CreateDiscussionEntry_plain", e(s["ann"], "<p>thanks</p>")),
        gql("gql teacher entry on own announcement", "teacher", "CreateDiscussionEntry_plain", e(s["ann"], "<p>welcome</p>")),
        gql("gql s2 entry on group topic", "s2", "CreateDiscussionEntry_plain", e(s["gtopic"], "<p>group</p>")),
        gql("gql outsider entry", "outsider", "CreateDiscussionEntry_plain", e(s["topic"], "<p>x</p>")),
        gql("gql logged out entry", None, "CreateDiscussionEntry_plain", e(s["topic"], "<p>x</p>")),
        gql("gql teacher creates topic", "teacher", "CreateDiscussionTopic_plain", t("Week 2", "<p>discuss</p>", published=True)),
        gql("gql teacher creates draft topic", "teacher", "CreateDiscussionTopic_plain", t("Later", "<p>later</p>", published=False)),
        gql("gql s1 creates topic", "s1", "CreateDiscussionTopic_plain", t("Student topic", "<p>q</p>", published=True)),
        gql("gql outsider creates topic", "outsider", "CreateDiscussionTopic_plain", t("No", "<p>no</p>", published=True)),
        Case("PUT teacher publishes draft", f"{C}/discussion_topics/{s['draft']}", "teacher", "PUT", JSON_H,
             {"published": "true", "message": "<p>plan v2</p>"}, True),
        Case("PUT teacher publishes draft, no message", f"{C}/discussion_topics/{s['draft']}", "teacher", "PUT", JSON_H,
             {"published": "true"}, True),
        Case("PUT s1 publishes draft", f"{C}/discussion_topics/{s['draft']}", "s1", "PUT", JSON_H, {"published": "true"}, True),
        Case("PUT logged out publish", f"{C}/discussion_topics/{s['draft']}", None, "PUT", JSON_H, {"published": "true"}, True),
        Case("PUT teacher edits active topic", f"{C}/discussion_topics/{s['topic']}", "teacher", "PUT", JSON_H,
             {"message": "<p>hello again</p>"}, True),
    ]

def asg(s):
    C = f"/api/v1/courses/{s['course']}/assignments"
    A = lambda k: f"{C}/{s[k]}"
    f = lambda **kw: {f"assignment[{k}]": v for k, v in kw.items()}
    return [
        Case("create published with due", C, "teacher", "POST", JSON_H, f(name="Lab 1", published="true", due_at="2026-12-15T17:00:00Z", points_possible="4"), True),
        Case("create published no due", C, "teacher", "POST", JSON_H, f(name="Lab <2>", published="true"), True),
        Case("create unpublished", C, "teacher", "POST", JSON_H, f(name="Lab 3", due_at="2026-12-15T17:00:00Z"), True),
        Case("create by student", C, "s1", "POST", JSON_H, f(name="Nope", published="true"), True),
        Case("create logged out", C, None, "POST", JSON_H, f(name="Nope", published="true"), True),
        Case("create with overrides", C, "teacher", "POST", JSON_H,
             {**f(name="Lab 4", published="true"), "assignment[assignment_overrides][0][due_at]": "2026-12-16T17:00:00Z",
              "assignment[assignment_overrides][0][student_ids][]": "3"}, True),
        Case("update due date", A("pub"), "teacher", "PUT", JSON_H, f(due_at="2026-12-22T15:30:00Z"), True),
        Case("update due date same minute", A("pub"), "teacher", "PUT", JSON_H, f(due_at="2026-12-20T23:59:30Z"), True),
        Case("clear due date", A("pub"), "teacher", "PUT", JSON_H, f(due_at=""), True),
        Case("update title only", A("pub"), "teacher", "PUT", JSON_H, f(name="Essay two"), True),
        Case("publish draft", A("draft"), "teacher", "PUT", JSON_H, f(published="true"), True),
        Case("notify_of_update on unmuted", A("unmuted"), "teacher", "PUT", JSON_H, f(notify_of_update="true", description="<p>new</p>"), True),
        Case("points change on unmuted", A("unmuted"), "teacher", "PUT", JSON_H, f(points_possible="6"), True),
        Case("points change on muted", A("pub"), "teacher", "PUT", JSON_H, f(points_possible="12"), True),
        Case("update by student", A("pub"), "s1", "PUT", JSON_H, f(due_at="2026-12-22T15:30:00Z"), True),
        Case("update logged out", A("pub"), None, "PUT", JSON_H, f(due_at="2026-12-22T15:30:00Z"), True),
    ]

SETS = {"disc": disc, "asg": asg}
