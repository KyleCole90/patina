"""Gate 1 cases for w25 lti (slot 14)."""
from dataclasses import dataclass, field


@dataclass
class Case:
    name: str
    path: str
    who: str = None
    method: str = "GET"
    accept: str = "application/json, text/javascript, */*; q=0.01"
    headers: dict = field(default_factory=dict)
    form: dict = None
    json_body: object = None
    write: bool = False
    rows: object = None
    pick: object = None


HTML = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"


def gql(name, who, op, query, variables):
    return Case(name, "/api/graphql", who, "POST", json_body={"operationName": op, "query": query, "variables": variables},
                write=True)


def notify(s):
    c, topic, fresh = s["c"], s["topic"], s["fresh"]
    entries = f"/api/v1/courses/{c}/discussion_topics"
    out = [
        Case("api text submit", f"/api/v1/courses/{c}/assignments/{s['text']}/submissions", "s", "POST",
             json_body={"submission": {"submission_type": "online_text_entry", "body": "<p>mine</p>"}}, write=True),
        Case("api upload submit", f"/api/v1/courses/{c}/assignments/{s['text']}/submissions", "s", "POST",
             json_body={"submission": {"submission_type": "online_upload", "file_ids": [s["att"]]}}, write=True),
        Case("api plain submit", f"/api/v1/courses/{c}/assignments/{s['plain']}/submissions", "s", "POST",
             json_body={"submission": {"submission_type": "online_text_entry", "body": "<p>plain</p>"}}, write=True),
        Case("rest first entry", f"{entries}/{fresh}/entries", "s", "POST", json_body={"message": "<p>hello</p>"}, write=True),
        Case("rest entry", f"{entries}/{topic}/entries", "s", "POST", json_body={"message": "<p>again</p>"}, write=True),
        Case("rest teacher entry", f"{entries}/{topic}/entries", "t", "POST", json_body={"message": "<p>teacher</p>"}, write=True),
        Case("rest reply", f"{entries}/{topic}/entries/{s['e1']}/replies", "s2", "POST", json_body={"message": "<p>reply</p>"},
             write=True),
        Case("rest update", f"{entries}/{topic}/entries/{s['e1']}", "s", "PUT", json_body={"message": "<p>edited</p>"}, write=True),
        Case("rest update same", f"{entries}/{topic}/entries/{s['e1']}", "s", "PUT", json_body={"message": "<p>first</p>"},
             write=True),
        Case("rest delete", f"{entries}/{topic}/entries/{s['e2']}", "s", "DELETE", write=True),
        Case("rest teacher delete", f"{entries}/{topic}/entries/{s['e2']}", "t", "DELETE", write=True),
        gql("gql create", "s", "CreateDiscussionEntry",
            "mutation CreateDiscussionEntry($discussionTopicId: ID!, $message: String!, $parentEntryId: ID, $fileId: ID, $isAnonymousAuthor: Boolean, $quotedEntryId: ID) { createDiscussionEntry(input: {discussionTopicId: $discussionTopicId, message: $message, parentEntryId: $parentEntryId, fileId: $fileId, isAnonymousAuthor: $isAnonymousAuthor, quotedEntryId: $quotedEntryId}) "
            "{ discussionEntry { _id message } errors { message } } }", {"discussionTopicId": str(fresh), "message": "<p>gql</p>"}),
        gql("gql update", "s", "UpdateDiscussionEntry",
            "mutation UpdateDiscussionEntry($discussionEntryId: ID!, $message: String, $fileId: ID, $removeAttachment: Boolean, $quotedEntryId: ID, $pinType: DiscussionEntryPinningType) { updateDiscussionEntry(input: {discussionEntryId: $discussionEntryId, message: $message, fileId: $fileId, removeAttachment: $removeAttachment, quotedEntryId: $quotedEntryId, pinType: $pinType}) "
            "{ discussionEntry { _id message } errors { message } } }", {"discussionEntryId": str(s["e1"]), "message": "<p>gql edit</p>"}),
        gql("gql delete", "s", "DeleteDiscussionEntry",
            "mutation DeleteDiscussionEntry($id: ID!) { deleteDiscussionEntry(input: {id: $id}) "
            "{ discussionEntry { _id deleted } errors { message } } }", {"id": str(s["e2"])}),
        gql("gql restore", "s", "RestoreDeletedDiscussionEntry",
            "mutation RestoreDeletedDiscussionEntry($discussionEntryId: ID!) { restoreDeletedDiscussionEntry(input: {discussionEntryId: $discussionEntryId}) "
            "{ discussionEntry { _id deleted } errors { message } } }", {"discussionEntryId": str(s["gone"])}),
    ]
    for who in ["admin", "t"]:
        out += [
            Case(f"bulk assignment {who}", "/api/v1/support_helpers/asset_processor/bulk_resubmit", who, "POST",
                 json_body={"assignment_id": s["prev"]}, write=True),
            Case(f"bulk course {who}", "/api/v1/support_helpers/asset_processor/bulk_resubmit", who, "POST",
                 json_body={"course_id": c, "tool_id": s["tool"]}, write=True),
            Case(f"bulk topic {who}", "/api/v1/support_helpers/asset_processor_discussion/bulk_resubmit", who, "POST",
                 json_body={"discussion_topic_id": topic}, write=True),
            Case(f"bulk discussions course {who}", "/api/v1/support_helpers/asset_processor_discussion/bulk_resubmit", who, "POST",
                 json_body={"course_id": c}, write=True),
        ]
    out += [
        Case("bulk other tool", "/api/v1/support_helpers/asset_processor/bulk_resubmit", "admin", "POST",
             json_body={"course_id": c, "tool_id": s["tool"] + 1000}, write=True),
        Case("ags score text", f"/api/lti/courses/{c}/line_items/{s['line_item']}/scores", None, "POST",
             headers={"Authorization": f"Bearer {s['ags_tok']}"}, write=True,
             json_body={"userId": s["s_lti"], "scoreGiven": 5, "scoreMaximum": 10, "activityProgress": "Completed",
                        "gradingProgress": "FullyGraded", "timestamp": "2026-05-04T11:00:00Z",
                        "https://canvas.instructure.com/lti/submission": {"new_submission": True, "submission_type": "online_text_entry",
                                                                           "submission_data": "<p>ags</p>"}}),
        Case("ags score only", f"/api/lti/courses/{c}/line_items/{s['line_item']}/scores", None, "POST",
             headers={"Authorization": f"Bearer {s['ags_tok']}"}, write=True,
             json_body={"userId": s["s_lti"], "scoreGiven": 5, "scoreMaximum": 10, "activityProgress": "Completed",
                        "gradingProgress": "FullyGraded", "timestamp": "2026-05-04T11:00:00Z"}),
        Case("topic page student", f"/courses/{c}/discussion_topics/{topic}", "s", accept=HTML),
        Case("topic page teacher", f"/courses/{c}/discussion_topics/{topic}", "t", accept=HTML),
        Case("topic page anon", f"/courses/{c}/discussion_topics/{topic}", None, accept=HTML),
    ]
    return out


