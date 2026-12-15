"""Assignment API and calendar save parity."""
import importlib.util, os
_spec = importlib.util.spec_from_file_location(
    "timeparse_cases",
    os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "timeparse", "cases.py"),
)
_tp = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_tp)
Case, JSON_H = _tp.Case, _tp.JSON_H


def saves(s):
    base = f"/api/v1/courses/{s['course']}/assignments"
    target = f"{base}/sis_assignment_id:external-42"
    closed = f"/api/v1/courses/{s['gc']}/assignments/{s['g_closed']}"
    calendar = f"/api/v1/calendar_events/assignment_{s['dated']}"
    cases = []
    for who in ("teach", "other", None):
        cases.append(Case(f"show SIS {who}", target, who, headers=JSON_H))
        cases.append(Case(f"update SIS {who}", target, who, "PUT", JSON_H, {"assignment[name]": "Changed"}, True))
        cases.append(Case(f"calendar invalid {who}", calendar, who, "PUT", JSON_H,
                          {"calendar_event[start_at]": "2026-04-25T13:00:00Z"}, True))
    for name, path, attrs in [
        ("invalid date", target, {"due_at": "2026-04-25T13:00:00Z"}),
        ("closed flags", closed, {"freeze_on_copy": "true", "anonymous_instructor_annotations": "true"}),
        ("closed settings", closed, {"require_lockdown_browser": "true"}),
        ("closed unchanged", closed, {"freeze_on_copy": "false", "anonymous_instructor_annotations": "false"}),
        ("closed moderation", closed, {"moderated_grading": "true", "grader_count": "1"}),
        ("closed to open", closed, {"due_at": "2026-05-10T00:00:00Z"}),
        ("lockdown", target, {"require_lockdown_browser": "y", "require_lockdown_browser_monitor": "unknown"}),
        ("lockdown create", base, {"name": "Locked", "require_lockdown_browser": "2"}),
    ]:
        cases.append(Case(name, path, "teach", "POST" if path == base else "PUT", JSON_H,
                          {f"assignment[{k}]": v for k, v in attrs.items()}, True))
    return cases


SETS = {"saves": saves}


def line_items(s):
    cases = []
    for kind in ("plain", "rubric", "topic", "deleted"):
        for token in ("write_token", "read_token", None) if kind == "plain" else ("write_token",):
            headers = dict(JSON_H)
            if token:
                headers["Authorization"] = "Bearer " + s[token]
            path = f"/api/lti/courses/{s['course']}/line_items/{s[kind]}"
            cases.append(Case(f"destroy {kind} {token}", path, None, "DELETE", headers, write=True))
    return cases


SETS["line_items"] = line_items


def linked(s):
    base = f"/api/v1/courses/{s['course']}/assignments"
    cases = []
    for key, attrs in [
        ("moderated", {"name": "Changed"}),
        ("moderated", {"grader_count": "0"}),
        ("moderated", {"grader_count": "3"}),
        ("moderated", {"moderated_grading": "false"}),
        ("dated", {"suppress_assignment": "true"}),
        ("draft", {"published": "true"}),
        ("published", {"published": "false"}),
        ("visible", {"published": "false"}),
        ("disabled", {"published": "true"}),
        ("hidden", {"name": "Edited"}),
        ("module_locked", {"name": "Edited"}),
    ]:
        cases.append(Case(f"linked {key} {next(iter(attrs.items()))}", f"{base}/{s[key]}", "teach", "PUT", JSON_H,
                          {f"assignment[{k}]": v for k, v in attrs.items()}, True))
    quiz = {"assignment[name]": "Quiz", "assignment[submission_types][]": "online_quiz",
            "assignment[points_possible]": "5"}
    cases.append(Case("create published quiz", base, "teach", "POST", JSON_H,
                      {**quiz, "assignment[published]": "true"}, True))
    cases.append(Case("create quiz override", base, "teach", "POST", JSON_H,
                      {**quiz, "assignment[assignment_overrides][][course_section_id]": s["section"],
                       "assignment[assignment_overrides][][due_at]": "2026-05-20T12:00:00Z"}, True))
    for kind in ("discussion_topic", "ams", "wiki_page", "default_external_tool"):
        cases.append(Case(f"create {kind}", base, "teach", "POST", JSON_H,
                          {"assignment[name]": "New", "assignment[submission_types][]": kind}, True))
    cases.append(Case("create active discussion", base, "teach", "POST", JSON_H,
                      {"assignment[name]": "Topic", "assignment[submission_types][]": "discussion_topic",
                       "assignment[published]": "true"}, True))
    cases.append(Case("change to quiz", f"{base}/{s['dated']}", "teach", "PUT", JSON_H,
                      {"assignment[submission_types][]": "online_quiz"}, True))
    cases.append(Case("change to discussion", f"{base}/{s['dated']}", "teach", "PUT", JSON_H,
                      {"assignment[submission_types][]": "discussion_topic"}, True))
    for who in ("teach", "other", None):
        cases.append(Case(f"duplicate peer review {who}", f"/api/v1/courses/{s['pr_course']}/modules/items/{s['item']}/duplicate",
                          who, "POST", JSON_H, {}, True))
    return cases


