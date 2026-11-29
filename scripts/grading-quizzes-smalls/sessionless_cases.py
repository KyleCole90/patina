def cases(s):
    base = f"/api/v1/courses/{s['c']}/external_tools/sessionless_launch?id={s['tool']}&launch_type=assessment&assignment_id="
    out = []
    for who in ("t", "s"):
        for aid in ("-1", "abc", "1~x", "99999999", ""):
            out.append((who, "GET", base + aid))
    return out
