#!/usr/bin/env python3
"""HTTP parity diff for Wave 5 Batch 3 discussion GraphQL mutations (twin fixtures)."""
import base64
import json
import os
import re
import sys
import urllib.error
import urllib.request

rails, rust, setup = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
docs = json.load(open(os.path.join(os.path.dirname(__file__), "docs_mutations.json")))

TS_RE = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$")
URL_ID_RE = re.compile(r"/(courses|users|groups|files|discussion_topics)/\d+")


def post_gql(base, pid, op_name, query, variables):
    h = {
        "Host": "www.example.com",
        "Content-Type": "application/json",
        "Accept": "application/json",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Forgery": "0",
    }
    if pid is not None:
        h["X-Canvas-Test-Pseudonym"] = str(pid)
    payload = json.dumps({"operationName": op_name, "query": query, "variables": variables}).encode()
    req = urllib.request.Request(base + "/api/graphql", data=payload, headers=h, method="POST")
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()


def norm_value(v, key=None):
    if isinstance(v, dict):
        return {k: norm_value(val, k) for k, val in v.items()}
    if isinstance(v, list):
        return [norm_value(x, key) for x in v]
    if isinstance(v, str):
        if TS_RE.match(v):
            return "<TS>"
        if key in ("htmlUrl", "url"):
            return URL_ID_RE.sub(r"/\1/<ID>", v)
        if key in ("_id", "rootEntryId", "parentId") and v.isdigit():
            return "<ID>"
        if key == "id":
            try:
                dec = base64.b64decode(v).decode()
                if "-" in dec:
                    ty, rest = dec.split("-", 1)
                    if rest.isdigit():
                        return f"<RELAY:{ty}>"
            except Exception:
                pass
    return v


def diff_json(a, b, path="$"):
    diffs = []
    if type(a) != type(b):
        diffs.append(f"{path}: type rails={type(a).__name__}({a!r}) rust={type(b).__name__}({b!r})")
        return diffs
    if isinstance(a, dict):
        ka, kb = list(a.keys()), list(b.keys())
        if set(ka) != set(kb):
            diffs.append(f"{path}: keys missing={[k for k in ka if k not in b]} extra={[k for k in kb if k not in a]}")
        for k in ka:
            if k in b:
                diffs.extend(diff_json(a[k], b[k], f"{path}.{k}"))
        if ka != kb and set(ka) == set(kb):
            diffs.append(f"{path}: key order rails={ka} rust={kb}")
    elif isinstance(a, list):
        if len(a) != len(b):
            diffs.append(f"{path}: len rails={len(a)} rust={len(b)}")
        for i, (xa, xb) in enumerate(zip(a, b)):
            diffs.extend(diff_json(xa, xb, f"{path}[{i}]"))
    elif a != b:
        diffs.append(f"{path}: rails={a!r} rust={b!r}")
    return diffs


def run_case(label, who, op_name, doc_key, vars_fn):
    q = docs[doc_key]
    r_env, u_env = setup["rails"], setup["rust"]
    r_pid = None if who is None else r_env[f"{who}_pid"]
    u_pid = None if who is None else u_env[f"{who}_pid"]
    a = post_gql(rails, r_pid, op_name, q, vars_fn(r_env))
    b = post_gql(rust, u_pid, op_name, q, vars_fn(u_env))
    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails={a[0]} rust={b[0]}")
    if a[1].get("content-type") != b[1].get("content-type"):
        problems.append(f"content-type rails={a[1].get('content-type')!r} rust={b[1].get('content-type')!r}")
    try:
        ja = norm_value(json.loads(a[2]))
        jb = norm_value(json.loads(b[2]))
        problems.extend(diff_json(ja, jb)[:12])
    except ValueError:
        if a[2] != b[2]:
            problems.append(f"non-json differs: rails={a[2][:200]!r} rust={b[2][:200]!r}")
    return problems