def ds(s):
    """Live events subscriptions through the fake service (fake_les.py)."""
    base = f"/api/lti/accounts/{s['root']}/data_services"
    bearer = lambda tok: {"Authorization": f"Bearer {s[tok]}"}
    root_ctx = {"ContextType": "root_account", "ContextId": s["root_uuid"], "EventTypes": ["submission_created"], "Format": "live-event",
                "TransportType": "https", "TransportMetadata": {"Url": "https://x.example/<hook>&"}}
    asg_ctx = dict(root_ctx, ContextType="assignment", ContextId=str(s["asg"]))
    ad = lambda name, method, path="", tok="tok", body=None, write=False, **kw: Case(
        "adv " + name, base + path, None, method, headers=bearer(tok), json_body=body, write=write, **kw)
    out = [
        ad("index", "GET"),
        Case("adv index by lti_context_id", f"/api/lti/accounts/{s['ctx']}/data_services", None, "GET", headers=bearer("tok")),
        ad("index wrong scope", "GET", tok="weak"),
        ad("show", "GET", "/abc"),
        ad("show not found", "GET", "/notfound"),
        ad("show odd id", "GET", "/a%20b", write=True),
        ad("destroy", "DELETE", "/abc"),
        ad("destroy no content", "DELETE", "/nocontent"),
        ad("create tool owner", "POST", body={"subscription": root_ctx}),
        ad("create key owner", "POST", tok="bare", body={"subscription": root_ctx}),
        ad("create person owner", "POST", body={"subscription": dict(root_ctx, OwnerId=s["admin"])}),
        ad("create person without the right", "POST", body={"subscription": dict(root_ctx, OwnerId=s["nobody"])}, write=True),
        ad("create missing person", "POST", body={"subscription": dict(root_ctx, OwnerId=999999999)}),
        ad("create owner false", "POST", body={"subscription": dict(root_ctx, OwnerId=False, OwnerType="x")}),
        ad("create sub account context", "POST", body={"subscription": dict(root_ctx, ContextId=s["sub_uuid"])}),
        ad("create assignment context", "POST", body={"subscription": asg_ctx}),
        ad("create missing assignment", "POST", body={"subscription": dict(asg_ctx, ContextId="999999999")}),
        ad("create missing uuid", "POST", body={"subscription": dict(root_ctx, ContextId="nope")}),
        ad("create no context id", "POST", body={"subscription": {"ContextType": "root_account"}}),
        ad("create bad type", "POST", body={"subscription": dict(root_ctx, ContextType="course")}),
        ad("create no subscription", "POST", body={"other": 1}),
        ad("create string subscription", "POST", body={"subscription": "x"}, write=True),
        ad("update", "PUT", "/abc", body={"subscription": {"Foo": "bar"}}),
        ad("update with id", "PUT", "/abc", body={"subscription": {"Id": "def", "Foo": "bar"}}),
        ad("update person", "PUT", "/abc", body={"subscription": {"UpdatedBy": s["admin"], "Foo": 1.5}}),
        ad("update key", "PUT", "/abc", tok="bare", body={"subscription": {"UpdatedBy": None, "UpdatedByType": "x"}}),
        ad("update bad type", "PUT", "/abc", body={"subscription": {"ContextType": "course"}}),
        ad("update context", "PUT", "/abc", body={"subscription": asg_ctx}),
    ]
    two = "/api/lti/subscriptions"
    l2 = lambda name, method, path="", tok="all", body=None, write=False, headers=None: Case(
        "lti2 " + name, two + path, None, method, headers=dict(bearer(tok), **(headers or {})), json_body=body, write=write)
    one = dict(asg_ctx, EventTypes=["submission_created"])
    out += [
        l2("index", "GET"),
        l2("index start key", "GET", headers={"StartKey": "k1"}),
        l2("show", "GET", "/abc"),
        l2("show not found", "GET", "/notfound"),
        l2("destroy", "DELETE", "/abc"),
        l2("create all", "POST", body={"subscription": asg_ctx}),
        l2("create root context", "POST", body={"subscription": root_ctx}),
        l2("create capability", "POST", tok="one", body={"subscription": one}),
        l2("create missing capability", "POST", tok="one", body={"subscription": dict(one, EventTypes=["grade_change"])}),
        l2("create unknown event", "POST", tok="one", body={"subscription": dict(one, EventTypes=["bogus"])}),
        l2("create no events", "POST", tok="none", body={"subscription": {"ContextType": "assignment", "ContextId": str(s["asg"])}}, write=True),
        l2("create empty events", "POST", tok="none", body={"subscription": dict(one, EventTypes=[])}),
        l2("create missing assignment", "POST", body={"subscription": dict(asg_ctx, ContextId="999999999")}, write=True),
        l2("create missing uuid", "POST", body={"subscription": dict(root_ctx, ContextId="nope")}, write=True),
        l2("create bad type", "POST", body={"subscription": dict(root_ctx, ContextType="course")}),
        l2("create no key", "POST", tok="nokey", body={"subscription": root_ctx}, write=True),
        l2("update", "PUT", "/abc", body={"subscription": dict(asg_ctx, Id="zzz")}),
        l2("create no subscription", "POST", body={"x": 1}),
    ]
    return out


