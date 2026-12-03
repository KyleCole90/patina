# w16 groups-a (slot 1)

2026-12-03. Log: /scratch/wave16-leftovers/groups-a/LOG.md.

**`Fallback(` sites in routes/groups_collab (+ groups_collab.rs): 455 before (c5f1a63fe3e), 438 after.**
The handlers lost 27 sites. The new shared helper (`before.rs`) adds 10 narrower guards (referer, session
state, format, cross-shard id, special account ids, LTI conference placement).

## What changed
- `e2c2b258b95` shared, in `groups_collab/before.rs`:
  - `page_context`: `require_user`'s login redirect, then `get_context`'s 404 page for a missing,
    deleted or non-numeric course, group or account. Courses reuse `courses::page_course_id`.
  - `conferences_require_config`: the flash redirect that `require_config` sends.
  - `context_not_found`: the 404 page in the context's layout, with crumbs cleared.
  - `find_id`: the Switchman `find` cast. Probes showed that `1x` is a 404, not id 1.
  - `flash_redirect(_with)`: replaces the copies in conf_join and conf_extra.
- `061d9a6311a` call sites:
  - The `non-numeric id` family (17 of 19 sites): groups, collaborations, lti_collaborations,
    conferences (index, show, join, settings), groups/new, account groups, and group show.
  - `conferences require_config redirect` on the 6 HTML pages.
  - `conference not found` on show, join and settings (4 sites).
  - `collaborations not configured redirect` on the HTML index.
  - The redirects that run before `cache_buster` send `no-cache` with no Pragma, as Rails does.

## Gates
- Gate 1 (`rust/scripts/groups-a/run.sh`, slot 1, HTTP plus full DB rows; teacher, student,
  outsider and logged-out cases):
  - `gnotfound`: 139/139.
  - `confnf` (seed_conf.rb, BigBlueButton enabled): 52/60. All 8 diffs are success paths this
    change didn't touch, and they are left for later work:
    - Group conference show redirects to the group. Rails redirects to the course.
    - The `current_conferences` JSON key order on the index page.
    - The outsider 401 page is missing the cookie-consent script.
  - Rails agreed with itself in every case.
- Gate 2, check-suite ids in external and rust modes: 13 files, 303 examples, 0 failures.
  - API: conferences_api 16, collaborations_api 18, groups_api 117.
  - Selenium: big_blue_button_conference 17, conference 6, the 4 collaborations files 15,
    groups_pages_student 60, groups_pages_teacher 43, groups_navigation 4, manage_new_groups 7.
- Gate 4 (own target dir `/scratch/cargo/w16-groups-a-neg`, 404 branch made to fall back): Rails
  served 56 of the 139 gnotfound requests, against 8 with the real build.
- write-safety check.py: 0.

## Left, and why
- 428 handler sites. Most have a reason that appears only once.
- The next families to port:
  - The `context not found` families on web writes (collaborations and conferences create and
    update, web group create, update and destroy; about 17 sites). These are Call-based
    handlers, so the 404 page needs a Req or the original headers.
  - API `conference not found` (recording, delete_recording, destroy, update): their HTML-format
    branch needs the same treatment.
  - The `collaborations not configured redirect` sites on API handlers.
  - Unauthorized HTML on writes (about 20 sites): the files 401 marker only works for GET.
- Student view (15 sites): the seed has no student-view session.
