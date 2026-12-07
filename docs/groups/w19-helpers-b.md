# w19 helpers-b: helper patterns wave 18 did not reach (slot 6)

Work list: "Left" in w18-helpers-misc.md and the helpers-misc sites TSV.

## Changed

- 7c7162fbcd0 enrollments: the student view (fake student) skips the
  pending state in `compute_enrollment_state`.
- 5a630cfe5bf web: `enrollments::current_state` does
  `EnrollmentState#ensure_current_state`. It recalculates a stale
  `enrollment_states` row, saves it under the optimistic lock and touches
  the user. courses#index, the course home and the dashboard GraphQL ops
  use it instead of falling back.
- e1ba728846c accounts: `AccountShell::load_or_site_admin` serves nine account
  pages on Site Admin. Links use the `site_admin` param, root-only
  settings are hidden, and admin_tools refuses it. The settings page now
  gates the locale bundles on `manage_account_settings`, orders admin
  roles by `available_account_roles`, and renders the Office 365 and
  global_includes blocks.
- 25de664c78b modules: `modules::slm::Recompute` runs
  `SubmissionLifecycleManager.recompute` (test mode, inline) for module
  item writes that touch a module with overrides. It covers add_item, API
  create/update/destroy/duplicate, module destroy, reorder and override
  bulk_update. It plans before the writes and runs after them. Item and
  module duplicates now run `course_paces::after_tag_saves`.
- 6ab2fa0aa78 shell: `layout_root_settings` holds the root account setting checks
  both layouts repeated.
- 3d931ac0798 fault-gate: `noperm`, a Redis that refuses SETEX, SET and DEL with
  NOPERM.
- 32cec398e04 auth, lti: `redis_client::CmdError` raises an error reply as
  redis-rb does (class by reply prefix, `msg (url) caused by msg`). It
  covers the OAuth2 code, provider debugging and the five LTI launch
  writes. The sessionless page DELs a missing verifier as
  `fetch_and_delete_launch` does.
- facb09e74c0 gate 1 harness (`scripts/helpers-b/run.sh es|sa|slm`).

`Fallback(` lines: 6,903 -> 6,869 (-34). In cp18, 4 proxied requests hit
reasons this removed (Site Admin settings and permissions pages), out of
524 proxied.

## Gates

- Gate 1: es 14/17, sa 87/110, slm 26/34. noperm 18/38, the same as the no-fault
  run. Redis down 18/38. (Two of those cases, an LTI 1.3 launch, were
  dropped afterwards because they never launch.) Remaining diffs predate this work
  and also show on the root account, the control cases or the no-fault
  run: Cache-Control no-cache vs no-store on several Rust responses,
  401 title whitespace, courses#index row whitespace, GraphQL logged-out
  302 vs 401, duplicate's versions table and assignment_groups touch,
  bulk_update override title, student web POSTs 401 HTML vs 403 JSON,
  sessionless generate's user lti_context_id, and the proxy's
  X-Forwarded-For in proxied error reports.
- Gate 2: 304/304 on 18 account, course index and dashboard files. 894/894
  on 13 module and course-pace files, in both modes. Two Rust-mode UI flakes
  in the item assign-to specs passed on rerun.
- Gate 4: es, sa, slm and redis mutants each diverge (redis: 14/36 vs
  16/36, with error_reports class diffs).

## Left

- Section-limited visibility: not started.
- Built-in role find_or_create: no request reaches it, because roles are
  seeded.
- users#show enrollment state: still falls back. It needs readable states
  first.
- `dashboard_url` root setting: serving it would rewrite every dashboard
  link. The other root settings checks still fall back.
- Course-pace sync: the remaining sites need the override `destroy_all`
  and the publish and rename cascades.
- Grading periods on assignment update/show/edit, syllabus and quizzes:
  large ports.
- LDAP config: not started.
- LTI nonce: it goes through `Rails.cache`, which swallows Redis errors,
  so the semantics differ. Out of scope.
- LTI 1.3 launch, authorize and the deep linking, EULA and report review
  setex sites have no fault case. The fault seed's 1.3 tool redirected
  instead of launching. `authorize`'s DEL still ignores errors.
- Provider debugging 500s on the account context are answered by Rails
  (`500 page in a context`).
- Broadcast notifications: left to notify-c.