SETS["linked"] = linked

def attributes(s):
    base = f"/api/v1/courses/{s['course']}/assignments"
    cases = []
    for state, field in [
        ("duplicating", "duplicated_successfully"),
        ("failed_to_duplicate", "duplicated_successfully"),
        ("migrating", "migrated_successfully"),
        ("importing", "cc_imported_successfully"),
        ("outcome_alignment_cloning", "alignment_cloned_successfully"),
        ("dated", "migrated_successfully"),
    ]:
        for value in ("true", "false"):
            cases.append(Case(f"{state} {field} {value}", f"{base}/{s[state]}", "teach", "PUT", JSON_H,
                              {f"assignment[{field}]": value}, True))
    cases.append(Case("visibility", f"{base}/{s['dated']}", "teach", "PUT", JSON_H,
                      {"assignment[report_visibility]": "never"}, True))
    url = f"/api/v1/courses/{s['tiic']}/assignments/{s['tii']}"
    cases.append(Case("turnitin on", url, "teach", "PUT", JSON_H, {"assignment[turnitin_enabled]": "true"}, True))
    cases.append(Case("turnitin settings", url, "teach", "PUT", JSON_H, {
        "assignment[turnitin_settings][originality_report_visibility]": "after_grading",
        "assignment[turnitin_settings][internet_check]": "true",
        "assignment[turnitin_settings][exclude_small_matches_type]": "words",
        "assignment[turnitin_settings][exclude_small_matches_value]": "6",
    }, True))
    return cases


def tools(s):
    base = f"/api/v1/courses/{s['course']}/assignments"
    tool = {"content_type": "ContextExternalTool", "content_id": str(s["tool"]), "url": "http://ags.example.com/launch"}
    details = {**tool, "title": "Test resource", "custom_params[one]": "two",
               "line_item[resourceId]": "source", "line_item[tag]": "text", "new_tab": "1"}
    cases = []
    for name, target, tag, types in [
        ("tool create", None, details, "external_tool"),
        ("tool url only", None, {"url": tool["url"]}, "external_tool"),
        ("tool update", "dated", details, "external_tool"),
        ("tool prior grade", "prior", details, "external_tool"),
        ("tool ignored", None, tool, "none"),
        ("tool invalid", None, {"url": "bad url"}, "external_tool"),
        ("tool empty", None, {"url": ""}, "external_tool"),
        ("tool missing", None, {**tool, "content_id": "99999222"}, "external_tool"),
        ("tool missing url", None, {"content_type": "ContextExternalTool", "content_id": str(s["tool"])}, "external_tool"),
        ("tool custom invalid", None, {**tool, "custom_params[x][y]": "1"}, "external_tool"),
        ("tool extra", None, {**tool, "external_data": '{"x":"test"}', "link_settings[display_type]": "full_width"}, "external_tool"),
        ("tool partial", "tool_asg", {"new_tab": "1"}, "external_tool"),
        ("tool retitle", "tool_asg", {"title": "New title"}, "external_tool"),
        ("tool change", "tool_asg", {**details, "url": "https://ags.example.com/other"}, "external_tool"),
    ]:
        attrs = {"assignment[name]": "Tool test", "assignment[points_possible]": "12", "assignment[submission_types][]": types}
        for key, value in tag.items():
            field, _, nested = key.partition("[")
            suffix = f"[{nested}" if nested else ""
            attrs[f"assignment[external_tool_tag_attributes][{field}]{suffix}"] = value
        for who in ("teach", "other", None) if name == "tool create" else ("teach",):
            cases.append(Case(f"{name} {who}", f"{base}/{s[target]}" if target else base, who, "PUT" if target else "POST", JSON_H, attrs, True))
    return cases


