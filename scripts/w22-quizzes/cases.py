"""Gate 1 cases for w22-quizzes. Each set takes the seed's JSON."""
from dataclasses import dataclass, field


@dataclass
class Case:
    name: str
    path: str
    who: str = None
    token: str = None
    method: str = "GET"
    accept: str = "application/json, text/javascript, */*; q=0.01"
    headers: dict = field(default_factory=dict)
    form: dict = None
    json_body: object = None
    write: bool = False
    rows: object = None
    before: tuple = ()


HTML = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"
WHO = ("t", "s", "o", None)


def ams(s):
    c, q = s["ams"], s["amsq"]
    out = []
    for who in WHO:
        out.append(Case(f"index {who}", f"/courses/{c}/quizzes", who=who, accept=HTML))
        out.append(Case(f"show {who}", f"/courses/{c}/quizzes/{q}", who=who, accept=HTML))
    out.append(Case("show missing quiz t", f"/courses/{c}/quizzes/999999", who="t", accept=HTML))
    out.append(Case("show deleted-id s", f"/courses/{c}/quizzes/0", who="s", accept=HTML))
    return out


def rubrics(s):
    c = s["er"]
    out = []
    for who in ("t", "s"):
        for k in ("erq", "erq2", "erp"):
            out.append(Case(f"show {k} {who}", f"/courses/{c}/quizzes/{s[k]}", who=who, accept=HTML))
    return out


DESTROY_ROWS = ("SELECT id, workflow_state FROM content_tags ORDER BY id; "
                "SELECT id, workflow_state FROM quizzes ORDER BY id; "
                "SELECT id, workflow_state FROM assignments ORDER BY id")


def destroy(s):
    c = s["d"]
    out = []
    for k in ("dprac", "dgr", "dsub", "dcr", "dlti"):
        out.append(Case(f"api delete {k}", f"/api/v1/courses/{c}/quizzes/{s[k]}", who="t", method="DELETE",
                        write=True, rows=DESTROY_ROWS))
        out.append(Case(f"web delete {k}", f"/courses/{c}/quizzes/{s[k]}", who="t", method="DELETE",
                        accept=HTML, form={"_method": "DELETE"}, write=True, rows=DESTROY_ROWS))
    out.append(Case("web delete dprac json", f"/courses/{c}/quizzes/{s['dprac']}.json", who="t", method="DELETE",
                    write=True, rows=DESTROY_ROWS))
    out.append(Case("api delete dprac s", f"/api/v1/courses/{c}/quizzes/{s['dprac']}", who="s", method="DELETE",
                    write=True, rows=DESTROY_ROWS))
    return out


def graded(s):
    c, q, qs = s["g"], s["gq"], s["gs"]
    rows = "SELECT id, workflow_state, submission_data FROM quiz_submissions ORDER BY id; SELECT count(*) FROM quiz_submission_snapshots"
    return [
        Case("api complete graded data", f"/api/v1/courses/{c}/quizzes/{q}/submissions/{qs}/complete", who="s",
             method="POST", json_body={"attempt": s["gs_att"], "validation_token": s["gs_tok"]}, write=True, rows=rows),
        Case("show graded data s", f"/courses/{c}/quizzes/{q}", who="s", accept=HTML, write=True, rows=rows),
        Case("api submissions graded data s", f"/api/v1/courses/{c}/quizzes/{q}/submissions", who="s", write=True,
             rows=rows),
    ]


def respoff(s):
    """The Respondus plugin off: the middleware passes through to Rails' router."""
    body = '<?xml version="1.0"?><env:Envelope xmlns:env="http://schemas.xmlsoap.org/soap/envelope/"><env:Body/></env:Envelope>'
    out = []
    for who in ("t", None):
        for m in ("GET", "POST"):
            out.append(Case(f"{m} soap {who}", "/api/respondus/soap", who=who, method=m, accept=HTML,
                            headers={"Content-Type": "text/xml"} if m == "POST" else {}))
        out.append(Case(f"POST soap xml {who}", "/api/respondus/soap", who=who, method="POST", accept="text/xml",
                        headers={"Content-Type": "text/xml; charset=utf-8"}, form=None))
    out.append(Case("GET soap xhr", "/api/respondus/soap", who="t",
                    headers={"X-Requested-With": "XMLHttpRequest"}))
    return out


