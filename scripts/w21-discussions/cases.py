"""Gate 1 cases for w21 discussions (slot 12)."""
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
    write: bool = False
    rows: object = None


HTML = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"


def html_rewriter(s):
    c, att, mp, rp = s["course"], s["att"], s["media_page"], s["rich_page"]
    qs, qq, tok, attempt = s["qs"], s["qq"], s["qs_token"], s["qs_attempt"]
    iframe_abs = (
        f'<p><iframe style="width: 480px; height: 300px;" title="Video player" '
        f'src="http://www.example.com/media_attachments_iframe/{att}?type=video&amp;embedded=true" '
        f'allowfullscreen="allowfullscreen"></iframe></p>'
    )
    iframe_rel = f'<p><iframe src="/media_attachments_iframe/{att}?type=video&amp;embedded=true"></iframe></p>'
    media_in = (
        '<p><video class="instructure_inline_media_comment" data-media_comment_id="mid_studio_1" '
        'controls="controls"><track kind="subtitles"></video></p>'
        '<p><a class="instructure_inline_media_comment" id="media_comment_mid_studio_1" '
        'href="/media_objects/mid_studio_1"><span>old</span></a></p>'
        '<p><a href="http://www.example.com/foo bar">space</a></p>'
    )
    nul_in = '<p>hello\x00world</p><p title="a\x00b">x</p>'

    out = [
        # 1. process_incoming_html_content (cp20 wiki_pages_media_spec + media tag + NUL + space URL)
        Case("page put iframe abs teacher", f"/api/v1/courses/{c}/pages/{mp}", "teacher", "PUT", write=True,
             form={"wiki_page[body]": iframe_abs}),
        Case("page put iframe rel teacher", f"/api/v1/courses/{c}/pages/{mp}", "teacher", "PUT", write=True,
             form={"wiki_page[body]": iframe_rel}),
        Case("page put iframe s1 unauth", f"/api/v1/courses/{c}/pages/{mp}", "s1", "PUT", write=True,
             form={"wiki_page[body]": iframe_abs}),
        Case("page put iframe logged out", f"/api/v1/courses/{c}/pages/{mp}", None, "PUT", write=True,
             form={"wiki_page[body]": iframe_abs}),
        Case("page put media_comment anchor", f"/api/v1/courses/{c}/pages/{mp}", "teacher", "PUT", write=True,
             form={"wiki_page[body]": media_in}),
        Case("page put nul byte", f"/api/v1/courses/{c}/pages/{mp}", "teacher", "PUT", write=True,
             form={"wiki_page[body]": nul_in}),

        # 2. api_user_content (cp20 quiz_submission_questions MultipleDropdowns <select>)
        Case("quiz questions multiple_dropdowns s1", f"/api/v1/quiz_submissions/{qs}/questions", "s1"),
        Case("quiz answer multiple_dropdowns s2 unauth", f"/api/v1/quiz_submissions/{qs}/questions", "s2", "POST", write=True,
             json_body={
                 "validation_token": tok,
                 "attempt": attempt,
                 "quiz_questions": [{"id": qq, "answer": {"b1": 4390}}],
             }),
        Case("quiz answer multiple_dropdowns logged out", f"/api/v1/quiz_submissions/{qs}/questions", None, "POST", write=True,
             json_body={"validation_token": tok, "attempt": attempt}),

        # 3. api_user_content: <select>, media tracks, external host, fragment, dup query, public_to_auth_users
        Case("rich page show teacher", f"/api/v1/courses/{c}/pages/{rp}", "teacher"),
        Case("rich page show s1", f"/api/v1/courses/{c}/pages/{rp}", "s1"),
        Case("rich page show outsider unauth", f"/api/v1/courses/{c}/pages/{rp}", "outsider"),
        Case("rich page show logged out", f"/api/v1/courses/{c}/pages/{rp}", None),

        # 4. user_content HTML page: equation_image hidden-readable strip & media comment untouched
        Case("syllabus html equation and media teacher", f"/courses/{c}/assignments/syllabus", "teacher", accept=HTML),
        Case("syllabus html equation and media s1", f"/courses/{c}/assignments/syllabus", "s1", accept=HTML),
        Case("syllabus html equation and media outsider", f"/courses/{c}/assignments/syllabus", "outsider", accept=HTML),
        Case("syllabus html equation and media logged out", f"/courses/{c}/assignments/syllabus", None, accept=HTML),
    ]
    return out


