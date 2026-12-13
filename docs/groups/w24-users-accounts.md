# Wave 24: users and accounts (slot 10)

Area: routes/users*, routes/profile*, routes/enrollments*, routes/accounts*,
routes/sis_jobs*.

## Changed

193d02a40d2 enrollments: port the enrollment save callbacks

The enrollment write paths no longer refuse when the course has
assignments, observers, conferences, favorites, scores, groups,
appointments or course paces. `enrollments/callbacks.rs` ports the
`Enrollment` and `StudentEnrollment` save callbacks for
destroy/conclude/deactivate/reactivate/reject and for new or reused
enrollments (enroll_user, self enrollment, users#create self enrollment):

- `update_linked_enrollments` / `create_linked_enrollments` (observer
  enrollments, including the site admin trusted root)
- `cancel_future_appointments`, `delete_student_allocation_rules_if_needed`
- `audit_groups_for_deleted_enrollments` (through the groups area's
  `remove_membership`)
- `update_assignment_overrides_if_needed` on delete
- `copy_scores_from_existing_enrollment`, `add_to_favorites`,
  `sync_to_invite_all_conferences`
- `update_cached_due_dates` (SLM recompute, with grades when new or restored)
- `evaluate_modules`, `republish_course_pace_if_needed`,
  `republish_base_pace_if_needed`
- `Enrollment#destroy`: account associations, score soft delete,
  `recompute_final_score_in_singleton`

Also:

- enrollments_api#create: the root_account/trusted_account path answers
  with Rails' errors (`@trusted_account` is never set in Canvas core).
- Temporary enrollments past their end are ended (conclude, deactivate or
  destroy per the pairing) wherever the state is recalculated: lazy state
  reads, section date changes, crosslist.
- sections#update and terms#update republish course paces
  (`create_publish_progress`); sections#crosslist touches the section's
  enrollments and recomputes due dates and grades.
- Rails-parity fixes found by gate 1: new enrollments save their state row
  twice (three times for self enrollment); user account association depth
  counts from the leaf account; section recalculation bumps the state lock
  for the invalidation and again for the save; `/sections/:id` updates
  touch the section, not the course; self enrollment writes the user's
  default preferences; `GradeCalculator` updates course score statistics
  even with no enrollments left; `recompute_slm` grades only
  `admin_visible_student_enrollments` (no completed ones).
- The root account ids job enqueues without a request
  (`users::sync_new_roots_at`), so no callback needs one.

Gates: gate 1 (rust/scripts/users-w24, casesets `enr` and `dates`): 20 of
24 cases identical; the rest differ only in `submissions.created_at` (the
wall clock) and `submissions.anonymous_id` (random), plus the intended
proxy of a term date change with a temporary enrollment. Gate 2: the 9
check-suite files for enrollments, sections, terms, self/temporary
enrollment and the section/term pages, 403 of 403 in both modes, 0
proxied. Gate 4: dropping the linked observer write makes the observer
cases differ (rust/scripts/gate4.sh with the mutation in the log dir).

## Counts

`Fallback(` in the area paths: 62 at HEAD (dbbdce41e99), 57 on rust-port
after 193d02a40d2 (net -5: 12 removed, 7 narrower ones added). Proxied: 0 in and out of suite at cp23,
0 in the gate 2 run.

Removed: enrollment destroy/conclude/deactivate, reactivate and reject with
side effects; enroll_user and create_self_enrollment side effects;
users#create self enrollment side effects; cross-root-account enrollment
via trusted_account; temporary enrollment past its end; section date change
with course paces / temporary enrollment expiry; crosslist with enrollments
and target assignments; term date change with paced courses.

Added (narrow, all before any write):

| Site | Owner / why |
| --- | --- |
| enrollment delete empties an ADHOC override | assignments: needs `AssignmentOverride#destroy` with versions |
| enrollment delete removes a final grader | assignments (moderation): `Assignment.remove_user_as_final_grader` |
| enroll_user restores a deleted enrollment as completed | `restore_submissions_and_scores`; rare, port next |
| self enrollment / users#create self enrollment Enrollment Accepted notification | notifications: the summary (daily/weekly) message renderers |
| term dates with temporary enrollments | courses: `recalculate_course_enrollment_states_of` does not end temporary enrollments |

## Left

- `enroll_user with notify=true` (when enrollment notifications exist):
  needs the summary message renderers for Enrollment Invitation/
  Registration/Notification/Accepted (notifications owner); the immediate
  email templates are easy, the daily summaries are the blocker.
- Multi-shard sites (accounts.rs, accounts_api.rs x5, accounts_extra.rs,
  sis_jobs/jobs_v2.rs x2, user_list_v1.rs, merge.rs x2): Switchman routing
  (shell/jobs).
- External services: recaptcha (users#create, users#new), Kaltura,
  Google Drive, diigo, bookmark search, page views pv4 (shell).
- LDAP/SAML credentials (profile_update.rs, observers.rs): auth.
- Session state (users#create, users#update): shell.
- User merge/split dependent model callbacks, test student merge,
  conversation participants (merge.rs): users area, large.
- profile_api.rs: serializer forwards and Ruby avatar regex.
- sections: root account locale (translated errors), section destroy with
  enrollments/overrides/filters (assignments: override destroy).
- terms web format suffix, enrollments path format suffix.
- admin_notices plan_full (notifications), messages reply_from (calendar),
  unparsable grading standard (grading), user_list non-ASCII/ICU logins.
