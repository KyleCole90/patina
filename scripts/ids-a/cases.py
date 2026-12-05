"""Gate 1 for ids-a: odd id forms (non-numeric, `0~n`, other shard, SIS)
on each route whose id fallback was removed, as an authorized user, a
refused user and logged out. Seed: shard-lookups' (courses-a plus SIS ids).
Each `cases_<group>.py` adds its sets to SETS; `extra_seed_<group>.rb`
files add rows (they print a JSON object merged into the seed)."""
import glob, importlib.util, os, sys
_HERE = os.path.dirname(os.path.abspath(__file__))
_spec = importlib.util.spec_from_file_location("shard_lookups_cases", os.path.join(_HERE, "..", "shard-lookups", "cases.py"))
_prev = importlib.util.module_from_spec(_spec)
_self = sys.modules.get(__name__)
_spec.loader.exec_module(_prev)
sys.modules["cases"] = _self
Case = _prev.Case
SETS = {}
HTML = "text/html"

# Odd forms of an id `n`: what `find`, `where(id:)`, `api_find` and
# `to_i` each read differently.
def odd_forms(n):
    return [f"{n}abc", f"0~{n}", f"1~{n}", str(10**13 + n), "abc", "-1", f"%20{n}", "sis_course_id:x"]


def cases(name, tmpl, forms, whos, accept="application/json", **kw):
    from urllib.parse import quote
    return [Case(f"{name} {f} {w}", tmpl.format(X=quote(f, safe="%~:")), w, accept=accept, **kw)
            for f in forms for w in whos]


for _f in sorted(glob.glob(os.path.join(_HERE, "cases_*.py"))):
    _g = {"Case": Case, "SETS": SETS, "HTML": HTML, "odd_forms": odd_forms, "cases": cases}
    exec(compile(open(_f).read(), _f, "exec"), _g)