def polls(s):
    p, ai = s["poll"], s["ai"]
    out = []
    for raw in (str(p), "abc", f"{p}abc", "%20" + str(p), f"0~{p}", f"1~{p}", "-1", "99999999999999999999", "0"):
        out.append(Case(f"poll show {raw}", f"/api/v1/polls/{raw}", who="t"))
        out.append(Case(f"poll choices {raw}", f"/api/v1/polls/{raw}/poll_choices", who="t"))
        out.append(Case(f"poll sessions {raw}", f"/api/v1/polls/{raw}/poll_sessions", who="t"))
    for raw in ("abc", f"{p}x"):
        out.append(Case(f"poll session create course {raw}", f"/api/v1/polls/{p}/poll_sessions", who="t", method="POST",
                        json_body={"poll_sessions": [{"course_id": raw}]}, write=True,
                        rows="SELECT count(*) FROM polling_poll_sessions"))
    for raw in (str(ai), f"sis_course_id:{s['ai_sis']}", "abc", f"{ai}abc", "sis_course_id:nope"):
        out.append(Case(f"ai index {raw}", f"/api/v1/courses/{raw}/ai_experiences", who="t"))
        out.append(Case(f"ai index json {raw}", f"/courses/{raw}/ai_experiences", who="t"))
        out.append(Case(f"ai index html {raw}", f"/courses/{raw}/ai_experiences", who="t", accept=HTML))
    return out


def take(s):
    c, q = s["tk"], s["tq"]
    rows = f"SELECT quiz_data FROM quiz_submissions WHERE quiz_id = {q}"
    return [
        Case("api start s", f"/api/v1/courses/{c}/quizzes/{q}/submissions", who="s", method="POST", json_body={},
             write=True, rows=rows),
        Case("web take s", f"/courses/{c}/quizzes/{q}/take", who="s", method="POST", accept=HTML, form={},
             write=True, rows=rows),
        Case("preview t", f"/courses/{c}/quizzes/{q}/take?preview=1", who="t", method="POST", accept=HTML, form={},
             write=True, rows=f"SELECT quiz_data FROM quiz_submissions WHERE quiz_id = {q} AND user_id IS NULL"),
    ]


SETS = {"polls": polls, "respoff": respoff, "ams": ams, "rubrics": rubrics, "destroy": destroy, "graded": graded, "take": take}
SETS["all"] = lambda s: polls(s) + respoff(s) + ams(s) + rubrics(s) + destroy(s) + graded(s) + take(s)


def public(s):
    base = f"/courses/{s['public']}/quizzes"
    out = [Case(f"anonymous {k}", f"{base}/{s[k]}", accept=HTML, write=True) for k in
           ("default", "assignment", "practice_quiz", "survey", "graded_survey", "draft", "deleted",
            "restricted", "locked", "sequential")]
    out.extend(Case(f"anonymous {suffix}", f"{base}/{s['assignment']}{suffix}", accept=HTML, write=True)
               for suffix in (".html", "?force_user=1", "?headless=1", "?persist_headless=true", "?preview=1"))
    out.extend(Case(f"anonymous missing {raw}", f"{base}/{raw}", accept=HTML, write=True)
               for raw in ("abc", "999999999"))
    out.append(Case("anonymous private", f"/courses/{s['private']}/quizzes/{s['private_quiz']}", accept=HTML, write=True))
    for who in ("t", "s", "o"):
        out.append(Case(f"published {who}", f"{base}/{s['assignment']}", who=who, accept=HTML, write=True))
        out.append(Case(f"draft {who}", f"{base}/{s['draft']}", who=who, accept=HTML, write=True))
    out.append(Case("teacher preview before take", f"{base}/{s['assignment']}?preview=1", who="t", accept=HTML, write=True))
    return out


