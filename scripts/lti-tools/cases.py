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


def vars_cases(s):
    c, a, t = s["course"], s["asg"], s["tool"]
    return [
        Case("asg custom_time_zone root Alaska", f"/courses/{c}/assignments/{a}", "s1", accept=HTML, write=True),
        Case("asg custom_time_zone user Hawaii", f"/courses/{c}/assignments/{a}", "teacher", accept=HTML, write=True),
        Case("asg custom_time_zone outsider", f"/courses/{c}/assignments/{a}", "outsider", accept=HTML, write=True),
        Case("asg custom_time_zone logged out", f"/courses/{c}/assignments/{a}", None, accept=HTML, write=True),
        Case("course tool show custom vars student", f"/courses/{c}/external_tools/{t}", "s1", accept=HTML, write=True),
        Case("course tool show custom vars teacher", f"/courses/{c}/external_tools/{t}", "teacher", accept=HTML, write=True),
        Case("retrieve custom vars student", f"/courses/{c}/external_tools/retrieve?url=http%3A%2F%2Fvars.example.com%2Fone", "s1", accept=HTML, write=True),
        Case("sessionless launch custom vars", f"/api/v1/courses/{c}/external_tools/sessionless_launch?id={t}", "teacher", write=True),
        Case("sessionless launch outsider", f"/api/v1/courses/{c}/external_tools/sessionless_launch?id={t}", "outsider", write=True),
        Case("sessionless launch logged out", f"/api/v1/courses/{c}/external_tools/sessionless_launch?id={t}", None, write=True),
    ]


def b2a_html_cases(s):
    r, dk, ap = s["root"], s["dk"], s["ap"]
    return [
        Case("dev_keys key_id admin", f"/accounts/{r}/developer_keys/{dk}", "admin", accept=HTML),
        Case("dev_keys key_id student", f"/accounts/{r}/developer_keys/{dk}", "s1", accept=HTML),
        Case("dev_keys key_id logged out", f"/accounts/{r}/developer_keys/{dk}", None, accept=HTML),
        Case("ap launch settings student", f"/asset_processors/{ap}/launch", "s1", accept=HTML),
        Case("ap launch settings outsider", f"/asset_processors/{ap}/launch", "outsider", accept=HTML),
        Case("ap launch settings logged out", f"/asset_processors/{ap}/launch", None, accept=HTML),
        Case("ap launch settings missing", "/asset_processors/999999/launch", "teacher", accept=HTML),
        Case("mock_lti subscription_handler", "/test/mock_lti/subscription_handler", None, "POST", accept=HTML, form={"x": "1"}, write=True),
        Case("course tcp show", f"/api/lti/courses/{s['course']}/tool_consumer_profile", None),
        Case("course tcp with id", f"/api/lti/courses/{s['course']}/tool_consumer_profile/custom-id", None),
        Case("course tcp missing", "/api/lti/courses/999999/tool_consumer_profile", None),
    ]


