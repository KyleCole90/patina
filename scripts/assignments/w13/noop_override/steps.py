new_id_paths = [("id",)]
O = "/api/v1/courses/{course}/assignments/{x}/overrides"
steps = [
    ("noop null", "POST", O.replace("{x}", "{a}"), {"assignment_override": {"noop_id": None}}, "teacher"),
    ("noop 1", "POST", O.replace("{x}", "{b}"), {"assignment_override": {"noop_id": "1"}}, "teacher"),
    ("noop abc", "POST", O.replace("{x}", "{c}"), {"assignment_override": {"noop_id": "abc"}}, "teacher"),
    ("noop 12x", "POST", O.replace("{x}", "{a}"), {"assignment_override": {"noop_id": "12x"}}, "teacher"),
]
