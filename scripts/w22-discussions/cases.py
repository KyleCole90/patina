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
    upload: tuple = None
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


def entry_writes(s):
    web = f"/courses/{s['course']}/discussion_entries"
    api = f"/api/v1/courses/{s['course']}/discussion_topics"
    live = f"{web}/{s['live_entry']}"
    base = {"discussion_topic_id": s["plain"], "message": "<p>entry</p>"}

    def create(name, who="s1", accept="application/json", **kwargs):
        return Case(name, web, who, "POST", accept=accept, write=True,
                    json_body={"discussion_entry": {**base, **kwargs}})

    return [
        create("web create"),
        create("web create group reply", parent_id=s["child_entry"]),
        create("web create reply", parent_id=s["live_entry"]),
        create("web create deleted parent", parent_id=s["del_entry"]),
        create("web create missing parent", parent_id=999999),
        create("web create reply HTML", accept=HTML, parent_id=s["live_entry"]),
        create("web create missing topic", discussion_topic_id=999999),
        create("web create bad topic HTML", accept=HTML, discussion_topic_id="abc"),
        create("web create announcement", discussion_topic_id=s["ann"]),
        create("web create no topic", discussion_topic_id=None),
        create("web create outsider missing topic", "outsider", discussion_topic_id=999999),
        create("web create outsider", "outsider"),
        create("web create logged out", None),
        create("web create logged out HTML", None, HTML),
        create("web create too long", message=LONG_ENTRY),
        create("web create too long HTML", accept=HTML, message=LONG_ENTRY),
        create("web create nested message", message=["not scalar"]),
        create("web create plaintext", plaintext_message="<&\n> me\n> she\nOK"),
        Case("web create missing param", web, "s1", "POST", write=True, form={}),
        Case("web create missing message", web, "s1", "POST", write=True,
             json_body={"discussion_entry": {"discussion_topic_id": s["plain"]}}),
        Case("web update explicit topic", live, "s1", "PUT", write=True,
             form={"topic_id": s["plain"], "message": "edited"}),
        Case("web update wrong topic", live, "s1", "PUT", write=True,
             form={"topic_id": s["side"], "message": "untouched"}),
        Case("web destroy wrong topic", live, "s1", "DELETE", write=True, form={"topic_id": s["side"]}),
        Case("web update deleted", f"{web}/{s['del_entry']}", "teacher", "PUT", write=True, form={"message": "gone"}),
        Case("web update deleted HTML", f"{web}/{s['del_entry']}", "s1", "PUT", HTML, write=True, form={"message": "gone"}),
        Case("web update forbidden", live, "s2", "PUT", write=True, form={"message": "untouched"}),
        Case("web update plaintext", live, "s1", "PUT", write=True, form={"plaintext_message": "<&\n> he\nOK"}),
        Case("web update invalid HTML", live, "s1", "PUT", HTML, write=True, form={"message": LONG_ENTRY}),
        Case("web entry show", live, "s1", write=True),
        Case("web entry show missing", f"{web}/999999", "s1", write=True),
        Case("web entry show deleted", f"{web}/{s['del_entry']}", "s1", write=True),
        Case("web entry show deleted HTML", f"{web}/{s['del_entry']}", "teacher", accept=HTML, write=True),
        Case("web topic destroy missing", f"/courses/{s['course']}/discussion_topics/999999", "teacher", "DELETE", write=True),
        Case("web topic destroy missing HTML", f"/courses/{s['course']}/discussion_topics/999999", "teacher", "DELETE", HTML, write=True),
        Case("api create missing view", f"{api}/{s['mv_missing']}/entries", "s1", "POST", write=True, form={"message": "missing"}),
        Case("api update plaintext", f"{api}/{s['plain']}/entries/{s['live_entry']}", "s1", "PUT", write=True,
             form={"plaintext_message": "hello, <b>me</b> & you\r\nnext"}),
        Case("api reply", f"{api}/{s['plain']}/entries/{s['live_entry']}/replies", "s1", "POST", write=True, form={"message": "reply"}),
    ]


SETS["entry_writes"] = entry_writes


