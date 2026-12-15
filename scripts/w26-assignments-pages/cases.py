"""Assignment show parity, including all rows written by a GET."""
import runpy
from pathlib import Path

Case = runpy.run_path(str(Path(__file__).resolve().parents[1] / "timeparse/cases.py"))["Case"]


def pages(s):
    for key, viewers in [
        ("fr_locked", ["fr", "teach", "outsider", None]),
        ("future", ["fr", "stu", "frteach"]),
        ("timed", ["fr", "stu", "teach"]),
        ("unpublished", ["fr", "teach"]),
        ("tool_rubric", ["teach", "stu", "frteach", "fr", "outsider", None]),
        ("a2_tool", ["fr", "a2en", "outsider", None]),
        ("a2_locked", ["fr"]),
        ("quiz", ["stu", "teach"]),
        ("native", ["stu", "teach"]),
        ("enh_tool", ["teach", "stu"]),
        ("graded", ["stu"]),
    ]:
        course = s["a2c" if key.startswith("a2_") else "enh" if key in ("enh_tool", "native") else "course"]
        for who in viewers:
            yield Case(f"{key} {who}", f"/courses/{course}/assignments/{s[key]}", who, write=True)
    tool = f"/courses/{s['course']}/assignments/{s['tool_plain']}"
    yield Case("module item", f"{tool}?module_item_id={s['mod_item']}", "stu", write=True)
    for display in ("borderless", "in_rce", "full_width", "in_nav_context", "full_width_with_nav"):
        yield Case(display, f"{tool}?display={display}", "teach", write=True)


SETS = {"pages": lambda s: list(pages(s))}


def settings(s):
    stale = f"/api/v1/courses/{s['course']}/assignments/{s['stale']}"
    for attribute in ("custom_params][label", "title"):
        for who in ("teach", "outsider", None):
            form = {"assignment[external_tool_tag_attributes][url]": "https://quiz.example.com/launch",
                    f"assignment[external_tool_tag_attributes][{attribute}]": "Updated"}
            yield Case(f"stale {attribute} {who}", stale, who, "PUT", {"Accept": "application/json"}, form, True)
    for who in ("teach", "stu", "outsider", None):
        yield Case(f"syllabus {who}", f"/courses/{s['home']}/assignments/syllabus", who, write=True)
    yield Case("homeroom", f"/courses/{s['home']}", "stu", write=True)
    base = f"/courses/{s['course']}/assignments"
    for key in ("turnitin", "vericite", "configured", "handler"):
        for who in ("teach", "stu", "fr"):
            yield Case(f"{key} {who}", f"{base}/{s[key]}", who, write=True)
        yield Case(f"{key} edit", f"{base}/{s[key]}/edit", "teach", write=True)
        yield Case(f"{key} A2", f"/courses/{s['a2c']}/assignments/{s['a2_'+key]}", "a2en", write=True)
    for who in ("teach", "outsider", None):
        yield Case(f"quiz create {who}", f"/courses/{s['quizcourse']}/assignments", who, "POST",
                   {"Accept": "application/json", "X-Canvas-Test-Forgery": "0"},
                   {"assignment[title]": "Chapter Quiz", "assignment[points_possible]": "7", "quiz_lti": "1"}, True)
        yield Case(f"quiz new {who}", f"{base}/new?quiz_lti=1", who, write=True)
        yield Case(f"quiz edit {who}", f"{base}/{s['quiz']}/edit", who, write=True)
        yield Case(f"similarity {who}", f"{base}/{s['handler']}", who, write=True)
    yield Case("enhanced edit", f"/courses/{s['enh']}/assignments/{s['native']}/edit", "teach", write=True)


SETS["settings"] = lambda s: list(settings(s))


def retry(s):
    path = f"/api/v1/courses/{s['course']}/assignments/{s['source']}/retry_alignment_clone"
    return [
        Case(f"{mode} {who}", path, who, "POST", {"Accept": "application/json"},
             {"target_assignment_id": s[mode]}, True)
        for mode in ["accepted", "malformed", "unavailable"]
        for who in (["teach", "outsider", None] if mode == "accepted" else ["teach"])
    ]


SETS["retry"] = retry


def access(s):
    base = f"/courses/{s['course']}"
    launch = f"{base}/assignments/{s['tool_plain']}/tool_launch"
    for path in ("/assignments", f"/assignments/{s['tool_plain']}", "/assignments/1.json", launch):
        yield Case(f"terms {path}", path, headers={"Cookie": s["terms_cookie"]}, write=True)
        yield Case(f"session {path}", path + "?authentication_provider=abc&canvas_login=1",
                   headers={"Cookie": s["cookie"]}, write=True)
    for who in ("teach", "outsider", None):
        yield Case(f"launch {who}", launch, who, write=True)
        yield Case(f"index {who}", "/assignments", who, write=True)
        for service, query in [
            ("external_tool_dialog", "return_type=lti_launch_url&url=https%3A%2F%2Fexample.com&text=T&title=A"),
            ("external_tool_redirect", "text=Quiz&lti_msg=ok"),
            ("other", "id=42"),
        ]:
            yield Case(f"{service} {who}", f"{base}/external_content/success/{service}?{query}", who, write=True)


