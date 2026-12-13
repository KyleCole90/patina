"""Gate 1 cases for w22 discussions (slot 12)."""
from dataclasses import dataclass, field


@dataclass
class Case:
    name: str
    path: str
    who: str = None
    method: str = "GET"
    accept: str = "application/json, text/javascript, */*; q=0.01"
    headers: dict = field(default_factory=dict)
    form: dict = None
    json_body: object = None
    upload: tuple = None
    write: bool = False
    rows: object = None


HTML = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"



def m(*ids):
    return "<p>hi " + " ".join(f'<span class="mceNonEditable mention" data-mention="{i}">@u{i}</span>' for i in ids) + "</p>"


def deep(tag, n):
    return f"<{tag}>" * n + "x" + f"</{tag}>" * n


def gate(s):
    c, g = s["course"], s["grp"]
    api = f"/api/v1/courses/{c}"
    t = f"{api}/discussion_topics/{s['topic']}"
    cases = [
        Case("entry mentions", f"{t}/entries", "s1", "POST", write=True,
             form={"message": m(s["s2"], s["s3"], s["outsider"], s["teacher"], s["s1"])}),
        Case("entry no mentions", f"{t}/entries", "s1", "POST", write=True, form={"message": "<p>plain</p>"}),
        Case("reply mention", f"{t}/entries/{s['s2_entry']}/replies", "s1", "POST", write=True,
             form={"message": m(s["s2"], s["s3"])}),
        Case("update adds mentions", f"{t}/entries/{s['s1_entry']}", "s1", "PUT", write=True,
             form={"message": m(s["s2"], s["outsider"])}),
        Case("teacher update mentions author", f"{t}/entries/{s['s1_entry']}", "teacher", "PUT", write=True,
             form={"message": m(s["s1"], s["s3"])}),
        Case("web update adds mention", f"/courses/{c}/discussion_entries/{s['s1_entry']}", "s1", "PUT", write=True,
             form={"discussion_entry[message]": m(s["s3"])}),
        Case("anon entry mention", f"{api}/discussion_topics/{s['anon']}/entries", "s1", "POST", write=True,
             form={"message": m(s["s2"], s["teacher"])}),
        Case("rip entry mention", f"{api}/discussion_topics/{s['rip']}/entries", "s2", "POST", write=True,
             form={"message": m(s["s3"], s["s1"])}),
        Case("rip update mention", f"{api}/discussion_topics/{s['rip']}/entries/{s['rip_entry']}", "s1", "PUT", write=True,
             form={"message": m(s["s3"])}),
        Case("group entry mention", f"/api/v1/groups/{g}/discussion_topics/{s['gtopic']}/entries", "s1", "POST", write=True,
             form={"message": m(s["s2"], s["s3"])}),
        Case("outsider entry", f"{t}/entries", "outsider", "POST", write=True, form={"message": m(s["s2"])}),
        Case("logged out entry", f"{t}/entries", None, "POST", write=True, form={"message": m(s["s2"])}),
        Case("entry select html", f"{t}/entries", "s1", "POST", write=True,
             form={"message": "<p>a<select><option>b<p>i</select>c</p><select><b>bold</b></select>"}),
        Case("entry 10001 deep", f"{t}/entries", "s1", "POST", write=True, form={"message": deep("b", 10001)}),
        Case("entry 10000 deep", f"{t}/entries", "s1", "POST", write=True, form={"message": deep("p", 10000)}),
        Case("entry 401 attrs", f"{t}/entries", "s1", "POST", write=True,
             form={"message": "<p " + " ".join(f'data-a{i}="v"' for i in range(401)) + ">x</p>"}),
        Case("entry 400 attrs", f"{t}/entries", "s1", "POST", write=True,
             form={"message": "<p " + " ".join(f'data-a{i}="v"' for i in range(400)) + ">x</p>"}),
    ]
    for k, tid in s["odd"].items():
        cases.append(Case(f"show uc {k}", f"{api}/discussion_topics/{tid}", "teacher"))
        cases.append(Case(f"page uc {k}", f"/courses/{c}/discussion_topics/{tid}", "teacher", accept=HTML))
    return cases


SETS = {"gate": gate}