def stream_writes(s):
    web = f"/courses/{s['course']}/discussion_entries"
    api = f"/api/v1/courses/{s['course']}/discussion_topics"
    text = "Visit www.example.com or https://test.org/a_(b)?x=1&y=2.\n> Quote\n> <&>\n\nOK!"
    cases = [
        Case("web date-like message", f"{web}/{s['flat_parent']}", "s1", accept="application/json", write=True),
        Case("web show JSON", f"{web}/{s['live_entry']}", "s1", accept="application/json", write=True),
        Case("web create quoted urls", web, "s1", "POST", "application/json", write=True,
             form={"discussion_entry[discussion_topic_id]": s["plain"], "discussion_entry[plaintext_message]": text}),
        Case("web update quoted urls", f"{web}/{s['live_entry']}", "s1", "PUT", "application/json", write=True,
             form={"discussion_entry[plaintext_message]": text}),
        Case("api create old", f"{api}/{s['old']}/entries", "s1", "POST", write=True, form={"message": "hello"}),
        Case("api create draft", f"{api}/{s['draft']}/entries", "teacher", "POST", write=True, form={"message": "hello"}),
        Case("api create inactive course", f"/api/v1/courses/{s['course3']}/discussion_topics/{s['unavailable']}/entries",
             "teacher", "POST", write=True, form={"message": "hello"}),
        Case("api create local shard mention", f"{api}/{s['plain']}/entries", "s1", "POST", write=True,
             form={"message": f'<span data-mention="0~{s["s2"]}">name</span>'}),
        Case("api create foreign shard mention", f"{api}/{s['plain']}/entries", "s1", "POST", write=True,
             form={"message": f'<span data-mention="1~{s["s2"]}">name</span>'}),
        Case("group new topic", f"/groups/{s['grp']}/discussion_entries", "s1", "POST", "application/json", write=True,
             form={"discussion_entry[discussion_topic_id]": s["gtopic"], "discussion_entry[message]": "new"}),
        Case("group topic destroy missing", f"/groups/{s['grp']}/discussion_topics/999999", "teacher", "DELETE", HTML, write=True),
    ]
    for topic in ["flat", "side"]:
        path = f"{api}/{s[topic]}/entries/{s[topic + '_parent']}/replies"
        cases.extend(Case(f"api reply {topic} {who}", path, who, "POST", write=True, form={"message": "reply"})
                     for who in ["s1", "outsider", None])
    return cases


SETS["stream_writes"] = stream_writes


def summaries(s):
    api = f"/api/v1/courses/{s['course']}/discussion_topics"
    current = f"{api}/{s['plain']}/summaries"
    feedback = f"{current}/{s['current']}/feedback"
    return [
        Case("summary current", current, "teacher", write=True),
        Case("summary stale", f"{api}/{s['mv_ok']}/summaries", "teacher", write=True),
        Case("summary absent", f"{api}/{s['side']}/summaries", "teacher", write=True),
        Case("summary other teacher", current, "denver", write=True),
        Case("summary student", current, "s1", write=True),
        Case("summary outsider", current, "outsider", write=True),
        Case("summary logged out", current, write=True),
        Case("summary feedback like", feedback, "teacher", "POST", write=True, json_body={"_action": "like"}),
        Case("summary feedback list", feedback, "teacher", "POST", write=True, json_body={"_action": ["like"]}),
        Case("summary feedback integer", feedback, "teacher", "POST", write=True, json_body={"_action": 1}),
        Case("summary feedback student", feedback, "s1", "POST", write=True, json_body={"_action": ["like"]}),
        Case("types nested", f"{api}/update_discussion_types", "teacher", "PUT", write=True,
             json_body={"threaded": [{"id": s["side"]}], "not_threaded": []}),
        Case("types nested array", f"{api}/update_discussion_types", "teacher", "PUT", write=True,
             json_body={"threaded": [[s["side"]]], "not_threaded": []}),
    ]