SETS["access"] = lambda s: list(access(s))


def checkpoints(s):
    import json

    for who in ("teach", "outsider", None):
        yield Case(f"assignment dates {who}", f"/api/v1/courses/{s['course']}/assignments/{s['dated']}/date_details",
                   who, "PUT", {"Accept": "application/json", "Content-Type": "application/json"}, write=True,
                   raw_body=json.dumps({"due_at": "2027-04-04T12:00:00Z", "assignment_overrides": []}))

    for key in ("dates", "missing", "invalid", "stale", "tagged"):
        path = f"/api/v1/courses/{s['course']}/discussion_topics/{s[key]}/date_details"
        form = {"reply_to_topic_due_at": "2027-04-02T12:00:00Z", "required_replies_due_at": "2027-04-06T12:00:00Z"}
        if key == "tagged":
            path += "/convert_tag_overrides"
            form = {}
        for who in (["teach", "outsider", None] if key in ("dates", "tagged") else ["teach"]):
            yield Case(f"checkpoint {key} {who}", path, who, "PUT", {"Accept": "application/json"}, form, True)

    query = (Path(__file__).resolve().parents[1] / "graphql/w12/gcreate_doc.graphql").read_text()
    for published, who in [(True, "teach"), (False, "teach"), (True, "outsider"), (True, None)]:
        title = "Debate"
        variables = {
            "contextId": str(s["course"]), "contextType": "Course", "title": title,
            "message": "<p>Discussion</p>", "discussionType": "threaded", "published": published,
            "assignment": {"courseId": str(s["course"]), "name": title, "forCheckpoints": True,
                           "assignmentGroupId": str(s["group"]), "gradingType": "points", "postToSis": False},
            "checkpoints": [
                {"checkpointLabel": label, "pointsPossible": 5, "repliesRequired": n,
                 "dates": [{"type": "everyone", "dueAt": due, "unlockAt": None, "lockAt": None}]}
                for label, n, due in [("reply_to_topic", 1, "2027-03-01T12:00:00Z"),
                                      ("reply_to_entry", 2, "2027-03-05T12:00:00Z")]
            ],
        }
        body = json.dumps({"operationName": "CreateDiscussionTopic", "query": query, "variables": variables})
        yield Case(f"checkpoint {published} {who}", "/api/graphql", who, "POST",
                   {"Content-Type": "application/json", "Accept": "application/json", "X-Canvas-Test-Forgery": "0"},
                   write=True, raw_body=body)


SETS["checkpoints"] = lambda s: list(checkpoints(s))


def quizzes(s):
    base = f"/courses/{s['quiet']}"
    headers = {"Accept": "application/json", "X-Canvas-Test-Forgery": "0"}
    for action, keys in [("publish", ["published", "unpublished", "linked"]), ("unpublish", ["sent", "published"])]:
        for key in keys:
            for who in (["teach", "outsider", None] if key == "published" else ["teach"]):
                yield Case(f"{action} {key} {who}", f"{base}/assignments/{action}/quiz", who,
                           "POST", headers, {"quizzes[]": s[key]}, True)
    for verb, path, kind in [("POST", "", "practice_quiz"), ("POST", "", "assignment"),
                             ("PUT", f"/{s['classic']}", "practice_quiz")]:
        for attr, value in [("course_section_id", "999999"), ("student_ids][", "999999"), ("title", "Bad")]:
            form = {"quiz[title]": "Review", "quiz[quiz_type]": kind,
                    f"quiz[assignment_overrides][0][{attr}]": value}
            for who in (["teach", "outsider", None] if attr == "title" else ["teach"]):
                yield Case(f"{verb} {kind} {attr} {who}", base + "/quizzes" + path, who,
                           verb, headers, form, True)


SETS["quizzes"] = lambda s: list(quizzes(s))


def topic_overrides(s):
    import json

    docs = Path(__file__).resolve().parents[1] / "graphql/w12"
    for action, doc in [("CreateDiscussionTopic", "gcreate_doc.graphql"), ("UpdateDiscussionTopic", "gtopic_doc.graphql")]:
        for override in [{"courseSectionId": "999999"}, {"studentIds": ["999999"]}, {"title": "Bad"}]:
            variables = {"title": "Topic", "message": "<p>Discussion</p>", "discussionType": "threaded"}
            if action == "CreateDiscussionTopic":
                variables.update(contextId=str(s["course"]), contextType="Course", ungradedDiscussionOverrides=[override])
            else:
                variables.update(discussionTopicId=str(s["topic"]), assignment={
                    "assignmentGroupId": str(s["group"]), "pointsPossible": 10, "setAssignment": False,
                    "assignmentOverrides": [override]})
            body = json.dumps({"operationName": action, "query": (docs / doc).read_text(), "variables": variables})
            for who in (["teach", "outsider", None] if "title" in override else ["teach"]):
                yield Case(f"{action} {next(iter(override))} {who}", "/api/graphql", who, "POST",
                           {"Content-Type": "application/json", "Accept": "application/json", "X-Canvas-Test-Forgery": "0"},
                           write=True, raw_body=body)


