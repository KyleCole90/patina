"""Gate 1 cases for lti-tools (wave 20): the course retrieve, account
show, user navigation launches, the no-matching-tool assignment redirect,
deep_linking_cancel, mock_lti and create_tool_with_verification. Each has
refused and logged-out users; launches write asset access rows, so every
case gets a full DB diff."""
import importlib.util, os
_spec = importlib.util.spec_from_file_location(
    "fixups_cases", os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "fixups", "cases.py"))
_fx = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_fx)
Case, HTML = _fx.Case, _fx.HTML


def launch_cases(s):
    c, r = s["course"], s["root"]
    ret = f"/courses/{c}/external_tools/retrieve"
    acct = f"/accounts/{r}/external_tools"
    u = f"/users/{s['s1_id']}/external_tools"
    return [
        Case("retrieve student", f"{ret}?url=http%3A%2F%2Ftool.example.com%2Fx", "s1", accept=HTML, write=True),
        Case("retrieve teacher display borderless", f"{ret}?url=http%3A%2F%2Ftool.example.com%2Fy&display=borderless", "teacher", accept=HTML, write=True),
        Case("retrieve no url", ret, "teacher", accept=HTML, write=True),
        Case("retrieve unmatched", f"{ret}?url=http%3A%2F%2Fnope.example.org%2F", "teacher", accept=HTML, write=True),
        Case("retrieve outsider", f"{ret}?url=http%3A%2F%2Ftool.example.com%2Fx", "outsider", accept=HTML, write=True),
        Case("retrieve logged out", f"{ret}?url=http%3A%2F%2Ftool.example.com%2Fx", None, accept=HTML, write=True),
        Case("account show admin", f"{acct}/{s['atool']}", "admin", accept=HTML, write=True),
        Case("account show anon borderless", f"{acct}/{s['anon_tool']}", "admin", accept=HTML, write=True),
        Case("account show missing tool", f"{acct}/999999", "admin", accept=HTML, write=True),
        Case("account show bad placement", f"{acct}/{s['atool']}?launch_type=course_navigation", "admin", accept=HTML, write=True),
        Case("account show student", f"{acct}/{s['atool']}", "s1", accept=HTML, write=True),
        Case("account show logged out", f"{acct}/{s['atool']}", None, accept=HTML, write=True),
        Case("user tool public", f"{u}/{s['utool']}", "s1", accept=HTML, write=True),
        Case("user tool anon blank", f"{u}/{s['uanon']}", "s1", accept=HTML, write=True),
        Case("user tool missing", f"{u}/999999", "s1", accept=HTML, write=True),
        Case("user tool wrong placement", f"{u}/{s['atool']}", "s1", accept=HTML, write=True),
        Case("user tool other user", f"{u}/{s['utool']}", "teacher", accept=HTML, write=True),
        Case("user tool logged out", f"{u}/{s['utool']}", None, accept=HTML, write=True),
        Case("assignment no matching tool", f"/courses/{c}/assignments/{s['asg']}", "s1", accept=HTML, write=True),
        Case("assignment no matching tool teacher", f"/courses/{c}/assignments/{s['asg']}", "teacher", accept=HTML, write=True),
        Case("deep_linking_cancel", "/deep_linking_cancel?placement=editor_button&lti_msg=hi&lti_errorlog=e", "teacher", accept=HTML),
        Case("deep_linking_cancel bare", "/deep_linking_cancel", None, accept=HTML),
        Case("mock_lti login no key", "/test/mock_lti/login", None, "POST", accept=HTML, form={"iss": "x"}, write=True),
        Case("verify tool teacher", f"/api/v1/courses/{c}/create_tool_with_verification", "teacher", "POST",
             form={"name": "N", "consumer_key": "k", "shared_secret": "s"}, write=True),
        Case("verify tool blank", f"/api/v1/courses/{c}/create_tool_with_verification", "teacher", "POST", form={}, write=True),
        Case("verify tool student", f"/api/v1/courses/{c}/create_tool_with_verification", "s1", "POST",
             form={"name": "N"}, write=True),
        Case("verify tool logged out", f"/api/v1/courses/{c}/create_tool_with_verification", None, "POST",
             form={"name": "N"}, write=True),
        Case("verify tool account admin", f"/api/v1/accounts/{s['root']}/create_tool_with_verification", "admin", "POST",
             form={"name": "N", "consumer_key": "k"}, write=True),
    ]


SETS = {"launch": launch_cases}
