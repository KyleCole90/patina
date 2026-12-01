"""Case sets for diff.py. `who` names a seed pseudonym (`<who>_p`), None is logged out."""
import urllib.parse
from dataclasses import dataclass, field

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

def redirects(s):
    out = []
    for who in ["teacher", "s1", "s2", "outsider", None]:
        out += [Case(f"inbox {who}", "/inbox", who),
                Case(f"appointment_groups index {who}", "/appointment_groups", who),
                Case(f"appointment_groups show {who}", f"/appointment_groups/{s['ag']}", who),
                Case(f"appointment_groups show unpublished {who}", f"/appointment_groups/{s['ag_unpub']}", who),
                Case(f"appointment_groups show later {who}", f"/appointment_groups/{s['ag2']}", who)]
        for sc in ["unread", "starred", "sent", "archived"]:
            out.append(Case(f"conversations/{sc} {who}", f"/conversations/{sc}", who))
    out.append(Case("conversations/sent bad filter_mode", "/conversations/sent?filter_mode=x", "s1"))
    out.append(Case("appointment_groups show missing", "/appointment_groups/999999", "s1"))
    return out

def conversations(s):
    out = []
    for who in ["teacher", "s1", "s2", "outsider", None]:
        for xhr in [False, True]:
            h = {"X-Requested-With": "XMLHttpRequest", "Accept": "application/json"} if xhr else {}
            out += [Case(f"show conv {who} xhr={xhr}", f"/conversations/{s['conv']}", who, headers=h),
                    Case(f"show archived {who} xhr={xhr}", f"/conversations/{s['conv_archived']}", who, headers=h),
                    Case(f"batches {who} xhr={xhr}", "/conversations/batches", who, headers=h)]
    out.append(Case("show conv message param", f"/conversations/{s['conv']}?message=hi%20there", "s1"))
    out.append(Case("show conv format json", f"/conversations/{s['conv']}?format=json", "s1"))
    cp = lambda s: f"SELECT user_id, conversation_id, workflow_state, label, subscribed, message_count, tags, last_message_at, updated_at FROM conversation_participants ORDER BY id"
    msgs = lambda s: "SELECT conversation_id, author_id, body, generated FROM conversation_messages ORDER BY id"
    J = {"X-Requested-With": "XMLHttpRequest", "Accept": "application/json"}
    for who in ["s1", "outsider", None]:
        out += [Case(f"update star {who}", f"/conversations/{s['conv']}", who, "PUT", J, {"conversation[starred]": "1"}, True, cp),
                Case(f"mark_all_as_read {who}", "/conversations/mark_all_as_read", who, "POST", J, {}, True, cp),
                Case(f"add_message {who}", f"/conversations/{s['conv']}/add_message", who, "POST", J, {"body": "a reply"}, True, msgs),
                Case(f"destroy {who}", f"/conversations/{s['conv']}", who, "DELETE", J, None, True, cp)]
    out += [Case("add_recipients teacher", f"/conversations/{s['conv']}/add_recipients", "teacher", "POST", J,
                 {"recipients[]": [str(s['s2_user'])]}, True, cp),
            Case("remove_messages s1", f"/conversations/{s['conv']}/remove_messages", "s1", "POST", J,
                 {"remove[]": [str(s['conv_msg'])]}, True, cp)]
    return out

def groupshow(s):
    out = []
    for who in ["teacher", "s1", "s2", "outsider", None]:
        out += [Case(f"group show {who}", f"/groups/{s['group']}", who),
                Case(f"course group show {who}", f"/courses/{s['course']}/groups/{s['group']}", who),
                Case(f"account group show {who}", f"/accounts/{s['account']}/groups/{s['acct_group']}", who),
                Case(f"section event show {who}", f"/course_sections/{s['section']}/calendar_events/{s['event']}", who)]
    out += [Case("course group show wrong course", f"/courses/999/groups/{s['group']}", "teacher"),
            Case("course group show account group", f"/courses/{s['course']}/groups/{s['acct_group']}", "teacher"),
            Case("section event missing", f"/course_sections/{s['section']}/calendar_events/99999", "teacher"),
            Case("section missing", f"/course_sections/9999/calendar_events/{s['event']}", "teacher")]
    return out

SETS = {"groupshow": groupshow, "redirects": redirects, "conversations": conversations}
