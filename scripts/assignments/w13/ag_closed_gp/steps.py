G = "/api/v1/courses/{course}/assignment_groups/{group}"
steps = [
    ("teacher weight 401", "PUT", G, {"group_weight": 30}, "teacher"),
    ("admin weight", "PUT", G, {"group_weight": 40}, "admin"),
    ("admin rules", "PUT", G, {"rules": "drop_lowest:1"}, "admin"),
    ("show", "GET", G, None, "teacher"),
]
