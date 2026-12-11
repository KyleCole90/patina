"""Gate 1 cases for w22 discussions (slot 12)."""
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


HTML = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"


SIDS = {"Accept": "application/json+canvas-string-ids, application/json"}
LONG_TOPIC = "<p>" + "a" * 512000 + "</p>"
LONG_ENTRY = "<p>" + "b" * 66000 + "</p>"


def batch1(s):
    c, g = s["course"], s["grp"]
    api = f"/api/v1/courses/{c}"
    return [
        # materialized view
        Case("view missing mv teacher", f"{api}/discussion_topics/{s['mv_missing']}/view", "teacher", write=True),
        Case("view blank mv s1", f"{api}/discussion_topics/{s['mv_blank']}/view", "s1", write=True),
        Case("view bad json string ids", f"{api}/discussion_topics/{s['mv_bad']}/view", "teacher", headers=SIDS),
        Case("view bad json int ids", f"{api}/discussion_topics/{s['mv_bad']}/view", "teacher", write=True),
        Case("view ok", f"{api}/discussion_topics/{s['mv_ok']}/view", "s1", write=True),
        Case("view missing mv outsider", f"{api}/discussion_topics/{s['mv_missing']}/view", "outsider", write=True),
        # message length validations
        Case("topic create too long", f"{api}/discussion_topics", "teacher", "POST", write=True,
             form={"title": "Long", "message": LONG_TOPIC}),
        Case("topic update too long", f"{api}/discussion_topics/{s['plain']}", "teacher", "PUT", write=True,
             form={"message": LONG_TOPIC}),
        Case("entry create too long", f"{api}/discussion_topics/{s['plain']}/entries", "s1", "POST", write=True,
             form={"message": LONG_ENTRY}),
        Case("reply too long", f"{api}/discussion_topics/{s['plain']}/entries/{s['live_entry']}/replies", "s1", "POST", write=True,
             form={"message": LONG_ENTRY}),
        Case("entry update too long", f"{api}/discussion_topics/{s['plain']}/entries/{s['live_entry']}", "s1", "PUT", write=True,
             form={"message": LONG_ENTRY}),
        Case("web entry update too long json", f"/courses/{c}/discussion_entries/{s['live_entry']}", "s1", "PUT", write=True,
             form={"discussion_entry[message]": LONG_ENTRY}),
        Case("web entry update too long html", f"/courses/{c}/discussion_entries/{s['live_entry']}", "s1", "PUT", write=True,
             accept=HTML, form={"discussion_entry[message]": LONG_ENTRY}),
        # insights notes
        Case("insight notes too long", f"{api}/discussion_topics/{s['ins_topic']}/insights/entries/{s['ins_entry']}", "teacher", "PUT", write=True,
             form={"relevance_human_feedback_action": "like", "relevance_human_feedback_notes": "n" * 1100}),
        Case("insight notes ok", f"{api}/discussion_topics/{s['ins_topic']}/insights/entries/{s['ins_entry']}", "teacher", "PUT", write=True,
             form={"relevance_human_feedback_action": "like", "relevance_human_feedback_notes": "fine"}),
        # update_discussion_types
        Case("types missing not_threaded", f"{api}/discussion_topics/update_discussion_types", "teacher", "PUT", write=True,
             json_body={"threaded": [str(s["side"])]}),
        Case("types scalar not_threaded", f"{api}/discussion_topics/update_discussion_types", "teacher", "PUT", write=True,
             json_body={"threaded": [str(s["side"])], "not_threaded": "12"}),
        Case("types both", f"{api}/discussion_topics/update_discussion_types", "teacher", "PUT", write=True,
             json_body={"threaded": [str(s["side"])], "not_threaded": []}),
        Case("types s1 unauth", f"{api}/discussion_topics/update_discussion_types", "s1", "PUT", write=True,
             json_body={"threaded": [str(s["side"])]}),
        # module actions
        Case("read_all s1 modules", f"{api}/discussion_topics/read_all", "s1", "PUT", write=True),
        Case("read_all group s1 modules", f"/api/v1/groups/{g}/discussion_topics/read_all", "s1", "PUT", write=True),
        Case("read_all teacher", f"{api}/discussion_topics/read_all", "teacher", "PUT", write=True),
        Case("entry create two module items", f"{api}/discussion_topics/{s['mod_topic']}/entries", "s1", "POST", write=True,
             form={"message": "<p>hi</p>"}),
        Case("group child entry root module", f"/api/v1/groups/{g}/discussion_topics/{s['child']}/entries", "s1", "POST", write=True,
             form={"message": "<p>hi group</p>"}),
        # dates
        Case("topic create midnight lock utc", f"{api}/discussion_topics", "teacher", "POST", write=True,
             form={"title": "Mid", "lock_at": "2026-06-01T00:00:00Z", "delayed_post_at": "2026-05-20T10:00:00-06:00", "published": "true"}),
        Case("topic create denver zoneless", f"{api}/discussion_topics", "denver", "POST", write=True,
             form={"title": "Den", "lock_at": "2026-06-01 00:00", "todo_date": "2026-06-02 08:30"}),
        Case("topic update midnight lock", f"{api}/discussion_topics/{s['plain']}", "teacher", "PUT", write=True,
             form={"lock_at": "2026-06-01T00:00:00Z"}),
        Case("entry create denver", f"{api}/discussion_topics/{s['plain']}/entries", "denver", "POST", write=True,
             form={"message": "<p>from denver</p>"}),
        Case("reply create denver", f"{api}/discussion_topics/{s['plain']}/entries/{s['live_entry']}/replies", "denver", "POST", write=True,
             form={"message": "<p>reply denver</p>"}),
        Case("topic update denver dates", f"{api}/discussion_topics/{s['plain']}", "denver", "PUT", write=True,
             form={"lock_at": "June 3 2026", "delayed_post_at": "garbage"}),
        # web destroy
        Case("web destroy announcement html", f"/courses/{c}/discussion_topics/{s['ann']}", "teacher", "DELETE", write=True, accept=HTML),
        Case("web destroy att topic json", f"/courses/{c}/discussion_topics/{s['att_topic']}", "teacher", "DELETE", write=True),
        Case("web destroy gc topic json", f"/courses/{c}/discussion_topics/{s['gc_topic']}", "teacher", "DELETE", write=True),
        Case("web destroy missing html", f"/courses/{c}/discussion_topics/999999", "teacher", "DELETE", write=True, accept=HTML),
        Case("web destroy s1 unauth json", f"/courses/{c}/discussion_topics/{s['plain']}", "s1", "DELETE", write=True),
        Case("web entry destroy missing html", f"/courses/{c}/discussion_entries/999999", "teacher", "DELETE", write=True, accept=HTML),
        Case("web entry destroy no context", f"/courses/999999/discussion_entries/{s['live_entry']}", "teacher", "DELETE", write=True, accept=HTML),
        # deleted entry show
        Case("web entry show deleted html", f"/courses/{c}/discussion_entries/{s['del_entry']}", "teacher", write=True, accept=HTML),
        Case("web entry show deleted json", f"/courses/{c}/discussion_entries/{s['del_entry']}", "s1", write=True),
        Case("web entry show live json", f"/courses/{c}/discussion_entries/{s['live_entry']}", "s1"),
        Case("group a11y scan", f"/api/v1/groups/{g}/discussion_topics/{s['gtopic']}/accessibility/scan", "teacher", "POST", write=True),
        # account announcements
        Case("account announcements index", f"/accounts/{s['root']}/announcements", "teacher", write=True, accept=HTML),
        Case("account announcements show", f"/accounts/{s['root']}/announcements/5", "teacher", write=True, accept=HTML),
        Case("account announcements index s1", f"/accounts/{s['root']}/announcements", "s1", accept=HTML),
        Case("account announcements show logged out", f"/accounts/{s['root']}/announcements/5", None, accept=HTML),
    ]