def mentions(s):
    c, mt, me, mep = s["course"], s["m_topic"], s["m_entry"], s["m_entry_plain"]
    s1, s2 = s["s1"], s["s2"]
    msg_create = (
        f'<p id="drop_me">Hello <span class="mceNonEditable mention" data-mention="{s1}">@Student One</span> '
        f'<a class="instructure_inline_media_comment" id="media_comment_mid_studio_1" href="/media_objects/mid_studio_1">v</a></p>'
    )
    msg_update = (
        f'<p>Updated <span class="mceNonEditable mention" data-mention="{s2}">@Student Two</span></p>'
    )
    gql_body = {
        "operationName": "GetDiscussionEntries",
        "query": (
            "query GetDiscussionEntries($id: ID!) { "
            "discussionTopic(id: $id) { "
            "discussionEntriesConnection { nodes { _id message } } "
            "} }"
        ),
        "variables": {"id": str(mt)},
    }
    return [
        Case("entry create with mention and id teacher", f"/api/v1/courses/{c}/discussion_topics/{mt}/entries",
             "teacher", "POST", write=True, form={"message": msg_create}),
        Case("entry reply with mention teacher", f"/api/v1/courses/{c}/discussion_topics/{mt}/entries/{mep}/replies",
             "teacher", "POST", write=True, form={"message": msg_create}),
        Case("entry update adding mention teacher", f"/api/v1/courses/{c}/discussion_topics/{mt}/entries/{mep}",
             "teacher", "PUT", write=True, form={"message": msg_update}),
        Case("entry create with mention outsider unauth", f"/api/v1/courses/{c}/discussion_topics/{mt}/entries",
             "outsider", "POST", write=True, form={"message": msg_create}),
        Case("entry create with mention logged out", f"/api/v1/courses/{c}/discussion_topics/{mt}/entries",
             None, "POST", write=True, form={"message": msg_create}),
        Case("graphql discussion entry mention and attachment teacher", "/api/graphql",
             "teacher", "POST", json_body=gql_body),
        Case("graphql discussion entry mention and attachment s1", "/api/graphql",
             "s1", "POST", json_body=gql_body),
    ]


def group_html(s):
    cg, cgt, cgta, cgtd = s["c_group"], s["c_group_topic"], s["c_group_topic_att"], s["c_group_topic_del"]
    ag, agt = s["a_group"], s["a_group_topic"]
    return [
        Case("group topic show course group teacher", f"/groups/{cg}/discussion_topics/{cgt}", "teacher", accept=HTML, write=True),
        Case("group topic show course group s1", f"/groups/{cg}/discussion_topics/{cgt}", "s1", accept=HTML, write=True),
        Case("group topic show course group outsider unauth", f"/groups/{cg}/discussion_topics/{cgt}", "outsider", accept=HTML),
        Case("group topic show course group logged out", f"/groups/{cg}/discussion_topics/{cgt}", None, accept=HTML),
        Case("group topic show course group deleted", f"/groups/{cg}/discussion_topics/{cgtd}", "teacher", accept=HTML),
        Case("group topic show account group teacher", f"/groups/{ag}/discussion_topics/{agt}", "teacher", accept=HTML, write=True),
        Case("group topic show account group mobile embed", f"/groups/{ag}/discussion_topics/{agt}?embed=true", "teacher", accept=HTML, write=True),
        Case("group topic new course group teacher", f"/groups/{cg}/discussion_topics/new", "teacher", accept=HTML),
        Case("group topic new account group teacher", f"/groups/{ag}/discussion_topics/new", "teacher", accept=HTML),
        Case("group topic edit course group teacher", f"/groups/{cg}/discussion_topics/{cgt}/edit", "teacher", accept=HTML),
        Case("group topic edit course group att teacher", f"/groups/{cg}/discussion_topics/{cgta}/edit", "teacher", accept=HTML),
        Case("group topic edit course group deleted", f"/groups/{cg}/discussion_topics/{cgtd}/edit", "teacher", accept=HTML),
        Case("group topic edit course group outsider unauth", f"/groups/{cg}/discussion_topics/{cgt}/edit", "outsider", accept=HTML),
        Case("group topic edit account group teacher", f"/groups/{ag}/discussion_topics/{agt}/edit", "teacher", accept=HTML),
    ]


