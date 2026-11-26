# Wave 9: page-shell (slot 3)

Opus low, 2026-11-26, 15:49 to 17:10 UTC.

## Done
- `course state or root` (80 in cp8): almost none were deleted
  courses. Specs use `account_model`, so the course sits under another
  root account, and Rails' `get_context` finds it anyway. New
  `CourseShell::load_any_root` (shared, backwards-compatible, own
  commit `47bce0e99bc`). It adds the course's root to the policy scope,
  and only handlers that opt in use it. `wiki_pages` (index, show,
  edit, revisions; about 55 of the 80) opt in and now read
  `immersive_reader_wiki_pages` and `outcome_alignment_non_scoring_content`
  from the course's root like Rails (`ae76fec88c9`). Courses, quizzes,
  settings, users, copy and migrations still fall back: about 28 files
  read `shell.root`/`root_settings` where Rails reads
  `@context.root_account` (for example, the `INVITE_USERS_URL`
  open_registration check in `courses/html.rs`). Each needs an audit
  before it opts in.
- Deleted courses still fall back (Rails' 404 page is not ported).

## Gates
1. `SLOT=3 rust/scripts/page-shell/run.sh`: new `root` cases. Cross-root
   pages index, show, edit and revisions are identical to Rails. A
   domain-root admin and an outsider are refused by Rails, and Rust
   falls back on both. The other courses' pages fall back as expected.
   Known diffs that also happen on same-root courses, not mine:
   the quizzes index crumb is an absolute URL (slot 12), and on a
   missing page's edit, `ENV.WIKI_PAGE.html_url` ends `/pages/bar`,
   but Rails gives `/pages` (slot 10). The older diff on
   `/accounts/:id/settings` (slot 11) is unchanged.
2. both-modes slot 3, check-suite ids of `wiki_pages_spec`,
   `wiki_page_accessibility_spec`, `content_security_policy_spec`:
   53/53 external, 53/53 rust.
3. Rust log during gate 2: 544 `served="rust"`. `course state or root`
   is down to 5 (all non-pages paths).
4. Negative control: not run (time).

## Left
- `course state or root` on non-pages handlers (about 25), plus deleted
  courses (these need the 404 page: layout, `not_found_index` bundle,
  `session[:last_error_id] = nil` cookie write; 404 has no
  ErrorReport, since its category is ignored).
- `GET /api/session` (51): an RCS request that reaches Canvas, so it
  is Rails' routing 404. Not started.
- `user locale, time zone or pronouns` (78), `LTI tools` (76),
  `page views` (67, needs the page_views writes when
  `enable_page_views` is set), `HTML login error page` (12).

## Security
Cross-root is opt-in. Refusals still go to Rails. The policy scope
adds the course's root account, so domain-root admins get no rights on
another root's course (verified with the admin case).