def exports(s):
    cases = []
    for who in ("teach", "other", None):
        cases.append(Case(f"quiz migration {who}", f"/api/v1/courses/{s['gc']}/content_exports", who,
                          "POST", JSON_H, {"export_type": "quizzes2", "quiz_id": str(s["legacy"])}, True))
    cases.append(Case("quiz lti create", f"/api/v1/courses/{s['gc']}/assignments", "teach", "POST", JSON_H,
                      {"assignment[quiz_lti]": "1", "assignment[name]": "New test", "assignment[points_possible]": "7"}, True))
    cases.append(Case("quiz migration no points", f"/api/v1/courses/{s['gc']}/content_exports", "teach",
                      "POST", JSON_H, {"export_type": "quizzes2", "quiz_id": str(s["no_points"])}, True))
    return cases


def processors(s):
    import json
    base = f"/api/v1/courses/{s['course']}/assignments"
    item = {"context_external_tool_id": s["tool"], "title": "Check", "url": "http://ags.example.com/process",
            "custom": {"key": "value"}, "icon": {"url": "https://example.com/icon", "width": 12},
            "iframe": {"width": 180}, "window": {"windowFeatures": "popup"}, "report": {"custom": {"a": "b"}}}
    cases = []
    for name, target, items in [
        ("processor create", None, [{"new_content_item": item}]),
        ("processor missing", None, [{"new_content_item": {**item, "context_external_tool_id": -1}}]),
        ("processor invalid", None, [{"new_content_item": {**item, "iframe": {"width": -1}}}]),
        ("processor keep", "essay", [{"existing_id": s["processor"]}]),
        ("processor remove", "essay", []),
        ("processor replace", "essay", [{"new_content_item": item}]),
        ("processor switch", "essay", None),
    ]:
        attrs = {"name": "Document", "submission_types": ["online_upload" if items is not None else "none"]}
        if items is not None:
            attrs["asset_processors"] = items
        for who in ("teach", "token", "other", None) if name == "processor create" else ("teach",):
            headers = {**JSON_H, "Content-Type": "application/json"}
            if who == "token":
                headers["Authorization"] = "Bearer " + s["token"]
            cases.append(Case(f"{name} {who}", f"{base}/{s[target]}" if target else base, None if who == "token" else who,
                              "PUT" if target else "POST", headers, raw_body=json.dumps({"assignment": attrs}), write=True))
    return cases


def reports(s):
    cases = []
    base = f"/api/v1/courses/{s['course']}/assignments/{s['dated']}"
    for kind in ("empty", "unrelated", "page", "file", "both"):
        url = f"http://migrated-reports-1:8000/{kind}/{s['source']}/{s['reference']}"
        for who in ("teach", "other", None) if kind == "both" else ("teach",):
            cases.append(Case(f"report {kind} {who}", base, who, "PUT", JSON_H,
                              {"assignment[name]": "Updated", "assignment[migrated_urls_report_url]": url}, True))
    return cases


