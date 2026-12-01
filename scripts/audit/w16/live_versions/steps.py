R = "/api/v1/courses/{course}/live_assessments/{assessment}/results"
steps = [
    ("results", "POST", R, {"results": [{"passed": True, "assessed_at": "2031-01-02T03:04:05Z", "links": {"user": "{s1}"}},
                                         {"passed": False, "assessed_at": "2031-01-02T03:04:05Z", "links": {"user": "{s2}"}}]}, "teacher"),
    ("more results", "POST", R, {"results": [{"passed": False, "assessed_at": "2031-01-03T03:04:05Z", "links": {"user": "{s1}"}}]}, "teacher"),
]
mask = {"id"}
