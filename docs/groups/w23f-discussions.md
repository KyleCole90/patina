# Wave 23 finisher: discussions and user content (slot 12)

Landed the wave 23 ungated patch as one request, 7328d8e2e86.
`Fallback(` in the area (routes/discussions*, user_content*) went
from 259 to 70. The cp22 runs already had zero proxies in this
area, so the proxied count stays at zero.

## Why one commit
The discussion handlers call the shared pieces in the same patch:
`committed_error` (an error page after a committed write that never
proxies), `user_content::file_path` (files/w16_routes.rs now
re-exports it), and the topic stream YAML ordering. Split requests
would not build alone (lesson 11).

## Gates (binary built from c731dce0fe0 plus the patch)
- Gate 1 wave23 caseset: 431 of 431 HTTP and full DB rows identical,
  all served by Rust, 0 proxied. Earlier builds showed 4 differences
  that flip between runs: `messageable_users` order (Rails
  `MessageableUser.where(id:)` has no ORDER BY) and participant
  insert order. Each was identical on its rerun.
- Gate 2, Rust mode: 75 check-suite files, 2,099 examples, 1 failure.
  The failure was the selective release assign-to tray selenium
  race; it passed on rerun in both modes. After each merge I reran
  the files hitting the changed code (topics/announcements API,
  user_content API, edit/show pages, announcements teacher,
  assignments discussion, submission types): all passed.
- Gate 4: dropped the topic_id scope on web entry delete. The mutant
  deleted an entry in the wrong topic (0 of 1); reverted and rebuilt.
- Write-safety: only the 3 old bookmarks sites.

## Merges with work that landed during the run
- error_pages.rs: kept upstream's anonymous principal, feed_problem
  user, 400 status and MIME, and moved them into `render_raised_page`.
- ops_wave7.rs: kept the GraphQL finisher's leading-order YAML
  framework. A REST update's order is now `update_leading(params)`.
  assignments/submittable.rs passes None (was false).
- users finisher's `user_content::format_message(s, locale)` replaced
  my copy. entries.rs passes "en", the same as the gated copy.
- rescue.rs, after_write.rs: kept both sides.

## Left (70 sites), by owner
- Assignments/grading: graded topic create/update/destroy, assignment
  params and validation, checkpoints, group graded show/edit, observer
  overrides, submit_homework, enhanced rubrics env.
- Calendar-dash: broadcast, mention and publish notifications.
- Groups/accessibility: CanvasSanitize, HTML rewrite and incoming
  content edge cases.
- LTI: asset processor discussions. Auth/shell: `_method` override,
  page without a login, referer broken-content report.
- Summary: Vault and encrypted credentials. Duplication: model copy.
No leftover patch: everything in ungated.patch landed.

Note: one `git checkout -m` made 2 autostash entries in the shared
refs/stash. I dropped exactly those two by message; the others are
untouched. Later merges used git merge-file.