def editors(s):
    cases = []
    for section, cid, topic in [("courses", s["course"], s["plain"]), ("groups", s["grp"], s["gtopic"])]:
        root = f"/{section}/{cid}/discussion_topics"
        for action in ["new", f"{topic}/edit"]:
            for who in ["teacher", "s1", "outsider", None]:
                cases.append(Case(f"{section} {action} json {who}", f"{root}/{action}", who, accept="application/json", write=True))
            cases.append(Case(f"{section} {action} xhr", f"{root}/{action}", "teacher",
                              headers={"X-Requested-With": "XMLHttpRequest"}, write=True))
            cases.append(Case(f"{section} {action} browser json", f"{root}/{action}", "teacher", write=True))
    root = f"/groups/{s['group2']}/discussion_topics"
    cases.extend([Case("group GP new", f"{root}/new", "teacher", accept=HTML, write=True),
                  Case("group GP edit", f"{root}/{s['group2_topic']}/edit", "teacher", accept=HTML, write=True),
                  Case("group GP new params", f"{root}/new?title=From+Calendar&points_possible=2", "teacher", accept=HTML, write=True)])
    return cases


SETS.update(summaries=summaries, editors=editors, baseline3=lambda s: summaries(s) + editors(s))


def file_links(s):
    root = f"/api/v1/courses/{s['course']}/discussion_topics"
    cases = [Case(f"links read {who}", f"{root}/{s['link_topic']}", who, write=True)
             for who in ("teacher", "s1", "outsider", None)]
    for i, topic in enumerate(s["youtube_topics"]):
        for agent in ["iCanvas", "Mozilla"]:
            cases.append(Case(f"youtube {i} {agent}", f"{root}/{topic}", "teacher",
                              headers={"User-Agent": agent}, write=True))
    for host in ["", "https://example.invalid", "http://localhost:1234", "//example.invalid", "https://canvas.test"]:
        cases.append(Case(f"attachment link {host}", f"{root}/{s['plain']}/entries", "teacher", "POST",
                          form={"message": f'<a href="{host}/files/{s["encoded"]}/download">text</a>'},
                          headers={"X-Canvas-Test-Host": "canvas.test:3000"}, write=True))
    return cases


def topic_validation(s):
    root = f"/api/v1/courses/{s['course']}/discussion_topics"
    gp = f"/api/v1/groups/{s['grp']}/discussion_topics"
    career = f"/api/v1/courses/{s['career']}/discussion_topics"
    cases = []

    def save(name, path=root, tid=None, who="teacher", **params):
        cases.append(Case(name, f"{path}/{tid}" if tid else path, who, "PUT" if tid else "POST", write=True,
                          json_body={"title": "Discussion", "message": "text", **params}))

    for path, tid, typ in [(root, s["plain"], "course"), (gp, s["gtopic"], "group")]:
        for t in [tid, None]:
            suffix = typ + (" update" if t else " create")
            for ids in [[], [s["section"]], [s["other_section"]], [999999]]:
                save(f"sections {ids} {suffix}", path, t, specific_sections=ids)
            save(f"bad anonymous {suffix}", path, t, anonymous_state="bogus")
            save(f"bad group {suffix}", path, t, group_category_id="abc")
    for who in ["teacher", "s1", "outsider", None]:
        save(f"horizon create {who}", career, who=who)
        save(f"horizon edit {who}", career, s["career_topic"], who)
        save(f"announcement pinned {who}", who=who, is_announcement=True, pinned=True)
    save("announcement unpinned", is_announcement=True, pinned=False)
    save("announcement horizon", career, is_announcement=True)
    save("announcement group", is_announcement=True, group_category_id=999999)
    save("immediate lock", published=True, lock_at="2026-05-03T11:00:00Z")
    save("position missing", position_after=999999)
    save("position invalid", tid=s["plain"], position_after="bogus")
    return cases


SETS.update(file_links=file_links, topic_validation=topic_validation)


