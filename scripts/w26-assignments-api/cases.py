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


SETS["attributes"] = attributes
SETS["all"] = lambda s: saves(s) + line_items(s) + linked(s) + attributes(s)