cases = [
    # 1. CreateDiscussionEntry
    ("CreateEntry:teacher:root_plain", "teacher", "CreateDiscussionEntry", "CreateDiscussionEntry_plain",
     lambda e: {"discussionTopicId": str(e["topic_id"]), "message": "<p>New root post</p>", "parentEntryId": None, "fileId": None, "isAnonymousAuthor": False, "quotedEntryId": None}),
    ("CreateEntry:student:reply_apollo", "student", "CreateDiscussionEntry", "CreateDiscussionEntry_apollo",
     lambda e: {"discussionTopicId": str(e["topic_id"]), "message": "<p>Student reply</p>", "parentEntryId": str(e["e1_id"]), "fileId": None, "isAnonymousAuthor": False, "quotedEntryId": str(e["e1_id"])}),
    ("CreateEntry:outsider:refused", "outsider", "CreateDiscussionEntry", "CreateDiscussionEntry_apollo",
     lambda e: {"discussionTopicId": str(e["topic_id"]), "message": "<p>Blocked</p>", "parentEntryId": None, "fileId": None, "isAnonymousAuthor": False, "quotedEntryId": None}),
    ("CreateEntry:student:locked_refused", "student", "CreateDiscussionEntry", "CreateDiscussionEntry_apollo",
     lambda e: {"discussionTopicId": str(e["locked_topic_id"]), "message": "<p>Blocked on locked</p>", "parentEntryId": None, "fileId": None, "isAnonymousAuthor": False, "quotedEntryId": None}),
    ("CreateEntry:student:flat_reply_refused", "student", "CreateDiscussionEntry", "CreateDiscussionEntry_apollo",
     lambda e: {"discussionTopicId": str(e["not_threaded_topic_id"]), "message": "<p>No thread</p>", "parentEntryId": str(e["e_flat_id"]), "fileId": None, "isAnonymousAuthor": False, "quotedEntryId": None}),

    # 2. UpdateDiscussionEntry
    ("UpdateEntry:teacher:edit_and_pin", "teacher", "UpdateDiscussionEntry", "UpdateDiscussionEntry_apollo",
     lambda e: {"discussionEntryId": str(e["e1_id"]), "message": "<p>Edited teacher entry</p>", "fileId": None, "removeAttachment": False, "quotedEntryId": None, "pinType": "thread"}),
    ("UpdateEntry:teacher:unpin", "teacher", "UpdateDiscussionEntry", "UpdateDiscussionEntry_plain",
     lambda e: {"discussionEntryId": str(e["e1_id"]), "pinType": "none"}),
    ("UpdateEntry:student:edit_own", "student", "UpdateDiscussionEntry", "UpdateDiscussionEntry_apollo",
     lambda e: {"discussionEntryId": str(e["e2_id"]), "message": "<p>Edited student entry</p>"}),
    ("UpdateEntry:student:edit_other_refused", "student", "UpdateDiscussionEntry", "UpdateDiscussionEntry_apollo",
     lambda e: {"discussionEntryId": str(e["e1_id"]), "message": "<p>Cannot edit teacher</p>"}),
    ("UpdateEntry:student:pin_refused", "student", "UpdateDiscussionEntry", "UpdateDiscussionEntry_apollo",
     lambda e: {"discussionEntryId": str(e["e2_id"]), "pinType": "thread"}),
    ("UpdateEntry:outsider:refused", "outsider", "UpdateDiscussionEntry", "UpdateDiscussionEntry_apollo",
     lambda e: {"discussionEntryId": str(e["e1_id"]), "message": "<p>Hack</p>"}),

    # 3. UpdateDiscussionEntriesReadState
    ("EntriesReadState:student:read_apollo", "student", "UpdateDiscussionEntriesReadState", "UpdateDiscussionEntriesReadState_apollo",
     lambda e: {"discussionEntryIds": [str(e["e1_id"])], "read": True}),
    ("EntriesReadState:student:unread_plain", "student", "UpdateDiscussionEntriesReadState", "UpdateDiscussionEntriesReadState_plain",
     lambda e: {"discussionEntryIds": [str(e["e1_id"])], "read": False}),
    ("EntriesReadState:outsider:refused", "outsider", "UpdateDiscussionEntriesReadState", "UpdateDiscussionEntriesReadState_apollo",
     lambda e: {"discussionEntryIds": [str(e["e1_id"])], "read": True}),

    # 4. UpdateDiscussionTopicParticipant
    ("TopicPart:student:prefs_apollo", "student", "UpdateDiscussionTopicParticipant", "UpdateDiscussionTopicParticipant_apollo",
     lambda e: {"discussionTopicId": str(e["topic_id"]), "sortOrder": "asc", "expanded": True, "summaryEnabled": False, "preferredLanguage": "ES"}),
    ("TopicPart:student:prefs_plain", "student", "UpdateDiscussionTopicParticipant", "UpdateDiscussionTopicParticipant_plain",
     lambda e: {"discussionTopicId": str(e["topic_id"]), "sortOrder": "desc", "expanded": False}),
    ("TopicPart:outsider:refused", "outsider", "UpdateDiscussionTopicParticipant", "UpdateDiscussionTopicParticipant_apollo",
     lambda e: {"discussionTopicId": str(e["topic_id"]), "sortOrder": "asc"}),

    # 5. UpdateDiscussionEntryParticipant
    ("EntryPart:student:read_and_like", "student", "UpdateDiscussionEntryParticipant", "UpdateDiscussionEntryParticipant_apollo",
     lambda e: {"discussionEntryId": str(e["e1_id"]), "read": True, "forcedReadState": True, "rating": "liked", "reportType": None}),
    ("EntryPart:student:unlike_plain", "student", "UpdateDiscussionEntryParticipant", "UpdateDiscussionEntryParticipant_plain",
     lambda e: {"discussionEntryId": str(e["e1_id"]), "rating": "not_liked"}),
    ("EntryPart:outsider:refused", "outsider", "UpdateDiscussionEntryParticipant", "UpdateDiscussionEntryParticipant_apollo",
     lambda e: {"discussionEntryId": str(e["e1_id"]), "read": True}),

    # 6. RestoreDeletedDiscussionEntry
    ("RestoreEntry:student:refused", "student", "RestoreDeletedDiscussionEntry", "RestoreDeletedDiscussionEntry_apollo",
     lambda e: {"discussionEntryId": str(e["e_del_id"])}),
    ("RestoreEntry:teacher:restore", "teacher", "RestoreDeletedDiscussionEntry", "RestoreDeletedDiscussionEntry_apollo",
     lambda e: {"discussionEntryId": str(e["e_del_id"])}),
    ("RestoreEntry:teacher:not_deleted", "teacher", "RestoreDeletedDiscussionEntry", "RestoreDeletedDiscussionEntry_plain",
     lambda e: {"discussionEntryId": str(e["e_del_id"])}),

    # 7. DeleteDiscussionEntry
    ("DeleteEntry:student:other_refused", "student", "DeleteDiscussionEntry", "DeleteDiscussionEntry_apollo",
     lambda e: {"id": str(e["e1_id"])}),
    ("DeleteEntry:outsider:refused", "outsider", "DeleteDiscussionEntry", "DeleteDiscussionEntry_apollo",
     lambda e: {"id": str(e["e1_id"])}),
    ("DeleteEntry:teacher:delete", "teacher", "DeleteDiscussionEntry", "DeleteDiscussionEntry_apollo",
     lambda e: {"id": str(e["e_del_id"])}),

    # 8. UpdateUserDiscussionsSplitscreenView
    ("Splitscreen:student:true_apollo", "student", "UpdateUserDiscussionsSplitscreenView", "UpdateUserDiscussionsSplitscreenView_apollo",
     lambda e: {"discussionsSplitscreenView": True}),
    ("Splitscreen:student:false_plain", "student", "UpdateUserDiscussionsSplitscreenView", "UpdateUserDiscussionsSplitscreenView_plain",
     lambda e: {"discussionsSplitscreenView": False}),

    # 9. UpdateAnnouncementReadState
    ("AnnRead:student:read_apollo", "student", "UpdateAnnouncementReadState", "UpdateAnnouncementReadState_apollo",
     lambda e: {"discussionTopicId": str(e["ann_id"]), "read": True}),
    ("AnnRead:student:unread_plain", "student", "UpdateAnnouncementReadState", "UpdateAnnouncementReadState_plain",
     lambda e: {"discussionTopicId": str(e["ann_id"]), "read": False}),
    ("AnnRead:outsider:refused", "outsider", "UpdateAnnouncementReadState", "UpdateAnnouncementReadState_apollo",
     lambda e: {"discussionTopicId": str(e["ann_id"]), "read": True}),

    # 9b. subscribeToDiscussionTopic
    ("Subscribe:student:true_apollo", "student", "subscribeToDiscussionTopic", "subscribeToDiscussionTopic_apollo",
     lambda e: {"discussionTopicId": str(e["topic_id"]), "subscribed": True}),
    ("Subscribe:student:false_plain", "student", "subscribeToDiscussionTopic", "subscribeToDiscussionTopic_plain",
     lambda e: {"discussionTopicId": str(e["topic_id"]), "subscribed": False}),
    ("Subscribe:outsider:refused", "outsider", "subscribeToDiscussionTopic", "subscribeToDiscussionTopic_apollo",
     lambda e: {"discussionTopicId": str(e["topic_id"]), "subscribed": True}),

    # 9c. updateDiscussionTopic (post variant: published / locked)
    ("UpdateTopicPost:teacher:lock_apollo", "teacher", "updateDiscussionTopic", "updateDiscussionTopic_post_apollo",
     lambda e: {"discussionTopicId": str(e["topic_id"]), "locked": True}),
    ("UpdateTopicPost:teacher:unlock_plain", "teacher", "updateDiscussionTopic", "updateDiscussionTopic_post_plain",
     lambda e: {"discussionTopicId": str(e["topic_id"]), "locked": False}),
    ("UpdateTopicPost:student:refused", "student", "updateDiscussionTopic", "updateDiscussionTopic_post_apollo",
     lambda e: {"discussionTopicId": str(e["topic_id"]), "locked": True}),

    # 10. CreateDiscussionTopic
    ("CreateTopic:teacher:ungraded_apollo", "teacher", "CreateDiscussionTopic", "CreateDiscussionTopic_apollo",
     lambda e: {"contextId": str(e["course_id"]), "contextType": "Course", "title": "Rust Created Topic", "message": "<p>Hello world</p>", "published": True, "requireInitialPost": True, "allowRating": True, "onlyGradersCanRate": False, "podcastEnabled": False, "podcastHasStudentPosts": False, "locked": False, "expanded": True, "expandedLocked": False, "sortOrder": "asc", "sortOrderLocked": False, "discussionType": "threaded", "isAnnouncement": False}),
    ("CreateTopic:teacher:announcement_plain", "teacher", "CreateDiscussionTopic", "CreateDiscussionTopic_plain",
     lambda e: {"contextId": str(e["course_id"]), "contextType": "Course", "title": "Rust Created Ann", "message": "<p>Ann body</p>", "published": True, "locked": False, "discussionType": "threaded", "isAnnouncement": True}),
    ("CreateTopic:teacher:invalid_expanded", "teacher", "CreateDiscussionTopic", "CreateDiscussionTopic_apollo",
     lambda e: {"contextId": str(e["course_id"]), "contextType": "Course", "title": "Bad Expand", "message": "<p>x</p>", "published": True, "expanded": False, "expandedLocked": True}),
    ("CreateTopic:outsider:refused", "outsider", "CreateDiscussionTopic", "CreateDiscussionTopic_apollo",
     lambda e: {"contextId": str(e["course_id"]), "contextType": "Course", "title": "Nope", "published": True}),

    # 11. UpdateDiscussionTopic
    ("UpdateTopic:teacher:edit_apollo", "teacher", "UpdateDiscussionTopic", "UpdateDiscussionTopic_apollo",
     lambda e: {"discussionTopicId": str(e["topic_id"]), "title": "Updated Title", "message": "<p>Updated body</p>", "published": True, "allowRating": False, "locked": False, "expanded": True, "sortOrder": "asc"}),
    ("UpdateTopic:student:refused", "student", "UpdateDiscussionTopic", "UpdateDiscussionTopic_apollo",
     lambda e: {"discussionTopicId": str(e["topic_id"]), "title": "Hacked Title"}),
]

ok = 0
bad = 0
for label, who, op, dk, vfn in cases:
    probs = run_case(label, who, op, dk, vfn)
    if probs:
        bad += 1
        print(f"DIFF {label}")
        for p in probs:
            print(f"  {p}")
    else:
        ok += 1

print(f"SUMMARY: {ok}/{ok + bad} identical ({bad} diffs)")
sys.exit(1 if bad else 0)