SETS["public"] = public


def preview(s):
    base = f"/courses/{s['public']}/quizzes/{s['assignment']}"
    return [Case(f"{action} preview {who}", f"{base}/{action}?preview=1", who=who, accept=HTML, write=True)
            for action in ("submission_versions", "submission_html") for who in WHO]


SETS["preview"] = preview


def moderate(s):
    path = f"/courses/{s['course']}/quizzes/{s['quiz']}/moderate"
    out = [Case(f"moderate {who}", path, who=who, accept=HTML, write=True) for who in WHO]
    out.extend(Case(f"moderate {query}", f"{path}?{query}", who="t", accept=HTML, write=True)
               for query in ("page=2", "page=3", "page=2&search_term=Learner", "search_term=049"))
    return out


SETS["moderate"] = moderate


def questions(s):
    base = f"/courses/{s['course']}/quizzes/{s['quiz']}/take"
    simple = f"/courses/{s['course']}/quizzes/{s['preview']}/take"
    out = [Case(f"mixed {who}", base, who=who, accept=HTML, write=True) for who in WHO]
    out.extend(Case(f"question {i}", f"{base}/questions/{qid}", who="s", accept=HTML, write=True)
               for i, qid in enumerate(s["ids"]))
    out.extend(Case(f"simple {query}", f"{simple}?{query}", who="s", accept=HTML, write=True)
               for query in ("force_user=1", "persist_headless=1", "headless=1", "persist_headless=false",
                             "fixup_quiz_math_questions=1"))
    return out


SETS["questions"] = questions


def banks(s):
    out = []
    for scope in (f"courses/{s['course']}", f"accounts/{s['root']}", f"users/{s['t']}"):
        base = f"/{scope}/question_banks?managed=1&include_bookmarked=1&inherited=1"
        out.extend(Case(f"managed {scope} {who}", base, who=who, accept=HTML, write=True) for who in WHO)
        out.append(Case(f"managed JSON {scope}", base, who="t", write=True))
    return out


SETS["banks"] = banks


def history(s):
    base = f"/courses/{s['course']}/quizzes/{s['quiz']}"
    out = []
    for key in ("anonymous", "student"):
        path = f"{base}/history?quiz_submission_id={s[key]}&u_index=7"
        out.extend(Case(f"history {key} {who}", path, who=who, accept=HTML, write=True) for who in WHO)
        out.append(Case(f"hidden {key}", path + "&hide_student_name=1", who="t", accept=HTML, write=True))
    out.append(Case("results student", base, who="s", accept=HTML, write=True))
    return out


SETS["history"] = history


def menu(s):
    return [Case(f"quiz menu {kind} {who}", f"/courses/{s['course']}/quizzes/{s[kind]}",
                 who=who, accept=HTML, write=True)
            for kind in ("quiz", "practice") for who in WHO]


SETS["menu"] = menu

