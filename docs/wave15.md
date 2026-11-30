# Wave 15: the proxied tail after checkpoint 14

Checkpoint 14 (HEAD `1a847fe44a0`) served 90,035 requests in Rust (99.64%) and proxied 330: 241 named `Fallback`s across 115 reasons, and 90 requests to routes Rust never registered. The goal is zero proxied requests.

Wave 15 is **9 workers on Opus low**: eight own a merged area, and one audits code that landed in waves 13 and 14. There is no time box. **Stop only when your area is done, or when the coordinator sends an explicit stop message.** Commit each target as soon as its gates pass, so stopping loses nothing.

Stop only when every fallback and unregistered route in your area is ported or is a real blocker:
- Rails behavior Rust can't reproduce deterministically (rows with no `ORDER BY`, random shuffles, random nonces, signed JWTs, ICU collation bytes).
- Work that depends on another area's code that hasn't landed.
- A plugin or external service the test setup doesn't have (BigBlueButton, Kaltura, LLM calls, Turnitin, canvadocs, lockdown browser, SNS).
- A fallback that exists only because a spec relies on Rails being slow (the `V2 ... reload 500ms debounce` reasons). Leave these alone; the coordinator handles them with Kyle.
- Rails writes an `ErrorReport` row with a Ruby backtrace in it.

Wave 14 reports already call many of the remaining reasons real blockers. Read your area's `rust/docs/groups/w14-*.md` first, and don't re-investigate a blocker unless you have a new idea for it.

**Where to find the work:**
- **Rankings:** `rust/oracle/checkpoints/cp14-ids/`: `fallbacks.txt`, `fallbacks-by-area.tsv` (area `?` means the reason string moved; grep for it), `fallback-specs.tsv`, `graphql-proxied.txt` and `unregistered.txt`.
- **Traffic:** `rust/runs/cp14-rust/traffic/*.tsv` lists every request each spec file sent.
- **Your area:** `grep -rn 'Fallback("' <your paths>`, ranked with `fallbacks.txt`.
- **Leftovers:** `/scratch/wave14-leftovers/<worker>/`. Re-verify any leftover on current HEAD before you commit it.

| Slot | Worker | Owns | Start with (cp14 requests) |
|---:|---|---|---|
| 1 | media | media attachment and media object routes, `routes/files*` media code | unregistered `GET /media_attachments_iframe/:id` (51) and `GET /media_attachments/:id/info` (6); `GET /some/image` (4) and `/courses/:id/pages/title/some/image` (1), where you check what the specs expect; then `kaltura startSession` and `users#media_download Kaltura client` only if they don't need Kaltura itself |
| 2 | assignments-show | `routes/assignments/pages.rs` and the other assignment HTML pages | `assignments#show complex override table` (6), `module overrides` (5), `plagiarism or annotation or asset_processor` (3), `external_tool quiz_lti` (2), `external_tool no matching tool` (1), unregistered `asset_processors/:id/reports/:id/launch` |
| 3 | assignments-writes | assignment APIs, `routes/assignments/` write paths, `crates/serializers/src/assignment*.rs` | `learning_object_dates update assignment checkpoints` (5), `page mastery paths noop` (3), `linked submittable or module tag` (3), the `assignment complex param` reasons (6), `external tool peer reviews` (2), the create/update/destroy/override tail (each 1), `assign_peer_reviews` |
| 4 | page-shell | `page/`, `api/`, `auth.rs`, `routes/auth*`, `session.rs`, `routes/chrome.rs` | `user locale, time zone or pronouns` (8), `course state or root` (6), `external/specialized login provider` (6), `non-form request body` (5), `non-HTML format` (4), `page without a login` (4), `course locale` (3), `root account locale` (3), `course time zone` (2), `login/canvas non-en locale`, `remember_me`, unregistered `POST /login/saml`, the locale tail, `masquerading`, `global announcements to render` |
| 5 | graphql | `routes/graphql/*` | `graphql: unported operation` (14; see `graphql-proxied.txt`), `GetProgressOverview course id count` (7), the `UpdateDiscussionTopic` reasons (5), `GetStudentAssignment` (4), the moderated gradebook pair (2), then the 1-request tail |
| 6 | discussions-groups | `routes/discussions*`, `routes/groups_collab*`, `routes/enrollments*`, `routes/courses*`, `routes/calendar*`, the notification writer | `collaborations web write HTML redirect` (3) plus unregistered POST course/group collaborations (3), `discussion_topic#update lock graded topic` (2) and `group_category_id`, `discussion_topic#duplicate`, unregistered POST discussion_topics/pages (2), `confirmations/:id/re_send` (2), `web_conference invitation notification`, `web_conference create calendar_event`, `assign_unassigned_members sync distribution notifications`, `enrollment reject with side effects` (2), `role not found`, `reset_test_student`, `become_user_id`, `roster_user profiles` |
| 7 | users-accounts | `routes/users*`, `routes/profile.rs`, `routes/accounts*`, `routes/dev_keys*`, `user_content.rs` | `profile#settings dismiss bouncing channel message` (2), `no site admin` (3), `csp_settings with external tools` (2), `external_integration_keys`, `LTI developer key`, `several access_tokens`, `users invalid page`, unregistered `users/:id/pseudonyms`, `users/self/tokens/:id` (2), `profile/null`, `accounts/:id/test_ldap_connections`; merge and SIS reactivation last, only if they fit |
| 8 | files-submissions-lti | `file_store.rs`, `routes/{files,eportfolios,submissions,gradebook,speedgrader,lti,quizzes}*`, `crates/serializers/src/submission*.rs` | `submissions/show_preview HTML template` (2), `submissions_zip_upload not multipart` (2), unregistered `assignments/:id/files/:id/inline_view` (2), `file_session session near a logout` (2), `resource_selection complex param`, `due_at for an observer` (2), `api_user_content`, `insufficient scopes on access token`, unregistered `courses/:id/search` (2) |
| 9 | audit | read-mostly; fixes go in small commits in their owners' files | see "The audit" below |