def signed(s):
    cases = notify(s)
    from copy import deepcopy
    template = next(c for c in cases if c.name == "ags score only")
    for year in ["+262143", "+300000", "-300000"]:
        for field in ["timestamp", "submittedAt"]:
            case = deepcopy(template)
            case.name = f"ags extended {field} {year}"
            date = year + "-01-01T00:00:00Z"
            if field == "timestamp":
                case.json_body[field] = date
            else:
                case.json_body["submission"] = {field: date}
            cases.append(case)
    for name, token in [("hello", s["token"]), ("unauthorized", s["ags_tok"]), ("logged out", None)]:
        cases.append(Case("pns " + name, f"/api/lti/notice-handlers/{s['tool']}", method="PUT", write=True,
                          headers={"Authorization": f"Bearer {token}"} if token else {},
                          json_body={"notice_type": "LtiHelloWorldNotice", "handler": "https://ap.example/hello"}))
    return cases


def linked(s):
    from copy import deepcopy
    cases = []
    for who in ["t", "s", None]:
        cases.append(Case(f"new quiz 1.3 {who}", f"/courses/{s['c']}/assignments/new?quiz_lti=1", who, accept=HTML, write=True))
    entry = next(c for c in notify(s) if c.name == "gql create")
    for kind in ["fresh", "checkpoint"]:
        for who in ["s", "t", None]:
            case = deepcopy(entry)
            case.name = f"gql lookup {kind} {who}"
            case.who = who
            case.json_body["variables"]["discussionTopicId"] = str(s[kind])
            cases.append(case)
    for kind, item in s["linked"].items():
        for name, body, token in [
            ("label", {"label": "Changed"}, s["li_tok"]),
            ("score", {"scoreMaximum": 17}, s["li_tok"]),
            ("extended dates", {"startDateTime": "294275-01-01T12:34:56Z", "endDateTime": "294275-01-02T12:34:56Z"}, s["li_tok"]),
            ("BCE dates", {"startDateTime": "-0001-01-01T12:34:56Z", "endDateTime": "-0001-01-02T12:34:56Z"}, s["li_tok"]),
            ("extended scope", {"startDateTime": "294275-01-01T12:34:56Z"}, s["ags_tok"]),
            ("extended anonymous", {"startDateTime": "294275-01-01T12:34:56Z"}, None),
            ("dates", {"startDateTime": "2026-05-06T10:00:00Z", "endDateTime": "2026-05-09T12:00:00Z"}, s["li_tok"]),
            ("scope", {"label": "Changed"}, s["ags_tok"]),
            ("logged out", {"label": "Changed"}, None),
        ]:
            cases.append(Case(f"linked {kind} {name}", f"/api/lti/courses/{s['c']}/line_items/{item}", method="PUT",
                              headers={"Authorization": f"Bearer {token}"} if token else {}, write=True, json_body=body))
    return cases


SETS = {"linked": linked, "signed": signed, "notify": notify, "notify_h": notify, "ds": ds}