def participants(s):
    base = f"/courses/{s['public']}/quizzes"
    path = f"{base}/{s['practice_quiz']}"
    def step(name, suffix, who=None, data=None, before=()):
        return Case(name, path + suffix, who=who, method="POST" if data is not None else "GET",
                    form=data, accept=HTML, before=before, write=True)
    show = step("show", "")
    take = step("start", "/take", data={})
    preview = step("preview", "/take?preview=1", "t", {})
    return [
        take, step("guest take after show", "/take", data={}, before=(show,)),
        step("guest attempt", "/take", before=(show, take)),
        step("guest continue", "/take", data={}, before=(show, take)),
        step("guest turn in", "/submissions", data={"attempt": "1"}, before=(show, take)),
        step("guest direct turn in", "/submissions", data={"attempt": "1"}),
        step("guest direct with code", "/submissions", data={"attempt": "1"}, before=(show,)),
        step("preview turn in", "/submissions?preview=1", "t", {"attempt": "1"}, (preview,)),
        step("direct preview", "/submissions?preview=1", "t", {"attempt": "1"}),
        step("direct student", "/submissions", "s", {"attempt": "1"}),
        Case("settings only", f"{base}/{s['survey']}/submissions", who="s", method="POST",
             form={"attempt": "1", "validation_token": s["settings_token"]}, accept=HTML, write=True),
        Case("graded guest", f"{base}/{s['assignment']}/submissions", method="POST",
             form={"attempt": "1"}, accept=HTML, write=True),
    ]


SETS["participants"] = participants


def editor(s):
    base = f"/courses/{s['course']}/quizzes/{s['quiz']}"
    repair = "?fixup_quiz_math_questions=1"
    out = [Case(f"edit {suffix} {who}", f"{base}/edit{suffix}", who=who, accept=HTML, write=True)
           for suffix in ("", "?title=New&due_at=2026-05-10T02:00:00Z&assignment_group_id=" + str(s["group"]), repair)
           for who in ("t", "s")]
    out.append(Case("editor calculated", f"/courses/{s['course']}/quizzes/{s['calc']}/edit", "t", accept=HTML, write=True))
    out.append(Case("editor equations", f"/courses/{s['course']}/quizzes/{s['equations']}/edit", "t", accept=HTML, write=True))
    out.append(Case("repair take", base + "/take" + repair, "s", accept=HTML, write=True))
    out.extend(Case(f"repair bank {who}", f"/courses/{s['course']}/question_banks/{s['bank']}{repair}", who, accept=HTML, write=True)
               for who in ("t", "s", "o", None))
    return out


def dates(s):
    return [Case(f"dates {key} {who}", f"/courses/{s['course']}/quizzes/{s[key]}", who, accept=HTML, write=True)
            for key in ("module", "tag", "limited") for who in ("t", "l", "s", "o", None)]


SETS.update(editor=editor, dates=dates)


def changes(s):
    base = f"/courses/{s['course']}/quizzes"
    out = []
    for key in ("bank1", "bank2"):
        path = base + "/" + str(s[key])
        out.extend([
            Case(f"{key} web", path + "/take", "s", method="POST", form={}, accept=HTML, write=True),
            Case(f"{key} api", "/api/v1" + path + "/submissions", "s", method="POST", json_body={}, write=True),
            Case(f"{key} preview", path + "/take?preview=1", "t", method="POST", form={}, accept=HTML, write=True),
        ])
    def write(name, key, data, who="t", api=False):
        path = ("/api/v1" if api else "") + base + ("/" + str(s[key]) if key else "")
        return Case(name, path, who, method="PUT" if key else "POST", json_body=data, write=True)
    for due in ("2026-02-01T12:00:00Z", "2026-05-14T12:00:00Z"):
        for key in ("graded", None):
            out.append(write(f"period {due} {key}", key, {"quiz": {"quiz_type": "assignment", "title": "Changed", "due_at": due}}))
            out.append(write(f"overrides {due} {key}", key, {"quiz": {"title": "Changed", "quiz_type": "practice_quiz",
                             "assignment_overrides": [{"course_section_id": s["section"], "due_at": due}]}}))
    out.extend([
        write("hide from gradebook", "graded", {"quiz": {"title": "Hidden"}, "suppress_assignment": "1"}),
        write("published change", "quiz", {"quiz": {"title": "Updated", "all_dates": []}}),
        write("increase duration", "started", {"quiz": {"time_limit": 20}}),
        write("decrease duration", "started", {"quiz": {"time_limit": 5}}),
        write("forbidden", "graded", {"quiz": {"title": "Forbidden"}}, "s"),
        write("logged out", "quiz", {"quiz": {"title": "Forbidden"}}, None),
    ])
    for action in ("publish", "unpublish"):
        out.append(Case(action + " completed", base + "/" + action, "t", method="POST",
                        json_body={"quizzes": [s["quiz"]]}, write=True))
    for version in (s["first"], None):
        data = {f"question_score_{s['qid']}": "1"}
        if version:
            data["submission_version_number"] = str(version)
        out.append(Case(f"rescore {version}", f"{base}/{s['quiz']}/submissions/{s['sub']}", "t",
                        method="PUT", form=data, accept=HTML, write=True))
    return out