def batch2(s):
    c2 = s["course2"]
    return [
        Case("edit page due time + gps", f"/courses/{c2}/discussion_topics/{s['c2_topic']}/edit", "teacher", accept=HTML),
        Case("new page due time + gps", f"/courses/{c2}/discussion_topics/new", "teacher", accept=HTML),
        Case("new announcement c2", f"/courses/{c2}/discussion_topics/new?is_announcement=true", "teacher", accept=HTML),
        # require_initial_post entry destroys
        Case("rip destroy only entry", f"/api/v1/courses/{s['course']}/discussion_topics/{s['rip']}/entries/{s['rip_entry']}", "s2", "DELETE", write=True),
        Case("rip destroy one of two", f"/api/v1/courses/{s['course']}/discussion_topics/{s['rip']}/entries/{s['rip_entry1']}", "s1", "DELETE", write=True),
        Case("rip destroy by teacher", f"/api/v1/courses/{s['course']}/discussion_topics/{s['rip']}/entries/{s['rip_entry']}", "teacher", "DELETE", write=True),
        # entry saves: module action, child topic touch
        Case("mod entry update", f"/api/v1/courses/{s['course']}/discussion_topics/{s['mod2']}/entries/{s['mod2_entry']}", "s2", "PUT", write=True,
             form={"message": "<p>edited</p>"}),
        Case("mod entry destroy", f"/api/v1/courses/{s['course']}/discussion_topics/{s['mod2']}/entries/{s['mod2_entry']}", "s2", "DELETE", write=True),
        Case("child entry update", f"/api/v1/groups/{s['grp']}/discussion_topics/{s['child']}/entries/{s['child_entry']}", "s1", "PUT", write=True,
             form={"message": "<p>edited child</p>"}),
        Case("web rip entry destroy", f"/courses/{s['course']}/discussion_entries/{s['rip_entry']}", "s2", "DELETE", write=True),
        Case("unpublished course topic create", f"/api/v1/courses/{s['course3']}/discussion_topics", "teacher", "POST", write=True,
             form={"title": "C3 Topic", "message": "<p>c3</p>", "published": "true"}),
        Case("usage rights topic create", f"/api/v1/courses/{s['course2']}/discussion_topics", "teacher", "POST", write=True,
             form={"title": "UR Topic", "message": "<p>u</p>", "published": "true"}),
        Case("usage rights topic update", f"/api/v1/courses/{s['course2']}/discussion_topics/{s['c2_topic']}", "teacher", "PUT", write=True,
             form={"title": "UR Renamed"}),
        Case("usage rights att topic update", f"/api/v1/courses/{s['course2']}/discussion_topics/{s['c2_att_topic']}", "teacher", "PUT", write=True,
             form={"title": "UR Att Renamed"}),
        Case("root topic destroy s1", f"/api/v1/courses/{s['course']}/discussion_topics/{s['gr2']}", "s1", "DELETE", write=True),
        Case("root topic destroy", f"/api/v1/courses/{s['course']}/discussion_topics/{s['gr2']}", "teacher", "DELETE", write=True),
        Case("root topic web destroy", f"/courses/{s['course']}/discussion_topics/{s['gr2']}", "teacher", "DELETE", write=True, accept=HTML),
        # lock_all_announcements and untitled announcements
        Case("lock all ann create", f"/api/v1/courses/{c2}/discussion_topics", "teacher", "POST", write=True,
             form={"title": "New Ann", "message": "<p>n</p>", "is_announcement": "true"}),
        Case("lock all ann update", f"/api/v1/courses/{c2}/discussion_topics/{s['c2_ann_u']}", "teacher", "PUT", write=True,
             form={"allow_rating": "true", "locked": "false"}),
        Case("lock all ann destroy", f"/api/v1/courses/{c2}/discussion_topics/{s['c2_ann_d']}", "teacher", "DELETE", write=True),
        Case("lock all ann web destroy", f"/courses/{c2}/discussion_topics/{s['c2_ann_web']}", "teacher", "DELETE", write=True, accept=HTML),
        Case("untitled ann destroy", f"/api/v1/courses/{s['course']}/discussion_topics/{s['untitled']}", "teacher", "DELETE", write=True),
    ]


SETS = {"batch1": batch1, "batch2": batch2}