def notify(s):
    cases = []
    base = f"/api/v1/courses/{s['course']}/assignments"
    def add(name, path, attrs, create=False, auth=False):
        for who in ("teach", "other", None) if auth else ("teach",):
            cases.append(Case(f"{name} {who}", path, who, "POST" if create else "PUT", JSON_H,
                              {f"assignment[{k}]": v for k, v in attrs.items()}, True))
    for key in ("only", "everyone", "disabled"):
        add("publish " + key, f"{base}/{s[key]}", {"published": "true"})
    add("notify create", base, {"name": "Only", "published": "true", "only_visible_to_overrides": "true"}, True, True)
    add("notify specific", base, {"name": "Some", "published": "true", "only_visible_to_overrides": "true",
                                  "assignment_overrides][][student_ids][": str(s["stu"])}, True)
    add("notify date", f"{base}/{s['visible']}", {"due_at": "2026-05-14T12:00:00Z"})
    return cases


SETS["notify"] = notify
SETS["reports"] = reports
SETS["processors"] = processors
SETS["exports"] = exports
SETS["tools"] = tools
SETS["attributes"] = attributes
SETS["all"] = lambda s: saves(s) + line_items(s) + linked(s) + attributes(s) + tools(s) + exports(s) + processors(s) + reports(s)


def copies(s):
    cases = []
    for key in ("essay","tool_asg","prior","visible","nq"):
        cid = s['gc'] if key=='nq' else s['course']
        for who in ("teach","other",None) if key=="essay" else ("teach",):
            cases.append(Case(f"dup {key} {who}", f"/api/v1/courses/{cid}/modules/items/{s['dup_'+key]}/duplicate",who,"POST",JSON_H,{},True))
    cases.append(Case("module new quiz", f"/api/v1/courses/{s['gc']}/modules/{s['nq_module']}/duplicate", "teach","POST",JSON_H,{},True))
    base = f"/api/v1/courses/{s['course']}/assignments"
    for ct in ("video/mp4", "audio/mpeg", "application/pdf", "text/plain"):
        for who in ("teach", "other", None) if ct == "application/pdf" else ("teach",):
            cases.append(Case(f"annotate {ct} {who}", base, who, "POST", JSON_H, {
                "assignment[name]": "Mark", "assignment[submission_types][]": "student_annotation",
                "assignment[annotatable_attachment_id]": str(s[ct])}, True))
    for mode in ("accepted", "malformed", "unavailable"):
        for who in ("teach", "other", None) if mode == "accepted" else ("teach",):
            cases.append(Case(f"clone {mode} {who}", f"{base}/{s[mode]}", who, "PUT", JSON_H,
                              {"assignment[duplicated_successfully]": "true"}, True))
    return cases


SETS["copies"] = copies


def children(s):
    cases = []
    base = f"/api/v1/courses/{s['course']}/assignments"
    wiki = f"/api/v1/courses/{s['wc']}/assignments"
    def add(name, path, attrs, create=False, auth=False):
        for who in ("teach", "other", None) if auth else ("teach",):
            cases.append(Case(f"{name} {who}", path, who, "POST" if create else "PUT", JSON_H,
                              {f"assignment[{k}]": v for k, v in attrs.items()}, True))
    page = {"name": "Reading", "submission_types][": "wiki_page", "points_possible": "4"}
    add("page plain", base, page, True)
    add("page create", wiki, page, True, True)
    add("page change", f"{wiki}/{s['path']}", page)
    add("page rename", f"{wiki}/{s['wa']}", {"name": "New title"})
    add("page remove", f"{wiki}/{s['wa']}", {"submission_types][": "none"})
    for key in ("empty_quiz", "draft", "published", "disabled", "visible", "reply", "module_locked"):
        add("remove " + key, f"{base}/{s[key]}", {"submission_types][": "none"})
    add("publish pair", f"{base}/{s['checkpoints']}", {"published": "true"})
    add("publish page", f"{wiki}/{s['wa']}", {"published": "true"})
    for key in ("bad", "practice"):
        add("rename " + key, f"{base}/{s[key]}", {"name": "Edited"}, auth=True)
    return cases


SETS["children"] = children