SETS["changes"] = changes


def ai(s):
    base = f"/courses/{s['course']}/ai_experiences"
    item = f"{base}/{s['exp']}"
    a, b, c = s["files"]
    out = [Case(f"index {who}", "/api/v1" + base, who, write=True) for who in WHO]
    out.extend(Case(f"show {who}", "/api/v1" + item, who, write=True) for who in WHO)
    out.extend([Case("html", base, "t", accept=HTML, write=True), Case("missing", base + "/999999", "t", accept=HTML)])
    for who in WHO:
        data = {"title": "Created", "learning_objective": "Learn",
                "pedagogical_guidance": "Explain", "context_file_ids": [a, c]}
        out.append(Case(f"create {who}", "/api/v1" + base, who, method="POST",
                        json_body={"ai_experience": data}, write=True))
    for ids in ([b, a], [c, b], [a, b], [], [999999], [c, c]):
        out.append(Case(f"update {ids}", "/api/v1" + item, "t", method="PUT",
                        json_body={"ai_experience": {"context_file_ids": ids}}, write=True))
    out.append(Case("delete", "/api/v1" + item, "t", method="DELETE", write=True))
    return out


SETS["ai"] = ai

def scores(s):
    base = f"/courses/{s['course']}/quizzes/{s['quiz']}"
    out = [Case(f"anonymous score {who}", f"{base}/submissions/{s['anonymous']}", who, method="PUT",
                form={"fudge_points": "0.5"}, accept=HTML, write=True) for who in WHO]
    out.extend(Case(f"statistics {who}", "/api/v1" + base + "/statistics", who, write=True) for who in WHO)
    return out


SETS["scores"] = scores


def archives(s):
    out = []
    for key in ("assignment", "practice_quiz", "assignment_id"):
        segment = "assignments" if key == "assignment_id" else "quizzes"
        path = f"/courses/{s['course']}/{segment}/{s[key]}/submissions?zip=1"
        for who in (WHO if key != "assignment_id" else ("t",)):
            out.append(Case(f"archive {key} {who}", path, who, accept=HTML, write=True))
        out.append(Case(f"archive any {key}", path, "t", write=True))
        out.append(Case(f"reuse {key}", path, "t", write=True, before=(Case("create", path, "t"),)))
        for who in (("t", "s", None) if key != "assignment_id" else ("t",)):
            out.append(Case(f"archive json {key} {who}", path, who, accept="application/json", write=True))
    return out


SETS["archives"] = archives


def options(s):
    out = []
    base = f"/courses/{s['course']}"
    bank = f"{base}/question_banks/{s['bank']}"
    data = {"question": {"question_type": "essay_question", "question_text": "Why?", "regrade_option": "full_credit"}}
    for key in ("practice_quiz", "assignment"):
        path = f"/api/v1{base}/quizzes/{s[key]}/questions"
        out.append(Case(f"regrade {key}", path, "t", method="POST", json_body=data, write=True))
    out.append(Case("bank option", bank + "/assessment_questions", "t", method="POST", json_body=data, write=True))
    for value in ([], {}, [1], {"field": "value"}, 0.5):
        data = {"assessment_question_bank": {"alignments": {str(s["outcome"]): value, "999999": [1]}}}
        out.append(Case(f"mastery {value}", bank, "t", method="PUT", json_body=data, write=True))
    return out