def topic_pages(s):
    cases = []
    for section, cid, tid in [("courses", s["course"], s["plain"]), ("groups", s["grp"], s["gtopic"])]:
        base = f"/{section}/{cid}"
        root = f"{base}/discussion_topics"
        for who in ("teacher", "s1", "outsider", None):
            for path in ["/announcements", "/discussion_topics", f"/discussion_topics/{tid}", "/discussion_topics/999999"]:
                cases.append(Case(f"json {section} {path} {who}", base + path, who, accept="application/json", write=True))
        for query in ["search_term=pl", "search_term=x", "filter_by=unread&scope=pinned", "scope=locked,unlocked",
                      "only_announcements=1", "scope=unlocked&per_page=1&page=2&order_by=title"]:
            cases.append(Case(f"{section} filter {query}", root + "?" + query, "teacher", accept=HTML, write=True))
        for extra in ["", "/new", f"/{tid}", f"/{tid}.json", f"/{tid}/replies", f"/{tid}/replies.json", f"/{tid}?embed=true"]:
            cases.append(Case(f"{section} format {extra}", root + extra, "teacher", accept="application/xml", write=True))
        for path in [f"/{tid}", "/new", f"/{tid}/edit"]:
            cases.append(Case(f"{section} json xhr {path}", root + path, "teacher", accept="application/json",
                              headers={"X-Requested-With": "XMLHttpRequest"}, write=True))
    for who in ["teacher", "s1"]:
        for kind, cid, tid in [("groups", s["grp"], s["child"]), ("courses", s["course"], s["mod_topic"]),
                               ("courses", s["course"], s["graded"]), ("courses", s["course"], s["sections_topic"])]:
            root = f"/{kind}/{cid}/discussion_topics/{tid}"
            cases.append(Case(f"page locks {kind} {tid} {who}", root, who, accept=HTML, write=True))
    for prefix in ["", "/api/v1"]:
        for name, tid in [("existing", s["mod_root"]), ("new", s["plain"]), ("missing", 999999)]:
            root = f"{prefix}/groups/{s['grp']}/discussion_topics?root_discussion_topic_id={tid}"
            cases.append(Case(f"{prefix} child {name}", root, "teacher", accept=HTML, write=True))
            cases.append(Case(f"{prefix} child options {name}", root + "&headless=1&embed=true&student_id=123&hide_student_names=false&unused=1",
                              "teacher", accept=HTML, write=True))
            cases.append(Case(f"{prefix} child extra {name}", root + "&headless=1&embed=true&student_id=123&hide_student_names=false&session_timezone=Arizona&unused=1",
                              "teacher", accept=HTML, write=True))
    return cases


SETS["topic_pages"] = topic_pages


def participants(s):
    import base64
    import json

    root = f"/api/v1/courses/{s['course']}/discussion_topics"
    group = f"/api/v1/groups/{s['grp']}/discussion_topics"
    cases = []
    for path, key in [(root, "plain"), (root, "draft"), (root, "graded"), (root, "sections_topic"),
                      (root, "ann"), (group, "gtopic"), (group, "child")]:
        for who in ["teacher", "s1", "outsider", None]:
            cases.append(Case(f"messageable {key} {who}", f"{path}/{s[key]}/messageable_users", who, write=True))
    bookmark = json.dumps(["One, Student", s["s1"]], separators=(",", ":")).encode()
    token = base64.urlsafe_b64encode(bookmark).decode().rstrip("=")
    for page in ["first", "2", f"bookmark:{token}"]:
        cases.append(Case(f"users page {page}", f"{root}/{s['plain']}/messageable_users?per_page=1&page={page}",
                          "teacher", write=True))
    for context, cid, key in [("courses", s["course"], "deleted_topic"), ("groups", s["grp"], "deleted_group")]:
        for who in ["teacher", "s1", None]:
            cases.append(Case(f"insights deleted {context} {who}", f"/{context}/{cid}/discussion_topics/{s[key]}/insights",
                              who, accept=HTML, write=True))
    return cases


def uploads(s):
    root = f"/api/v1/courses/{s['course']}/discussion_topics"
    cases = []
    for topic in ("plain", "graded"):
        url = f"{root}/{s[topic]}/entries"
        cases.append(Case(f"entry {topic} text", url, "s1", "POST", form={"message": "Text"}, write=True))
        for name, mime, length in [("large.txt", "text/plain", 4096), ("attachment", "text/plain", 35),
                                   ("record.txt", "application/x-unknown", 35), ("upload", "application/zip", 30)]:
            cases.append(Case(f"upload {topic} {name}", url, "s1", "POST", write=True,
                              upload=(name, mime, b"X" * length)))
        for who in ["outsider", None]:
            cases.append(Case(f"upload {topic} {who}", url, who, "POST", write=True,
                              upload=("data.txt", "text/plain", b"x" * 1200)))
    return cases


