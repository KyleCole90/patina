"""Gate 1 cases for Batch 3 Atom public_feed routes (10 routes)."""
from cases import Case

def public_feeds_b3(s):
    out = []
    eu = s["e_s1_uuid"]
    tu = s["e_teacher_uuid"]
    gu = s["gm_s1_uuid"]
    uu = s["s1_uuid"]
    tid = s["topic"]
    for who in ["s1", None]:
        out += [
            Case(f"courses feed s1 {who}", f"/feeds/courses/enrollment_{eu}.atom", who, accept="application/atom+xml"),
            Case(f"courses feed teacher {who}", f"/feeds/courses/enrollment_{tu}.atom", who, accept="application/atom+xml"),
            Case(f"courses feed bad {who}", "/feeds/courses/enrollment_bogus.atom", who, accept="application/atom+xml"),
            Case(f"enrollments feed s1 {who}", f"/feeds/enrollments/enrollment_{eu}.atom", who, accept="application/atom+xml"),
            Case(f"enrollments feed bad {who}", "/feeds/enrollments/enrollment_bogus.atom", who, accept="application/atom+xml"),
            Case(f"forums feed course {who}", f"/feeds/forums/enrollment_{eu}.atom", who, accept="application/atom+xml"),
            Case(f"forums feed group {who}", f"/feeds/forums/group_membership_{gu}.atom", who, accept="application/atom+xml"),
            Case(f"forums feed bad {who}", "/feeds/forums/enrollment_bogus.atom", who, accept="application/atom+xml"),
            Case(f"topic entries feed {who}", f"/feeds/topics/{tid}/enrollment_{eu}.atom", who, accept="application/atom+xml"),
            Case(f"topic entries feed bad {who}", f"/feeds/topics/{tid}/enrollment_bogus.atom", who, accept="application/atom+xml"),
            Case(f"users feed s1 {who}", f"/feeds/users/user_{uu}.atom", who, accept="application/atom+xml"),
            Case(f"users feed bad {who}", "/feeds/users/user_bogus.atom", who, accept="application/atom+xml"),
        ]
    return out