SETS["options"] = options


def popup(s):
    path = f"/courses/{s['course']}/quizzes/{s['quiz']}/submissions"
    return [Case(f"popup {who} {valid}", path, who, method="POST", headers={"Cookie": s["cookie"]},
                 form={"attempt": "1", "validation_token": s["token"] if valid else "bad"}, accept=HTML, write=True)
            for who, valid in (("s", True), ("s", False), ("o", True), (None, True))]


SETS["popup"] = popup


def transitions(s):
    out = []
    for prefix in ("", "/api/v1"):
        for source, target in (("assignment", "practice_quiz"), ("assignment", "survey"),
                               ("practice_quiz", "assignment"), ("practice_quiz", "graded_survey"),
                               ("linked_practice_quiz", "assignment"), ("linked_assignment", "practice_quiz"),
                               ("complete_practice_quiz", "assignment"), ("complete_assignment", "practice_quiz"),
                               ("feedback", "practice_quiz")):
            path = f"{prefix}/courses/{s['course']}/quizzes/{s[source]}"
            data = {"quiz": {"quiz_type": target, "title": "Updated", "points_possible": 5}}
            out.append(Case(f"convert {prefix} {source} to {target}", path, "t", method="PUT", json_body=data, write=True))
    return out


SETS["transitions"] = transitions


def links(s):
    base = f"/courses/{s['course']}"
    bank = f"{base}/question_banks/{s['bank']}/assessment_questions"
    quiz = f"{base}/quizzes/{s['quiz']}"
    questions = f"/api/v1{quiz}/questions"
    url = f"{base}/files/{s['file']}/download?wrap=1"
    content = f'<p><a href="{url}">Article</a></p>'
    data = {"question": {"question_type": "essay_question", "question_text": content, "points_possible": 1}}
    out = []
    for path, key in ((bank, "aq"), (questions, "question")):
        out.append(Case(f"{key} create", path, "t", method="POST", json_body=data, write=True))
        out.append(Case(f"{key} update", f"{path}/{s[key]}", "t", method="PUT", json_body=data, write=True))
    for path in (f"{base}/file_contents/course%20files/linked.txt", f"/media_attachments_iframe/{s['file']}"):
        question = {**data["question"], "question_text": content.replace(url, path)}
        out.append(Case(f"bank link {path}", bank, "t", method="POST", json_body={"question": question}, write=True))
    for ids in (str(s["aq"]), "9999999"):
        add = {"existing_questions": "1", "assessment_question_bank_id": s["bank"], "assessment_questions_ids": ids}
        out.append(Case(f"add aligned {ids}", questions, "t", method="POST", json_body=add, write=True))
    for who in ("s", "o", None):
        out.append(Case(f"answer {who}", quiz + "/submissions", who, method="POST",
                        form={"attempt": "1", "validation_token": s["token"], f"question_{s['question']}": content},
                        accept=HTML, write=True))
    return out


SETS["links"] = links


def regrades(s):
    return [Case(f"rescore {option}", f"/courses/{s['course']}/quizzes/{quiz}/submissions", "s",
                 method="POST", form={"attempt": "1", "validation_token": token, f"question_{qid}": "12"},
                 accept=HTML, write=True)
            for option, quiz, qid, token in s["attempts"]]


SETS["regrades"] = regrades


def outcomes(s):
    path = f"/courses/{s['course']}/quizzes/{s['quiz']}/submissions"
    q1, q2 = s["questions"]
    form = {"attempt": "1", "validation_token": s["token"], f"question_{q1}": "11", f"question_{q2}": "12"}
    attempt = Case("aligned submit", path, "s", method="POST", form=form, accept=HTML, write=True)
    return [attempt, Case("aligned score", f"{path}/{s['sub']}", "t", method="PUT", before=(attempt,),
                          form={f"question_score_{q2}": "1"}, accept=HTML, write=True)]


