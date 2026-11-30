H = "text/html"
def cases(s):
    out = []
    for who in ("sa", "ra", "nobody"):
        for acct in ("site_admin", "self", str(s["sa_id"]), str(s["root_id"])):
            out.append((who, "GET", f"/accounts/{acct}/developer_keys", H))
            out.append((who, "GET", f"/accounts/{acct}/outcomes", H))
    return out
