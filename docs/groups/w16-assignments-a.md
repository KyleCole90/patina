# Wave 16: assignments-a (slot 5)

`Fallback(` sites in `routes/assignments/` + `assignments.rs`: **738 → 721** (17 gone; more requests now run in Rust than the count shows, see the first item).

## Commits
- `447cb2c28b9` (shared, `db/src/assignment_versions.rs`): the version loader no longer refuses assignments with `attachment_associations`. It already read them for quizzes, in Rails' order (no ORDER BY). This was the source of all 32 "version yaml" fallbacks: any write to an assignment whose description links a file fell back, several of them after their writes.
- `be6769681bf`: version loads after a write use `Fallback::after_write` (create/update versions, `destroy_cascade`, `parent_has_sub_false`, `override_attrs`). Plain fallbacks there would have made Rails repeat the writes. Removed the create fallback for "description attachment associations". `duplicate` (the API and `duplicate_assignment_in`, used by module item duplicate) creates the copy's associations as the duplicating user, as Rails' first save does. The API update's version lead now has `hide_in_gradebook` after `context_id` (`track_update_metrics` reads it), and puts a `due_at` param before `only_visible_to_overrides` (`RestLead`). date_details, peer_assign and the calendar path keep the old lead. Adds `From<VersionError> for Fallback` and the gate suite `scripts/assignments/w16a_versions`.
- `118c4438735`: API create/update date ordering. Rails' `due_date_ok?` only checks that due_at is within unlock/lock, to the minute, and skips assignments that have any override row. Rust now returns the same 400 (an update adds `invalid_record`). unlock_at after lock_at saves, as it does in Rails. Topic and calendar callers, and requests with `assignment_overrides`, still fall back. Adds `assignments_store::any_override_row` (additive).
- `fa730089b92`: show, peer_reviews and show_moderate with a missing row (peer_reviews: also a deleted row) render the existing RecordNotFound 404 page. show adds the mobile student view button (`STUDENT_VIEW_PAGES`). Gate suite: `scripts/assignments/w16a_404`.

## Gates
- Gate 1, `w16a_versions` (twin courses, full rows: assignments, versions yaml, attachment_associations): 21/21 responses, 21/21 served by Rust, DB identical, twice on HEAD-based b6. Covered: update, relink, create, due_at, API and module item duplicate, destroy, 9 date cases, and student/logged-out refusals. Masks: random `lti_context_id`/`secure_params` (they differ between two Rails runs). `new_positions` is compared sorted, because Rails' key order changed across three Rails runs (a read with no ORDER BY). Regression audits on the same binary: lod_versions 9/9, ov_versions 6/6, dup_pr_versions 4/5 (baseline: `new_positions` keyed by twin ids), all STATE_OK.
- Gate 1, `w16a_404`: 16/16 whole-page identical, twice (whitespace collapsed; webpack bundle hash masked, because the Rails test server serves optimized JS and Rust serves dev). 12 served by Rust. The 4 logged-out cases hit the shared page-layer "page without a login" fallback, which was already there.
- Gate 2, both modes (check-suite ids): assignment_edit_spec 44/0, assignments_spec 118/0 (twice), context_module_items_api_spec 121/0, wiki_pages_api_spec 55/0, assignment_overrides_spec 89/0, assignments_peer_reviews_spec 30/0.
- Gate 3: during gate 2, 1,905 assignment requests were served by Rust and 0 were proxied.
- Gate 4 (own target `/scratch/cargo/assignments-a-neg`): I removed the API duplicate's association apply. The gate 1 DB diff caught it (versions and attachment_associations).
- `write-safety/check.py`: 0 before each commit.

## Left, and why
- The remaining 721 sites are mostly one or two per reason (see `git grep -h 'Fallback(' -- rust/crates/web/src/routes/assignments | sort | uniq -c`). The next families are date ordering in date_details/sync_overrides/peer_review (13; each controller needs its own Rails probe), "date_details overrides no user" (6), "assignments web unauthenticated" (6), "secure_params invalid jwt" (6), and name/title length validations (7).
- The HTML 404 page is still a fallback for edit (`rce_js_env` runs before the find, so ENV differs), for `WillPaginate::InvalidPage` on peer_reviews, and for borderless show.
- Ported but still falling back before any write: assignment `settings` that aren't plain JSON, and description associations together with peer reviews.
- A note on the brief: `rust/docs/groups/w16-write-safety.md` and `scripts/write-safety/check.py` exist at HEAD. The shared checkout's working tree is stale, so they don't show up there.