SETS["outcomes"] = outcomes


def llm(s):
    collection = f"/api/v1/courses/{s['course']}/ai_experiences"
    exp = f"{collection}/{s['exp']}"
    base = f"{exp}/conversations"
    conv = f"{base}/{s['active']}"
    feedback = f"{conv}/messages/m1/feedback"
    return [
        Case("active", base, "s", write=True),
        Case("detail", conv, "t", write=True),
        Case("teacher detail", f"{exp}/ai_conversations/{s['active']}", "t", write=True),
        Case("evaluate", conv + "/evaluation", "t", write=True),
        Case("continue", conv + "/messages", "s", method="POST", json_body={"message": "Where?"}, write=True),
        Case("feedback", feedback, "s", method="POST", json_body={"vote": "up", "feedback_message": "Yes"}, write=True),
        Case("remove feedback", feedback + "/f1", "s", method="DELETE", write=True),
        Case("start", base, "s", method="POST", json_body={}, write=True),
        Case("conflict", f"{base}/{s['broken']}", "t", write=True),
        Case("refresh", f"{base}/{s['expired']}", "t", write=True),
        Case("student denied", conv, "s", write=True),
        Case("guest", conv, None, write=True),
        Case("index", collection, "t", write=True),
        Case("index html", collection[7:], "t", accept=HTML, write=True),
        Case("documents", exp, "t", write=True),
        Case("context", collection, "t", method="POST", write=True,
             json_body={"ai_experience": {"title": "Test", "learning_objective": "Learn",
                                         "pedagogical_guidance": "Explain", "context_file_ids": s["files"][:1]}}),
        Case("replace", exp, "t", method="PUT", write=True,
             json_body={"ai_experience": {"facts": "New", "context_file_ids": s["files"][1:]}}),
    ]


SETS["llm"] = llm


def native(s):
    course = f"/courses/{s['course']}"
    banks = f"/accounts/{s['account']}/banks"
    assignment = f"{course}/assignments/{s['assignment']}"
    search = f"/api/v1{course}/smartsearch"
    out = []
    for who in WHO:
        for path in (banks, course + "/banks", assignment + "/taking", assignment + "/build",
                     f"{course}/assignments/{s['ordinary']}/taking"):
            out.append(Case(f"{who} {path}", path, who=who, accept=HTML, write=True))
        for path in (search + "/index_status", search + "?q=Canvas", search):
            out.append(Case(f"{who} {path}", path, who=who, write=True))
    return out


SETS["native"] = native


def graded_dates(s):
    base = f"/courses/{s['course']}/quizzes"
    item = f"{base}/{s['graded']}"
    out = []
    for due in ("2026-05-01T10:00:00Z", "2026-05-20T12:00:00Z"):
        for changes in ({"due_at": due}, {"assignment_overrides": [{"course_section_id": s["section"], "due_at": due}]}):
            out.append(Case(f"graded {changes}", item, "t", method="PUT",
                            json_body={"quiz": changes}, write=True))
    for kind in ("assignment", "graded_survey"):
        data = {"quiz": {"quiz_type": kind, "title": "Late policy", "points_possible": 5,
                         "due_at": "2026-05-01T10:00:00Z", "published": True}}
        out.append(Case(f"create late {kind}", f"/api/v1{base}", "t", method="POST",
                        json_body=data, write=True))
    for prefix in ("", "/api/v1"):
        out.append(Case(f"remove rubric {prefix}", f"{prefix}{item}", "t", method="DELETE", write=True))
        out.append(Case(f"remove tag {prefix}", f"{prefix}{base}/{s['other']}", "t",
                        method="DELETE", write=True))
    return out


SETS["graded_dates"] = graded_dates


