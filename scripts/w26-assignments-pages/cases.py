"""Assignment show parity, including all rows written by a GET."""
import runpy
from pathlib import Path

Case = runpy.run_path(str(Path(__file__).resolve().parents[1] / "timeparse/cases.py"))["Case"]


def pages(s):
    for key, viewers in [
        ("fr_locked", ["fr", "teach", "outsider", None]),
        ("future", ["fr", "stu", "frteach"]),
        ("timed", ["fr", "stu", "teach"]),
        ("unpublished", ["fr", "teach"]),
        ("tool_rubric", ["teach", "stu", "frteach", "fr", "outsider", None]),
        ("a2_tool", ["fr", "a2en", "outsider", None]),
        ("a2_locked", ["fr"]),
        ("quiz", ["stu", "teach"]),
        ("native", ["stu", "teach"]),
        ("enh_tool", ["teach", "stu"]),
        ("graded", ["stu"]),
    ]:
        course = s["a2c" if key.startswith("a2_") else "enh" if key in ("enh_tool", "native") else "course"]
        for who in viewers:
            yield Case(f"{key} {who}", f"/courses/{course}/assignments/{s[key]}", who, write=True)
    tool = f"/courses/{s['course']}/assignments/{s['tool_plain']}"
    yield Case("module item", f"{tool}?module_item_id={s['mod_item']}", "stu", write=True)
    for display in ("borderless", "in_rce", "full_width", "in_nav_context", "full_width_with_nav"):
        yield Case(display, f"{tool}?display={display}", "teach", write=True)


SETS = {"pages": lambda s: list(pages(s))}
