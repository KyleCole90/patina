accept = "text/html"
full = True
Q = "return_type=lti_launch_url&url=http://www.example.com&title=lti+link&text=lti+embedded+link"
steps = [
    ("teacher lti_launch_url", "GET", "/courses/{course}/external_content/success/external_tool_dialog?" + Q, None, "teacher"),
    ("student lti_launch_url", "GET", "/courses/{course}/external_content/success/external_tool_dialog?" + Q, None, "s1"),
]
