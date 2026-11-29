mask = {"lti_context_id"}
U = "/courses/{course}/assignments/{a}/mute?status=false"
steps = [
    ("student 401", "PUT", U.replace("{a}", "{plain}"), [], "student"),
    ("unmute plain", "PUT", U.replace("{a}", "{plain}"), [], "teacher"),
    ("unmute moderated", "PUT", U.replace("{a}", "{mod}"), [], "teacher"),
    ("unmute not muted", "PUT", U.replace("{a}", "{unmuted}"), [], "teacher"),
    ("mute plain", "PUT", "/courses/{course}/assignments/{plain}/mute?status=true", [], "teacher"),
]