def pages(s):
    bc, bp, bg, bgp = s["be_course"], s["be_page"], s["be_group"], s["be_group_page"]
    ep, epa, epd, epc = s["ep"], s["ep_entry_allow"], s["ep_entry_deny"], s["ep_comment"]
    return [
        Case("be course pages index teacher", f"/courses/{bc}/pages", "teacher", accept=HTML),
        Case("be course front_page teacher", f"/courses/{bc}/wiki", "teacher", accept=HTML),
        Case("be course page show teacher", f"/courses/{bc}/pages/{bp}", "teacher", accept=HTML),
        Case("be course page edit teacher", f"/courses/{bc}/pages/{bp}/edit", "teacher", accept=HTML),
        Case("be course page edit s1 unauth redirect", f"/courses/{bc}/pages/{bp}/edit", "s1", accept=HTML),
        Case("be course page edit outsider unauth", f"/courses/{bc}/pages/{bp}/edit", "outsider", accept=HTML),
        Case("be course page revisions teacher", f"/courses/{bc}/pages/{bp}/revisions", "teacher", accept=HTML),
        Case("be course page revisions s1 unauth redirect", f"/courses/{bc}/pages/{bp}/revisions", "s1", accept=HTML),
        Case("be course page revisions missing", f"/courses/{bc}/pages/does-not-exist/revisions", "teacher", accept=HTML),
        Case("be group pages index teacher", f"/groups/{bg}/pages", "teacher", accept=HTML),
        Case("be group front_page teacher", f"/groups/{bg}/wiki", "teacher", accept=HTML),
        Case("be group page show teacher", f"/groups/{bg}/pages/{bgp}", "teacher", accept=HTML),
        Case("be group page edit teacher", f"/groups/{bg}/pages/{bgp}/edit", "teacher", accept=HTML),
        Case("be group page revisions teacher", f"/groups/{bg}/pages/{bgp}/revisions", "teacher", accept=HTML),
        Case("be group page revisions missing", f"/groups/{bg}/pages/no-such-page/revisions", "teacher", accept=HTML),
        Case("api scheduled page publication", f"/api/v1/courses/{bc}/pages", "teacher", "POST", write=True,
             form={"wiki_page[title]": "Sched Page", "wiki_page[body]": "<p>later</p>", "wiki_page[publish_at]": "2026-06-01T12:00:00Z"}),
        Case("page comment create unauth deny", f"/eportfolios/{ep}/entries/{epd}/comments", "s1", "POST", write=True,
             form={"page_comment[message]": "nope"}),
        Case("page comment create missing param", f"/eportfolios/{ep}/entries/{epa}/comments", "s1", "POST", write=True,
             form={"other": "1"}),
        Case("page comment destroy non-owner", f"/eportfolios/{ep}/entries/{epa}/comments/{epc}", "s1", "DELETE",
             accept="application/json", write=True),
    ]


def commit3(s):
    c, mt = s["course"], s["m_topic"]
    cg, cgt = s["c_group"], s["c_group_topic"]
    ag, agt = s["a_group"], s["a_group_topic"]
    ep, epa = s["ep"], s["ep_entry_allow"]
    long_title = "T" * 256
    long_comment = "C" * 65536
    return [
        Case("group topics index account group teacher", f"/groups/{ag}/discussion_topics", "teacher", accept=HTML, write=True),
        Case("group topics index course group teacher", f"/groups/{cg}/discussion_topics", "teacher", accept=HTML, write=True),
        Case("group topics index course group outsider unauth", f"/groups/{cg}/discussion_topics", "outsider", accept=HTML),
        Case("group topic edit course group mobile embed", f"/groups/{cg}/discussion_topics/{cgt}/edit?embed=true", "teacher", accept=HTML),
        Case("group topic new account group mobile embed", f"/groups/{ag}/discussion_topics/new?embed=true", "teacher", accept=HTML),
        Case("topic create title too long", f"/api/v1/courses/{c}/discussion_topics", "teacher", "POST", write=True,
             form={"title": long_title, "message": "<p>hi</p>"}),
        Case("topic create invalid discussion_type", f"/api/v1/courses/{c}/discussion_topics", "teacher", "POST", write=True,
             form={"title": "Bad Type", "discussion_type": "bogus"}),
        Case("topic update title too long", f"/api/v1/courses/{c}/discussion_topics/{mt}", "teacher", "PUT", write=True,
             form={"title": long_title}),
        Case("topic update invalid discussion_type", f"/api/v1/courses/{c}/discussion_topics/{mt}", "teacher", "PUT", write=True,
             form={"discussion_type": "bogus"}),
        Case("page comment create too long json", f"/eportfolios/{ep}/entries/{epa}/comments", "s1", "POST",
             accept="application/json", write=True, form={"page_comment[message]": long_comment}),
        Case("page comment create too long html", f"/eportfolios/{ep}/entries/{epa}/comments", "s1", "POST",
             accept=HTML, write=True, form={"page_comment[message]": long_comment}),
        Case("account group topic view include_enrollment_state",
             f"/api/v1/groups/{ag}/discussion_topics/{agt}/view?include_enrollment_state=true", "teacher"),
    ]


SETS = {
    "html_rewriter": html_rewriter,
    "mentions": mentions,
    "group_html": group_html,
    "pages": pages,
    "commit3": commit3,
}