def search(s):
    base = f"/api/v1/courses/{s['course']}/smartsearch"
    incomplete = f"/api/v1/courses/{s['incomplete']}/smartsearch"
    out = [Case("progress", incomplete + "/index_status", "t", write=True),
           Case("incomplete", incomplete + "?q=", "t", write=True)]
    for who in WHO:
        for suffix in ("/index_status", "", "?q=", "?q=Canvas", "?q=a&filter[]=assignments&include[]=status",
                       "?q=b&per_page=2&include[]=modules"):
            out.append(Case(f"search {who} {suffix}", base + suffix, who, write=True))
    return out


SETS["search"] = search


def reports(s):
    out = []
    for name in ("plain", "shared", "broken"):
        row = s[name]
        path = f"/api/v1/courses/{s['course']}/quizzes/{row['quiz']}/reports/{row['id']}"
        for who in WHO if name == "plain" else ("t",):
            out.append(Case(f"abort {name} {who}", path, who, method="DELETE", write=True))
    return out


SETS["reports"] = reports


def deadlines(s):
    q = s["wide"]
    path = f"/courses/{s['tk']}/quizzes/{q}"
    rows = f"SELECT end_at FROM quiz_submissions WHERE quiz_id = {q} ORDER BY id"
    cases = []
    for who in ("s", "o", None):
        cases.append(Case(f"wide deadline {who}", "/api/v1" + path + "/submissions",
                          who=who, method="POST", json_body={}, write=True, rows=rows))
        cases.append(Case(f"wide take {who}", path + "/take", who=who, method="POST",
                          accept=HTML, form={}, write=True, rows=rows))
    cases.append(Case("moderate explicit JSON", path + "/moderate.json?last_updated_at=294275-01-01",
                      who="t", accept=HTML))
    for date in ("294275-01-01", "-0001-01-01", "1582-10-04"):
        cases.append(Case(f"moderate cutoff {date}", path + "/moderate?last_updated_at=" + date, who="t"))
    return cases


SETS["deadlines"] = deadlines


def wide_notes(s):
    rows = "SELECT id, todo_date FROM planner_notes ORDER BY id"
    return [Case(f"planner date {raw} {who}", "/api/v1/planner_notes", who=who,
                 method="POST", json_body={"title": "Dates", "todo_date": raw}, write=True, rows=rows)
            for raw, who in [("294275-12-31T23:59:59.123456Z", "s"), ("-0001-01-01", "s"),
                             ("1582-10-04", "s"), ("invalid", "s"), ("294275-01-01", None)]]


SETS["wide_notes"] = wide_notes


def answer_dates(s):
    path = f"/api/v1/courses/{s['tk']}/quizzes/{s['wide']}"
    rows = f"SELECT show_correct_answers_at, hide_correct_answers_at FROM quizzes WHERE id = {s['wide']}"
    return [Case(f"answer dates {who}", path, who=who, method="PUT", write=True, rows=rows,
                 json_body={"quiz": {"show_correct_answers": True, "show_correct_answers_at": "-0001-01-01",
                                     "hide_correct_answers_at": "294275-12-31T23:59:59Z"}})
            for who in ("t", "o", None)]


SETS["answer_dates"] = answer_dates
SETS["wide_dates"] = lambda s: deadlines(s) + wide_notes(s) + answer_dates(s)


def unlock_dates(s):
    path = f"/api/v1/courses/{s['tk']}/quizzes/{s['wide']}"
    rows = f"SELECT unlock_at FROM quizzes WHERE id = {s['wide']}"
    return [Case(f"unlock date {raw} {who}", path, who=who, method="PUT", write=True, rows=rows,
                 json_body={"quiz": {"unlock_at": raw}})
            for raw, who in [("294275-01-01T10:20:30.123456Z", "t"), ("-0001-01-01", "t"),
                             ("1582-10-04", "t"), ("invalid", "t"), ("294275-01-01", "o"),
                             ("294275-01-01", None)]]


SETS["unlock_dates"] = unlock_dates
