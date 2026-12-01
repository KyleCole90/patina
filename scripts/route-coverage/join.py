#!/usr/bin/env python3
"""Join Rails routes with the Rust router, traffic counts and a tier.

rust_registered: yes when a Rust route with the same verb has the same
shape (literal for literal, param for param); param when Rust only
catches it through a parameter segment (e.g. /courses/new on
/courses/{id}); no otherwise.
"""
import re, sys, collections

summary = sys.argv[1] == "--summary"
if summary: sys.argv.pop(1)
work, owned_file = sys.argv[1], sys.argv[2]

def segs(p): return [s for s in p.split("/") if s]

rust = collections.defaultdict(list)
for line in open(f"{work}/rust.tsv"):
    v, p = line.rstrip("\n").split("\t")
    rust[v].append(segs(p))

def variants(spec):
    # expand optional groups "(...)": without and with each
    m = re.search(r"\(([^()]*)\)", spec)
    if not m: return [spec]
    return variants(spec[:m.start()] + spec[m.end():]) + variants(spec[:m.start()] + m.group(1) + spec[m.end():])

def classify(verb, spec):
    best = "no"
    for var in variants(spec):
        rs = segs(var)
        for cand in rust.get(verb, []):
            glob = cand and cand[-1].startswith("{*")
            if not glob and len(cand) != len(rs): continue
            kind = "yes"
            for i, c in enumerate(cand):
                if c.startswith("{*"): break
                if i >= len(rs): kind = None; break
                r = rs[i]
                rparam = r.startswith(":") or r.startswith("*")
                if c.startswith("{"):
                    if not rparam: kind = "param"
                elif rparam or not seg_eq(r, c):
                    kind = None; break
            if kind == "yes": return "yes"
            if kind == "param": best = "param"
    return best

def seg_eq(rails, lit):
    # Rails allows a param inside a segment ("by_:group", ":id.:type")
    if ":" not in rails: return rails == lit
    return re.fullmatch(re.sub(r":\w+", ".+", re.escape(rails).replace("\\:", ":")), lit) is not None

def norm(spec): return re.sub(r":\w+", ":id", spec)

owned = set()
for line in open(owned_file):
    m = re.match(r'\s*\d+\s+(\w+)\s+path="([^"]+)"', line)
    if m: owned.add((m.group(1), m.group(2)))

def count(raw):
    c = collections.Counter()
    for line in open(raw): c[tuple(line.rstrip("\n").split("\t"))] += 1
    return c
suite, prox = count(f"{work}/suite_raw.tsv"), count(f"{work}/proxied_raw.tsv")
hits, phits = collections.Counter(), collections.Counter()
for line in open(f"{work}/recognized.tsv"):
    v, p, tmpl, ctl, act = line.rstrip("\n").split("\t")
    key = (v, tmpl, f"{ctl}#{act}")
    hits[key] += suite[(v, p)]; phits[key] += prox[(v, p)]

HIGH = re.compile(r"^(courses|assignments|submissions(/.*)?|discussion_topics|discussion_topics_api|discussion_entries|context_modules|wiki_pages|wiki_pages_api|files|folders|quizzes/.*|conversations|calendar_events|calendar_events_api|calendars2?|gradebooks|grading_standards|enrollments_api|groups|announcements|planner|planner_notes|planner_overrides|users|profile|context|login/canvas|login|logout|announcements_api|assignments_api|assignment_groups|assignment_groups_api|submissions_api|submission_comments_api|course_paces|outcome_results|rubrics|rubric_associations|rubric_assessments|section_tabs|tabs|pages|dashboard|discussion_entries|media_objects|courses_api|users_api|files_api|eportfolios|grading_periods|smart_search|course_reports|lti/ims/.*|external_tools|discussion_topic_users|module_items|content_tags|communication_channels|notification_preferences|favorites|accessibility|brand_configs|conversation_batches|appointment_groups|collaborations|conferences|web_conferences|learning_object_dates|sections|course_sections|peer_reviews|peer_reviews_api|self_enrollments|outcomes_api|quiz_submissions_api|quiz_questions|quiz_submission_questions|quiz_submission_files|course_nicknames|users/.*|user_observees|observer_alerts|anonymous_submissions|comment_bank_items|gradebook_.*|grade_change_audit_api|custom_gradebook_columns.*|late_policy|post_policies.*|moderation_set|provisional_grades|grading_period_sets|assignment_overrides|context_module_items_api|content_exports.*|content_migrations|progress|graphql|media_tracks|canvadoc_sessions|file_previews|submission_comments|course_pacing.*|block_editor.*|quizzes_next.*|translation|rich_content_api|jwts|inst_access_tokens|internet_image|usage_rights|search|activity_stream.*|todo.*)$")
LOW = re.compile(r"^(accounts|account_.*|admins|sub_accounts|sis_.*|developer_keys|lti/(?!ims).*|plugins|test/.*|jobs.*|terms|authentication_providers|account_authorization_configs|.*report.*|role_overrides|feature_flags|errors|info|developer_key.*|scopes_api|brand_.*|services_api|global_.*|site_admin.*|crocodoc.*|legal_information|selection_test|oauth2_provider|oauth_proxy|saml.*|ldap.*|.*audit.*|pseudonyms|user_lists|outcome_proficiency.*|csp_settings|disable_post_to_sis.*|epub_exports|external_feeds|.*lti.*|.*tool_proxy.*|learn_platform.*|microsoft_sync.*|smart_search_.*|horizon.*|career.*|.*migration.*|.*analytics.*|.*translations?_.*)$")
def tier(ctl, verb, path):
    if ctl in ("test/mock_lti",) or path.startswith("/test/"): return "low"
    if LOW.match(ctl): return "low"
    if HIGH.match(ctl):
        # account-context copies of course pages are admin traffic
        return "medium" if re.match(r"(/api/v1|/api/lti)?/accounts/", path) else "high"
    return "medium"

rows = []
for line in open(f"{work}/rails.tsv"):
    v, p, ca = line.rstrip("\n").split("\t")
    if any((v, norm(x)) in owned for x in variants(p)): continue
    ctl = ca.split("#")[0]
    rows.append((v, p, ca, classify(v, p), hits[(v, p, ca)], phits[(v, p, ca)], tier(ctl, v, p)))
rows = sorted(set(rows), key=lambda r: ({"high": 0, "medium": 1, "low": 2}[r[6]], r[3] != "no", -r[4], r[1], r[0]))

if summary:
    c = collections.Counter((r[6], r[3]) for r in rows)
    print(f"routes {len(rows)} (owned by other w16 workers excluded: {len(owned)} paths)")
    for t in ("high", "medium", "low"):
        print(f"  {t}: " + " ".join(f"{k}={c[(t, k)]}" for k in ("yes", "param", "no")))
    print("unregistered with check-suite hits:", sum(1 for r in rows if r[3] != "yes" and r[4]))
else:
    print("verb\tpath\tcontroller#action\trust_registered\tcheck_suite_hits\tproxied_hits\ttier")
    for r in rows: print("\t".join(map(str, r)))
