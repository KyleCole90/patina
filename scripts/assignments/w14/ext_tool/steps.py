A = "/api/v1/courses/{course}/assignments"
U1 = "http://www.justanexamplenotarealwebsite.com/tool1"
U2 = "http://www.justanexamplenotarealwebsite.com/tool2"
# twin ids: new rows get different ids; resource_link_id hashes twin ids
mask = {"id", "resource_link_id", "html_url", "speed_grader_url", "submissions_download_url"}
steps = [
    ("student create 403", "POST", A, {"assignment": {"name": "x", "submission_types": ["external_tool"], "external_tool_tag_attributes": {"url": U1}}}, "student"),
    ("create url only", "POST", A, {"assignment": {"name": "c1", "submission_types": ["external_tool"], "points_possible": 30, "external_tool_tag_attributes": {"url": U2, "new_tab": "0"}}}, "teacher"),
    ("create with content", "POST", A, {"assignment": {"name": "c2", "submission_types": ["external_tool"], "published": True,
        "external_tool_tag_attributes": {"url": U1, "content_type": "context_external_tool", "content_id": "{t1}", "new_tab": "1", "title": "tool 1", "custom_params": "", "iframe_width": "", "iframe_height": "", "line_item": ""}}}, "teacher"),
    ("create no tag", "POST", A, {"assignment": {"name": "c3", "submission_types": ["external_tool"]}}, "teacher"),
    ("create unmatched url", "POST", A, {"assignment": {"name": "c4", "submission_types": ["external_tool"], "external_tool_tag_attributes": {"url": "http://other.example.org/x"}}}, "teacher"),
    ("edit same url", "PUT", A + "/{a}", {"assignment": {"name": "test2", "submission_types": ["external_tool"], "external_tool_tag_attributes": {"url": U1, "new_tab": "0", "content_type": "context_external_tool", "content_id": "{t1}"}}}, "teacher"),
    ("edit to tool 2 by url", "PUT", A + "/{a}", {"assignment": {"external_tool_tag_attributes": {"url": U2}}}, "teacher"),
    ("edit to tool 2 content", "PUT", A + "/{a}", {"assignment": {"external_tool_tag_attributes": {"url": U2, "content_type": "ContextExternalTool", "content_id": "{t2}"}}}, "teacher"),
    ("switch plain to tool", "PUT", A + "/{b}", {"assignment": {"submission_types": ["external_tool"], "external_tool_tag_attributes": {"url": U1}}}, "teacher"),
    ("show a", "GET", A + "/{a}", None, "teacher"),
    ("show b", "GET", A + "/{b}", None, "teacher"),
    ("list", "GET", A + "?per_page=50", None, "teacher"),
]