def deletes(s):
    root = f"/api/v1/courses/{s['course']}/discussion_topics"
    return [Case(f"delete {name} {who}", f"{root}/{s[name]}", who, "DELETE", write=True)
            for name in ["untitled", "mod_topic", "mod_root", "gr2"]
            for who in ["s1", "outsider", None, "teacher"]]


SETS.update(participants=participants, uploads=uploads, deletes=deletes)
def edges(s):
    root = f"/courses/{s['course']}/discussion_topics"
    group = f"/groups/{s['grp']}/discussion_topics"
    api = "/api/v1" + root
    web = f"/courses/{s['course']}/discussion_entries/{s['live_entry']}"
    live = f"{api}/{s['plain']}/entries/{s['live_entry']}"
    cases = [
        Case("group media entry", f"/api/v1{group}/{s['gtopic']}/entries", "teacher", "POST", write=True,
             form={"message": '<a class="instructure_inline_media_comment" id="media_comment_m-123" href="/media_objects/m-123">Media</a>'}),
        Case("entry nil body", f"{api}/{s['plain']}/entries", "s1", "POST", form={}, write=True),
        Case("malformed materialized view int", f"{api}/{s['mv_bad']}/view", "teacher", write=True),
        Case("malformed materialized view str", f"{api}/{s['mv_bad']}/view", "teacher", headers=SIDS, write=True),
        Case("delete child entry", f"/api/v1{group}/{s['child']}/entries/{s['child_entry']}", "teacher", "DELETE", write=True),
        Case("delete graded entry", f"{api}/{s['graded']}/entries/{s['graded_entry']}", "teacher", "DELETE", write=True),
        Case("delete graded entry author", f"{api}/{s['graded']}/entries/{s['graded_entry']}", "s2", "DELETE", write=True),
        Case("second graded upload", f"{api}/{s['graded']}/entries", "s2", "POST", upload=("hello.txt", "text/plain", b"hello"), write=True),
    ]
    for path, tid in [(root, s["draft"]), (group, s["group_draft"])]:
        for accept in [HTML, "application/json", "application/xml"]:
            cases.append(Case(f"unreadable {tid} {accept[:16]}", f"{path}/{tid}", "s1", accept=accept, write=True))
    for who in ["teacher", "s1", "outsider", None]:
        cases.append(Case(f"section edit {who}", f"{root}/{s['sections_topic']}/edit", who, accept=HTML, write=True))
        cases.append(Case(f"graded edit {who}", f"{root}/{s['graded']}/edit", who, accept=HTML, write=True))
    for path in [web, live]:
        for att in [None, "", {}, {"uploaded_data": ""}, {"filename": "x"}]:
            cases.append(Case(f"update att {path[:5]} {att}", path, "s1", "PUT", write=True,
                              json_body={"attachment": att, "message": "edit"}))
    return cases


SETS["edges"] = edges

def publishing(s):
    root = f"/api/v1/courses/{s['course']}/discussion_topics"
    cases = [Case(f"delete graded {who}", f"{root}/{s['graded']}", who, "DELETE", write=True)
             for who in ["teacher", "s1", "outsider", None]]
    for who in ["teacher", "s1", "outsider", None]:
        cases.append(Case(f"observer alert {who}", f"/api/v1/courses/{s['course3']}/discussion_topics", who, "POST",
                          json_body={"title": "News", "message": "Now", "is_announcement": True}, write=True))
    for key in ["ann", "delayed", "plain", "mod_topic", "sections_topic"]:
        for attr, value in [("message", "Changed"), ("delayed_post_at", ""), ("lock_at", "2026-05-03T12:00:00Z")]:
            cases.append(Case(f"publish {key} {attr}", f"{root}/{s[key]}", "teacher", "PUT",
                              json_body={attr: value}, write=True))
    for params in ({"title": "Changed"}, {"title": "Changed", "message": "Edited"},
                   {"specific_sections": [s["section"]]}, {"title": "Locked", "lock_at": "2026-05-03T00:00:00Z"}):
        cases.append(Case(f"edit announcement {params}", f"{root}/{s['ann']}", "teacher", "PUT", json_body=params, write=True))
    return cases


