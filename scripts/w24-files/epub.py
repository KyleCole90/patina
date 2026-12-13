"""ePub export with no job progress (run with SEED=seed_epub.rb after seed.rb)."""
CASES = [
    ("epub index no progress", "GET", "/api/v1/epub_exports", "teacher", {"accept": "application/json"}),
    ("epub show no progress", "GET", f"/api/v1/courses/{c}/epub_exports/{S['epub']}", "teacher", {"accept": "application/json"}),
]
