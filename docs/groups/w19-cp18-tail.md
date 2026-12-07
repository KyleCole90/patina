# w19 cp18-tail

The 37 requests checkpoint 18 still proxied in the check suite, by reason:

| Reason | cp18 | after |
|---|---:|---:|
| item_redirect content that can be locked | 26 | 0 |
| auth_providers saml entity id persist | 6 | 0 |
| 404 page with a referer | 2 | 0 |
| stored yaml TimeWithZone as json | 2 | 0 |
| assignment update invalid date | 1 | 0 |

After: the 11 spec files that hit these reasons in rust/runs/cp18-rust,
rerun in rust mode (slot 1, check-suite examples only) and counted with
rust/scripts/proxied-hits.py.

- The first run (3,553 requests) still proxied 4: 3 "lock with overrides"
  and 1 logged-out item.
- After narrowing those two fallbacks, the 3 files that hit them, plus 11
  more module spec files, proxied 0 of 7,613 requests.

## What changed

- **item_redirect locks** (631b8da21af, policy 74ca95ed4b0): `reevaluate_modules_if_locked`.
  `modules/redirect_lock.rs` answers `tag.content.locked_for?(user)` per
  content type (`low_level_locked_for?` without policies or deep check):
  assignment, quiz, discussion topic, wiki page, attachment. It reads rows
  from `db::module_item_locks` and asks the policy crate's
  `item_locked_by_module`. The progressions that `available_for?` creates
  come from the new policy fn `item_lock_missing_progressions`. When the
  content is locked, every active module is evaluated. The redirect
  location is computed before any write. Narrow fallbacks remain for
  overrides, the `touch_on_unlock` job, wiki-page assignments under
  conditional release, root topics, and a module lock that needs
  evaluation. Only overrides that set `unlock_at_overridden` or
  `lock_at_overridden` count: `select_override_by_attribute` takes the
  learning object's own dates otherwise. Logged out, `locked_for?(nil)`
  writes nothing except the job.
- **Progression evaluation** (6a495862f00), shared code the items gate found
  wrong:
  - `trigger_dependent_reevaluation` find-or-creates a progression for every
    active module first (`find_or_create_progressions_for_user`).
  - `content_tags_for(.., ignore_observer_logic: true)` leaves tags
    unfiltered for teachers and users outside the course
    (`modules::teacher_or_public_user`, split out of `da_filter_user_ids`).
    It filters for anyone else, observers included, even with no
    overrides, unless the user has a student enrollment
    (`any_visibility_student`). Observers were "unlocked" where Rails says
    "completed".
  - Inserting a progression no longer touches the user:
    `create_and_ignore_on_duplicate` runs create callbacks only.
- **SAML entity id** (54742aff3dc): the providers page saves
  `settings[:saml_entity_id]` after rendering, as `aac.entity_id` does in
  `_saml_fields`. The profile link is relative (`context_url` is
  `only_path`).
- **404 with a referer** (45d159fad1a): the guard now only covers the HTML
  branch. Only `404_message.html.erb` calls `send_broken_content!`.
- **Progress results** (2c08c8d544c, fd33959993f): `yaml_json_utc` prints a stored
  TimeWithZone in UTC, as Canvas's `JsonTimeInUTC` does.
- **Calendar due date** (bac1f303c9b): `UpdateEntry::Calendar` casts `due_at`
  the way an AR attribute does: `Time.zone.parse`, or nil when it raises.
  It skips `time_zone_edited` and `infer_times`.
- Gate-1 harness: rust/scripts/cp18-tail (80c3d3cbfce).

## Gates

- Gate 1 (rust/scripts/cp18-tail/run.sh, HTTP plus full public-schema row
  diff, including unauthorized and logged-out cases):
  - progress: 8 of 8 identical.
  - items (96 flows): rows identical. All remaining diffs predate this
    work; see Left.
  - saml, referer, calendar: likewise, only differences that predate this
    work.
- Gate 2 (rust mode, check-suite examples):
  - The 11 reason files: 591 examples, 0 failures.
  - 14 module, conditional-release, pace and progress files: 0 failures,
    apart from 1 failure in performance_update/context_modules_teacher_spec.
    That passed (132/132) on a rust rerun, and Rails alone (external mode)
    also failed 1 there, so the spec is flaky.
- Gate 4 (gate4.sh): the mutation ignores manual and folder locks on
  attachments. Gate 1 caught it: the file in a locked folder no longer
  evaluates the modules, and `context_module_progressions` diverge (2 of 4
  flows differ).
- write-safety/check.py: 0 fallbacks after a write. table_tests pass.

## Left, and why

These differences predate this work: Rust already served the same paths
before it.

- Rust's 302s and XHR 404s set no `_csrf_token` cookie, and item_redirect
  sets no `_normandy_session` either. This comes from the shared response
  layer.
- `item url as teacher` (ExternalUrl page): `asset_user_accesses.membership_type`
  is NULL where Rails writes `TeacherEnrollment`.
- SSO settings form help text: Rails keeps the ERB's whitespace inside each
  `ic-Form-help-text` div, and Rust trims it.
- Calendar assignment update, the same for ISO input Rust already served:
  - Rails touches `courses.updated_at`.
  - Rust inserts into `versions`, and Rails into `versions_0`.
  - `submissions.updated_at` is the database's NOW() in Rails.
- `Fallback(` sites: 6,903 before, 6,914 after (+11). One broad reason per
  route became several narrow ones, each for a case the specs don't reach.