SETS["publishing"] = publishing

def additional(s):
    course = f"/courses/{s['legacy']}"
    root = f"/api/v1/courses/{s['course']}/discussion_topics"
    cases = [
        Case("legacy announcements", f"{course}/announcements", "teacher", accept=HTML, write=True),
        Case("legacy discussion feed", f"{course}/discussion_topics", "teacher", accept=HTML, write=True),
        Case("course child edit", f"{course}/discussion_topics/{s['misplaced']}/edit", "teacher", accept=HTML, write=True),
        Case("group child edit", f"/groups/{s['grp']}/discussion_topics/{s['child']}/edit", "teacher", accept=HTML, write=True),
    ]
    for key, values in (("attachment", [None, "", False, {}, "bogus"]),
                        ("assignment", [None, "", False, [], "bogus"])):
        for value in values:
            for tid in [None, s["plain"]]:
                cases.append(Case(f"invalid {tid} {key} {value}", f"{root}/{tid}" if tid else root, "teacher",
                                  "PUT" if tid else "POST", write=True, json_body={"title": "Topic", key: value}))
    for extra in ({"is_announcement": True}, {"anonymous_state": "full_anonymity"}, {"specific_sections": [s["section"]]}):
        cases.append(Case(f"assignment with {extra}", root, "teacher", "POST", write=True,
                          json_body={"title": "Testing", "assignment": {"set_assignment": True}, **extra}))
    return cases


SETS["additional"] = additional



def access(s):
    course = f"/courses/{s['course']}"
    public = f"/courses/{s['public_course']}/discussion_topics"
    cases = [
        Case("anonymous public missing", f"{public}/999999", None, accept=HTML, write=True),
        Case("anonymous public deleted", f"{public}/{s['public_deleted']}", None, accept=HTML, write=True),
        Case("anonymous public topic", f"{public}/{s['public_topic']}", None, accept=HTML, write=True),
        Case("future enrollment", f"/courses/{s['future']}/discussion_topics", "s1", accept=HTML, write=True),
    ]
    for path in ["discussion_topics", "announcements", "discussion_topics/new"]:
        for h, v in [("User-Agent", "Word/16.0"), ("Referer", "https://example.org/home")]:
            cases.append(Case(f"denied {path} {h}", f"{course}/{path}", "outsider", accept=HTML, headers={h: v}, write=True))
    return cases


SETS["access"] = access


def attachment_params(s):
    web = f"/courses/{s['course']}/discussion_entries"
    api = f"/api/v1/courses/{s['course']}/discussion_topics/{s['plain']}/entries"
    cases = []
    for value in [None, False, {}, "bogus", 3, ["a"], {"uploaded_data": "bogus"}]:
        for path, method in [(api, "POST"), (web, "POST"), (web + f"/{s['live_entry']}", "PUT")]:
            entry = {"message": "Entry", "discussion_topic_id": s["plain"]}
            body = entry if path == api else {"discussion_entry": entry}
            cases.append(Case(f"attachment {value} {'API' if path == api else 'web'} {method}", path,
                              "s1", method, write=True, json_body={**body, "attachment": value}))
    return cases


SETS["attachment_params"] = attachment_params

def grading_scheme(s):
    edit = f"/courses/{s['mastery']}/discussion_topics/{s['mastery_topic']}/edit"
    return [Case(f"mastery editor {who}", edit, who, accept=HTML, write=True)
            for who in ("teacher", "s1", "outsider", None)]


SETS["grading_scheme"] = grading_scheme
SETS["wave23"] = lambda s: [c for batch in (entry_writes, stream_writes, summaries, editors, file_links,
                                          topic_validation, topic_pages, participants, uploads, deletes, edges,
                                          publishing, additional, access, attachment_params, grading_scheme)
                            for c in batch(s)]