SETS["topics"] = lambda s: list(topic_overrides(s))


def quizdates(s):
    import json

    for key, name, due in [("closed", "move", "2026-05-09T11:00:00Z"), ("open", "close", "2026-02-10T13:00:00Z"),
                           ("open", "move", "2026-05-13T13:00:00Z"), ("open", "blank", None),
                           ("open", "override", "2026-05-14T13:00:00Z"), ("open", "blocked", "2026-02-13T12:00:00Z")]:
        payload = {"due_at": due}
        if name in ("blank", "override", "blocked"):
            payload = {"assignment_overrides": [{"course_section_id": s["section"], "due_at": due}]}
        for who in (["teach", "outsider", None] if name == "move" else ["teach"]):
            yield Case(f"quiz dates {key} {name} {who}", f"/api/v1/courses/{s['course']}/quizzes/{s[key]}/date_details",
                       who, "PUT", {"Accept": "application/json", "Content-Type": "application/json"},
                       write=True, raw_body=json.dumps(payload))


SETS["quizdates"] = lambda s: list(quizdates(s))


def wiki(s):
    import json

    for key in ("enabled_page", "disabled_page", "draft", "restore", "mixed"):
        cid = s["disabled" if key == "disabled_page" else "enabled"]
        page = s["enabled_page" if key == "mixed" else key]
        payload = {"only_visible_to_overrides": key != "disabled_page", "assignment_overrides": [{"noop_id": 1}]}
        if key == "mixed":
            payload["unlock_at"] = "2026-05-13T11:00:00Z"
            payload["assignment_overrides"].append({"course_section_id": s["section"]})
        for who in (["teach", "outsider", None] if key == "enabled_page" else ["teach"]):
            yield Case(f"wiki dates {key} {who}", f"/api/v1/courses/{cid}/pages/{page}/date_details",
                       who, "PUT", {"Accept": "application/json", "Content-Type": "application/json"},
                       write=True, raw_body=json.dumps(payload))


SETS["wiki"] = lambda s: list(wiki(s))


def peer(s):
    import json

    for key in ("plain", "rubric", "automatic", "pr_da", "pr_mod"):
        for bulk in (False, True):
            path = "assign_peer_reviews" if bulk else f"peer_reviews/users/{s['stu']}"
            data = {"peer_review_count": 1} if bulk else {"reviewee_id": s["stu2"]}
            for who in (["teach", "outsider", None] if key == "plain" else ["teach"]):
                yield Case(f"peer {key} {bulk} {who}", f"/courses/{s['course']}/assignments/{s[key]}/{path}",
                           who, "POST", {"Accept": "application/json", "Content-Type": "application/json"},
                           write=True, raw_body=json.dumps(data))


SETS["peer"] = lambda s: list(peer(s))


def copy_cases(s):
    import json

    for key in ("source", "retry", "essay", "blueprint", "pts_bare", "detector", "tool_plain", "discussion", "pr", "quiz", "wiki", "positioned"):
        aid = s["source" if key in ("retry", "blueprint") else key]
        data = {"target_assignment_id": s["failed"]} if key == "retry" else {}
        if key == "blueprint":
            aid = s["quiz"]
            data = {"target_assignment_id": s["failed_quiz"], "target_course_id": s["child"]}
        for who in (["teach", "outsider", None] if key == "source" else ["teach"]):
            yield Case(f"duplicate {key} {who}", f"/api/v1/courses/{s['course']}/assignments/{aid}/duplicate",
                       who, "POST", {"Accept": "application/json", "Content-Type": "application/json"},
                       write=True, raw_body=json.dumps(data))
    for key in ("pr", "wiki", "discussion"):
        for who in (["teach", "outsider", None] if key == "pr" else ["teach"]):
            yield Case(f"destroy {key} {who}", f"/api/v1/courses/{s['course']}/assignments/{s[key]}",
                       who, "DELETE", {"Accept": "application/json"}, write=True)


SETS["copy"] = lambda s: list(copy_cases(s))


def versions(s):
    import json
    yield Case("ab guid", f"/api/v1/courses/{s['course']}/assignments/{s['values']}?include[]=ab_guid", "teach", write=True)

    for key in ("values", "mismatch", "array"):
        for who in (["teach", "outsider", None] if key == "values" else ["teach"]):
            yield Case(f"version {key} {who}", f"/api/v1/courses/{s['course']}/assignments/{s[key]}/date_details",
                       who, "PUT", {"Accept": "application/json", "Content-Type": "application/json"},
                       write=True, raw_body=json.dumps({"due_at": "2026-05-13T13:00:00Z"}))


SETS["versions"] = lambda s: list(versions(s))