def b2b_cases(s):
    r, c, g = s["root"], s["course"], s["group"]
    return [
        # 1. GET /external_content/retrieve/oembed
        Case("oembed logged out", "/external_content/retrieve/oembed", None),
        Case("oembed missing token", "/external_content/retrieve/oembed", "s1"),
        Case("oembed malformed jwt", "/external_content/retrieve/oembed?oembed_token=notajwt", "s1"),
        Case("oembed unknown iss", f"/external_content/retrieve/oembed?oembed_token={s['oembed_bad_iss']}", "s1"),
        Case("oembed bad sig", f"/external_content/retrieve/oembed?oembed_token={s['oembed_bad_sig']}", "s1"),
        Case("oembed expired", f"/external_content/retrieve/oembed?oembed_token={s['oembed_expired']}", "s1"),
        Case("oembed wrong sub", f"/external_content/retrieve/oembed?oembed_token={s['oembed_wrong_sub']}", "s1"),
        Case("oembed valid", f"/external_content/retrieve/oembed?oembed_token={s['oembed_ok']}", "s1", write=True),
        # 2. support_helpers/asset_processor
        Case("sh ap details logged out", f"/api/v1/support_helpers/asset_processor/submission_details?assignment_id={s['asg']}&student_id={s['s1_id']}", None),
        Case("sh ap details non-admin", f"/api/v1/support_helpers/asset_processor/submission_details?assignment_id={s['asg']}&student_id={s['s1_id']}", "teacher"),
        Case("sh ap details missing asg", "/api/v1/support_helpers/asset_processor/submission_details?student_id=1", "admin"),
        Case("sh ap details missing sub", f"/api/v1/support_helpers/asset_processor/submission_details?assignment_id={s['asg']}&student_id=999999", "admin"),
        Case("sh ap details json", f"/api/v1/support_helpers/asset_processor/submission_details?assignment_id={s['asg']}&student_id={s['s1_id']}", "admin"),
        Case("sh ap details dot", f"/api/v1/support_helpers/asset_processor/submission_details?assignment_id={s['asg']}&student_id={s['s1_id']}&graph=true", "admin"),
        Case("sh ap bulk missing", "/api/v1/support_helpers/asset_processor/bulk_resubmit", "admin", "POST", json_body={}),
        Case("sh ap bulk non-admin", "/api/v1/support_helpers/asset_processor/bulk_resubmit", "teacher", "POST", json_body={"assignment_id": s["empty_asg"]}),
        Case("sh ap bulk disc 400", "/api/v1/support_helpers/asset_processor/bulk_resubmit", "admin", "POST", json_body={"assignment_id": s["disc_asg"]}),
        Case("sh ap disc bulk missing", "/api/v1/support_helpers/asset_processor_discussion/bulk_resubmit", "admin", "POST", json_body={}),
        Case("sh ap disc bulk ungraded 400", "/api/v1/support_helpers/asset_processor_discussion/bulk_resubmit", "admin", "POST", json_body={"discussion_topic_id": s["ungraded_topic"]}),
        # 3. lti/asset_processor resubmit endpoints
        Case("ap resubmit logged out", f"/api/lti/asset_processors/{s['ap_ext']}/notices/{s['s1_id']}/attempts/latest", None, "POST"),
        Case("ap resubmit student 403", f"/api/lti/asset_processors/{s['ap_ext']}/notices/{s['s1_id']}/attempts/latest", "s1", "POST"),
        Case("ap resubmit missing ap 404", f"/api/lti/asset_processors/999999/notices/{s['s1_id']}/attempts/latest", "teacher", "POST"),
        Case("ap resubmit incompat 204", f"/api/lti/asset_processors/{s['ap_ext']}/notices/{s['s1_id']}/attempts/latest", "teacher", "POST"),
        Case("ap disc resubmit non-disc 422", f"/api/lti/asset_processors/discussion_notices/{s['asg']}/{s['s1_id']}/resubmit_all", "teacher", "POST"),
        Case("ap disc resubmit empty 204", f"/api/lti/asset_processors/discussion_notices/{s['disc_asg']}/{s['s1_id']}/resubmit_all", "teacher", "POST"),
        Case("ap disc resubmit student 403", f"/api/lti/asset_processors/discussion_notices/{s['disc_asg']}/{s['s1_id']}/resubmit_all", "s1", "POST"),
        # 4. tool_configurations_api (show, create, update, destroy)
        Case("tc show account admin", f"/api/lti/accounts/{r}/developer_keys/{s['dk13']}/tool_configuration", "admin"),
        Case("tc show account student 401", f"/api/lti/accounts/{r}/developer_keys/{s['dk13']}/tool_configuration", "s1"),
        Case("tc show account plain dk 404", f"/api/lti/accounts/{r}/developer_keys/{s['plain_dk']}/tool_configuration", "admin"),
        Case("tc show course teacher", f"/api/lti/courses/{c}/developer_keys/{s['dk13']}/tool_configuration", "teacher"),
        Case("tc show course student 401", f"/api/lti/courses/{c}/developer_keys/{s['dk13']}/tool_configuration", "s1"),
        Case("tc create blank 400", f"/api/lti/accounts/{r}/developer_keys/tool_configuration", "admin", "POST", json_body={"tool_configuration": {"settings": {}}}),
        Case("tc update plain dk 404", f"/api/lti/developer_keys/{s['plain_dk']}/tool_configuration", "admin", "PUT", json_body={"tool_configuration": {"settings": {"title": "x"}}}),
        Case("tc destroy student", f"/api/lti/developer_keys/{s['dk_del']}/tool_configuration", "s1", "DELETE", write=True),
        Case("tc destroy admin 204", f"/api/lti/developer_keys/{s['dk_del']}/tool_configuration", "admin", "DELETE", write=True),
        # 5. deep_linking_response (account, course, group)
        Case("dlr bad jwt", f"/courses/{c}/deep_linking_response", None, "POST", accept=HTML, form={"JWT": "bad"}),
        Case("dlr expired jwt", f"/courses/{c}/deep_linking_response", None, "POST", accept=HTML, form={"JWT": s["dl_jwt_expired"]}),
        Case("dlr missing data", f"/courses/{c}/deep_linking_response", None, "POST", accept=HTML, form={"JWT": s["dl_jwt_link"]}),
        Case("dlr link_selection ok", f"/courses/{c}/deep_linking_response", "teacher", "POST", accept=HTML, form={"JWT": s["dl_jwt_link"], "data": s["dl_data_link"]}, write=True),
        Case("dlr ap placement ok", f"/accounts/{r}/deep_linking_response", "admin", "POST", accept=HTML, form={"JWT": s["dl_jwt_ap"], "data": s["dl_data_ap"]}, write=True),
        Case("dlr asg_sel unauth", f"/courses/{c}/deep_linking_response", "s1", "POST", accept=HTML, form={"JWT": s["dl_jwt_link"], "data": s["dl_data_asg"]}, write=True),
        Case("dlr group missing data", f"/groups/{g}/deep_linking_response", None, "POST", accept=HTML, form={"JWT": s["dl_jwt_link"]}),
    ]


SETS = {"launch": launch_cases, "vars": vars_cases, "b2a_html": b2a_html_cases, "b2b": b2b_cases}
