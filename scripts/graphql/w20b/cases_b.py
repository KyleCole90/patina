# graphql-b gate 1 cases for the non-SCC ports. Rows with a 6th "w" field
# are writes: each side runs on a restored seed and the public schema rows
# are diffed.
import base64
def relay(t, i): return base64.b64encode(f"{t}-{i}".encode()).decode()
DOCS = json.load(open("/scratch/wt/w20-graphql-b/rust/scripts/graphql-discussions/docs.json"))
c, s, t, st = S["course"], S["student_id"], S["teacher_pid"], S["student_pid"]
out, s2, ta, obs = S["outsider_pid"], B["s2_id"], B["ta_pid"], B["obs_pid"]
c1, c2 = B["conv1"], B["conv2"]
IDS = lambda i: {"legacy": str(i), "padded": "00" + str(i), "relay": relay("Conversation", i),
                 "relayUser": relay("User", i), "abc": "abc", "nonb64": "!!!", "missing": "999999"}
CASES = []
# UpdateConversationParticipants
F, D = "ops_inbox_outcomes.rs", "DOC_UPDATE_CONVERSATION_PARTICIPANTS_PLAIN"
for k, v in IDS(c1).items():
    CASES.append((f"ucp-{k}", F, D, {"conversationIds": [v], "starred": True}, t, "w"))
CASES.append(("ucp-mixed", F, D, {"conversationIds": [str(c1), "0" + str(c1), str(c2)], "workflowState": "unread"}, t, "w"))
CASES.append(("ucp-other", F, D, {"conversationIds": [str(c2)], "starred": True}, st, "w"))
CASES.append(("ucp-loggedout", F, D, {"conversationIds": [str(c1)], "starred": True}, None, "w"))
# ReplyConversation participants (a read)
F, D = "ops_inbox_outcomes.rs", "DOC_REPLY_CONVERSATION_PLAIN"
for k, v in {"legacy": [str(S["student_id"])], "padded": ["0" + str(s)], "relay": [relay("User", s)],
             "wrongtype": [relay("Course", s)], "abc": ["abc"], "nonb64": ["!!!"], "empty": [], "none": None}.items():
    vv = {"conversationID": str(c1), "first": 10}
    if v is not None: vv["participants"] = v
    CASES.append((f"reply-{k}", F, D, vv, t))
CASES.append(("reply-outsider", F, D, {"conversationID": str(c1), "participants": [str(s)]}, out))
# DeleteConversations
F, D = "ops_w12_inbox.rs", "DOC_DELETE_CONVERSATIONS"
for k, v in IDS(c1).items():
    CASES.append((f"del-{k}", F, D, {"ids": [v]}, t, "w"))
CASES.append(("del-two", F, D, {"ids": [str(c1), str(c2)]}, t, "w"))
CASES.append(("del-notmine", F, D, {"ids": [str(c2)]}, st, "w"))
CASES.append(("del-empty", F, D, {"ids": []}, t, "w"))
CASES.append(("del-loggedout", F, D, {"ids": [str(c1)]}, None, "w"))
# AddConversationMessage
F, D = "ops_w12_inbox.rs", "DOC_ADD_MESSAGE"
for k, v in IDS(c1).items():
    CASES.append((f"add-{k}", F, D, {"conversationId": v, "body": "gb reply", "recipients": [str(s)]}, t, "w"))
CASES.append(("add-included", F, D, {"conversationId": str(c1), "body": "gb r", "recipients": [str(s)], "includedMessages": ["05"]}, t, "w"))
CASES.append(("add-notmine", F, D, {"conversationId": str(c2), "body": "gb r", "recipients": [str(s2)]}, st, "w"))
# CreateConversation with a conversationId
F, D = "ops_w12_inbox.rs", "DOC_CREATE_CONVERSATION"
for k, v in IDS(c1).items():
    CASES.append((f"cc-{k}", F, D, {"conversationId": v, "body": "gb new", "recipients": [str(s)], "contextCode": f"course_{c}"}, t, "w"))
# user nodes for another user
F = "ops_wave6.rs"
for who, pid in (("teacher", t), ("outsider", out), ("ta", ta), ("obs", obs), ("s2", B["s2_pid"]), ("self", st), ("loggedout", None)):
    CASES.append((f"grades-{who}", F, "DOC_RECENT_GRADES_PLAIN", {"userId": str(s), "first": 5}, pid))
    CASES.append((f"groups-{who}", F, "DOC_USER_GROUPS_PLAIN", {"userID": str(s)}, pid))
    CASES.append((f"enr-{who}", F, "DOC_USER_ENROLLMENTS_PLAIN", {"userId": str(s)}, pid))
    CASES.append((f"convs-{who}", F, "DOC_USER_CONVERSATIONS_PLAIN", {"userId": str(s), "first": 5}, pid))
# ObserversForStudents
D = "DOC_OBSERVERS_FOR_STUDENTS_PLAIN"
for k, v in {"none": None, "empty": [], "s": [str(s)], "s2": [str(s2)], "both": [str(s), str(s2)],
             "padded": ["0" + str(s)], "abc": ["abc"], "nonb64": ["!!!"], "relay": [relay("User", s)]}.items():
    vv = {"courseId": str(c)}
    if v is not None: vv["studentIds"] = v
    CASES.append((f"obs-{k}-teacher", F, D, vv, t))
    CASES.append((f"obs-{k}-ta", F, D, vv, ta))
CASES.append(("obs-cid-nonb64", F, D, {"courseId": "!!!"}, t))
# comment bank
CASES.append(("cbi-long", F, "DOC_CREATE_COMMENT_BANK_ITEM_PLAIN", {"courseId": str(c), "comment": "x" * 65536}, t, "w"))
CASES.append(("cbi-max", F, "DOC_CREATE_COMMENT_BANK_ITEM_PLAIN", {"courseId": str(c), "comment": "é" * 65535}, t, "w"))
CASES.append(("cbi-blank", F, "DOC_CREATE_COMMENT_BANK_ITEM_PLAIN", {"courseId": str(c), "comment": ""}, t, "w"))
CASES.append(("cbi-long-student", F, "DOC_CREATE_COMMENT_BANK_ITEM_PLAIN", {"courseId": str(c), "comment": "x" * 65536}, st, "w"))
if B.get("cbi"):
    CASES.append(("cbiu-long", F, "DOC_UPDATE_COMMENT_BANK_ITEM_PLAIN", {"id": str(B["cbi"]), "comment": "x" * 65536}, t, "w"))
    CASES.append(("cbiu-blank", F, "DOC_UPDATE_COMMENT_BANK_ITEM_PLAIN", {"id": str(B["cbi"]), "comment": ""}, t, "w"))
# GetStudentAssignment
F, D = "ops_reads.rs", "DOC_GET_STUDENT_ASSIGNMENT"
sub = S["submission"]
for k, v in {"legacy": str(sub), "padded": "0" + str(sub), "relay": relay("Submission", sub), "wrong": relay("User", sub),
             "abc": "abc", "nonb64": "!!!", "missing": "999999"}.items():
    CASES.append((f"gsa-{k}", F, D, {"assignmentLid": str(S["assignment"]), "submissionID": v}, st))
# GetDiscussionQuery perPage 0
for key in ("GetDiscussionQuery_plain", "GetDiscussionQuery_apollo"):
    for tk in ("topic", "empty_topic"):
        CASES.append((f"disc0-{key[19:]}-{tk}", None, DOCS[key], {"discussionID": str(B[tk]), "perPage": 0}, t))