A fallback reason can live in a shared file (`page/`, `api/`, `ctx.rs`, a serializer). Change shared code only in ways that stay backwards-compatible, in its own small commit, and name it in the report. If a reason in your table turns out to live in another worker's paths, leave it to them.

## The audit (slot 9)

Each check below names a class of bug that has already happened once. For each one: find every instance on HEAD, prove each with a both-modes run or a Gate 1 parity check, fix the real ones in small commits, and list the rest in the report with the evidence that they are fine.
1. **Nil parameters.** `2d8d7d1a46e` made a query or form key without `=` read as nil, as Rack does. The provisional-grade status action then answered 400 where Rails answers 404 (fixed in `6bd6fdf65c9`). Find every handler that treats `params.get(..) == None` as "key missing". Rails' `params.fetch` and `params.require` behave differently from `params[:x]` when the key is present but nil.
2. **Write then Fallback.** A handler that writes to the database and then returns `Err(Fallback(..))` makes Rails do the write again. `64166899b71` fixed one case. Find every path where a write can happen before a fallback.
3. **Missing version rows.** Rails writes a `versions` row each time it saves a rubric assessment, and Rust's create and publish paths never have. Fix that, then find other models Rails versions (`simply_versioned` / `has_versions`) whose Rust write paths skip the row.

## Rules (from waves 5 to 14)
- Commit only with `rust/scripts/commit-paths.sh` (see `group-worker.md`). Never `git add`, `git commit`, or copy files into the shared checkout.
- **Never use `git stash`.** `refs/stash` is shared by every worktree, so a stash or drop in one worktree changes the others' stashes. Rebase a clean worktree instead.
- Never use `--no-verify`, not even in a private worktree.
- Run every `both-modes.sh` from the shared checkout with `SLOT=<n>` and `CANVAS_RUST_BIN` set to a **relative** path to your own built binary (an absolute path mounts as an empty directory). In a shell loop, give `both-modes.sh` `</dev/null` so docker doesn't eat the loop's input.
- Kill only your own slot's processes and containers, by PID or container name. Never use `pkill -f` or `pgrep -f`: the pattern matches your own shell and has killed other slots' builds. Stop servers with your slot's `CANVAS_RUST_SERVER_NAME` and `CANVAS_TEST_SERVER_NAME` set.
- Use one cargo target dir per worktree.
- **Before you end a turn while a build or spec run is in the background, wait on it explicitly.** In wave 12 a worker ended its turn expecting a wake-up and sat idle for 13 hours.
- A newly ported route counts only after it passes gate 1 (HTTP parity) and gate 2 (specs in both modes). Run gate 4 (negative control) on at least one target.
- Check redirects, tokens, and authorization order yourself. Never widen what a user can see: match Rails' permission checks, including section limits, differentiated visibility, logged-out access, and the context a file belongs to.
- The coordinator watches usage. Don't stop on your own because of a usage number.
- Keep a running log of your commits and remaining targets in `/scratch/wave15-leftovers/<worker>/LOG.md`, so you can pick up where you left off after your context is summarized.
- When you are done, write your report to `rust/docs/groups/w15-<worker>.md` and commit it. Archive unfinished work in `/scratch/wave15-leftovers/<worker>/`, and say which items passed their gates.
