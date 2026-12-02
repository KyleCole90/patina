"""Gate 1 case sets for fuc-tail2, on top of fuc-tail's (and its
predecessor's) sets. Every set has authorized, refused and logged-out
requests."""
import importlib.util, os, sys
_DIR = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
_spec = importlib.util.spec_from_file_location("fuc_tail_cases", os.path.join(_DIR, "fuc-tail", "cases.py"))
_prev = importlib.util.module_from_spec(_spec)
_self = sys.modules.get(__name__)
_spec.loader.exec_module(_prev)
sys.modules["cases"] = _self
Case = _prev.Case
SETS = dict(_prev.SETS)


def teacher_activity(s):
    t, s1, s2, c = s["teacher_id"], s["s1_id"], s["s2_id"], s["course"]
    out = []
    for who in ["teacher", "admin", "sa", "s1", "outsider", None]:
        out += [
            Case(f"ta student s1 {who}", f"/users/{t}/teacher_activity/student/{s1}", who, accept="text/html"),
            Case(f"ta student s2 {who}", f"/users/{t}/teacher_activity/student/{s2}", who, accept="text/html"),
            Case(f"ta course {who}", f"/users/{t}/teacher_activity/course/{c}", who, accept="text/html"),
        ]
    out += [
        Case("ta student missing", f"/users/{t}/teacher_activity/student/999999", "teacher", accept="text/html"),
        Case("ta student not shared", f"/users/{t}/teacher_activity/student/{s['outsider_id']}", "teacher", accept="text/html"),
        Case("ta student self-teacher", f"/users/{s1}/teacher_activity/student/{s2}", "s1", accept="text/html"),
    ]
    return out


YT_ROWS = lambda s: (
    "SELECT id, tag, context_type, context_id, workflow_state, results, delayed_job_id IS NOT NULL FROM progresses ORDER BY id; "
    "SELECT tag, priority, strand, queue FROM delayed_jobs ORDER BY id"
)


def youtube(s):
    c, c2 = s["course"], s["course2"]
    out = []
    for who in ["teacher", "s1", "outsider", None]:
        w = who == "teacher"
        out += [
            Case(f"yt PUT missing scan {who}", f"/api/v1/courses/{c}/youtube_migration/scan/999999", who, "PUT",
                 form={"new_quizzes_scan_status": "completed"}, write=w, rows=YT_ROWS),
            Case(f"yt PUT junk scan {who}", f"/api/v1/courses/{c}/youtube_migration/scan/abc", who, "PUT",
                 json_body={"new_quizzes_scan_status": "failed"}, write=w, rows=YT_ROWS),
            Case(f"yt convert {who}", f"/api/v1/courses/{c}/youtube_migration/convert", who, "POST",
                 json_body={"scan_id": 1, "embed": {"id": 1, "resource_type": "WikiPage", "field": "body", "src": "x"}},
                 write=w, rows=YT_ROWS),
            Case(f"yt PUT flag off {who}", f"/api/v1/courses/{c2}/youtube_migration/scan/1", who, "PUT",
                 form={"new_quizzes_scan_status": "completed"}),
        ]
    out += [
        Case("yt PUT missing course", "/api/v1/courses/999999/youtube_migration/scan/1", "teacher", "PUT",
             form={"new_quizzes_scan_status": "completed"}),
        Case("yt convert missing course", "/api/v1/courses/999999/youtube_migration/convert", "teacher", "POST"),
    ]
    return out


def locks(s):
    c, a = s["course"], s["asg_lock"]
    assets = f"assignment_{a},assignment_{s['asg_open']},assignment_999999,wiki_page_3"
    out = []
    for who in ["s1", "s2", "teacher", "outsider", None]:
        out += [
            Case(f"locks assignments {who}", f"/courses/{c}/locks?assets={assets}", who),
            Case(f"locks assignments xhr {who}", f"/courses/{c}/locks?assets={assets}", who, headers={"X-Requested-With": "XMLHttpRequest"}),
            Case(f"locks html {who}", f"/courses/{c}/locks?assets={assets}", who, accept="text/html"),
            Case(f"locks quiz {who}", f"/courses/{c}/locks?assets=quiz_1", who),
            Case(f"locks empty {who}", f"/courses/{c}/locks?assets=", who),
        ]
    out.append(Case("locks missing course", "/courses/999999/locks?assets=assignment_1", "s1"))
    return out


def web_export(s):
    c = s["course"]
    out = []
    for who in ["teacher", "admin", "s1", "outsider", None]:
        out += [
            Case(f"start_offline_web_export {who}", f"/courses/{c}/start_offline_web_export", who, accept="text/html"),
            Case(f"offline_web_exports {who}", f"/courses/{c}/offline_web_exports", who, accept="text/html"),
        ]
    out.append(Case("start_offline_web_export referer", f"/courses/{c}/start_offline_web_export", "teacher",
                    accept="text/html", headers={"Referer": "http://www.example.com/courses"}))
    return out


def entry_create(s):
    c, g, t, gt = s["course"], s["group"], s["topic"], s["grp_topic"]
    out = []
    for who in ["s1", "teacher", "s2", "outsider", None]:
        w = who is not None
        out += [
            Case(f"course entry create json {who}", f"/courses/{c}/discussion_entries", who, "POST",
                 form={"discussion_entry[discussion_topic_id]": str(t), "discussion_entry[message]": "<p>web reply</p>"},
                 write=w, rows=_prev.ENTRY_ROWS),
            Case(f"course entry create html {who}", f"/courses/{c}/discussion_entries", who, "POST", accept="text/html",
                 form={"discussion_entry[discussion_topic_id]": str(t), "discussion_entry[message]": "<p>web reply</p>"},
                 write=w, rows=_prev.ENTRY_ROWS),
            Case(f"group entry create json {who}", f"/groups/{g}/discussion_entries", who, "POST",
                 form={"discussion_entry[discussion_topic_id]": str(gt), "discussion_entry[message]": "<p>grp reply</p>"},
                 write=w, rows=_prev.ENTRY_ROWS),
        ]
    out.append(Case("course entry create missing topic", f"/courses/{c}/discussion_entries", "s1", "POST",
                    form={"discussion_entry[discussion_topic_id]": "999999", "discussion_entry[message]": "x"}))
    return out


SETS.update({"teacher_activity": teacher_activity, "youtube": youtube, "locks": locks, "web_export": web_export,
             "entry_create": entry_create})
