# Wave 14: users (slot 8)

Start `2026-11-30T08:30Z`, end `2026-11-30T18:20Z`. Gates per target: g1 `rust/scripts/users/w14/side.sh <gate>` (fresh setup per side; status, body and DB rows; `_changes.rb` lists every table a request wrote), `ushow_admin.sh` (both servers, one DB); g2 check-suite ids in both modes on slot 8 with a release build; g3 `served=` in the Rust log of g2; g4 below. Each commit's final gates ran on a build rebased onto HEAD.

Commits (cp13 requests now served by Rust):
- `e7fb62cece3` (22): avatar report/remove for users named "User" (5; Rails leaves a NULL `short_name`, so the save default no longer fills it), pandata token (3; the test config has no `pandata_creds`, so Rails always answers 400 "Invalid app key"), `/grades` letter grades under restrict_quantitative_data (2) and observer rows (1; `Shell::load_k5_observed`), teacher activity ICU order through Postgres `"und-u-kn-true"` with the raw message link (1), user_profile own locale and user_services (2), any Rails zone name (1), observees create via access_token (2) and destroy with linked enrollments (2), users#show for account admins (2; Accounts list, passwordable own login, `/about` url), own-profile name pronunciation (1), users#show site admin login ENV. g1 73/73 over 10 gates; g2 13 files, 618 examples, 0 failures in both modes (profile 51, users_api 274, user_observees 48, auth 34, global_grades 10, user_profiles 12, dashboard_observer 21, people/users 15, people 75, temporary_enrollment 5, k5_dashboard_observer 41, new_user_search 17, admin/accounts 6); g3 149 Rust / 7 proxied on the touched routes.
- `cda2c433c31` (1): observees create makes the linked observer enrollments (state = workflow state: no dates, available course or pending), users#show temporary enrollment permissions. g1 obscreate 4/4 (DB rows equal), ushow_temp 20/20; g2 7 files 0 failures both modes; g3 53 / 2.
- `e7840e7d170` + `2426710fdb2` (1): users#invite_users (blank email, existing login, new creation_pending user with an unconfirmed channel). g1 invite 3/3 (DB equal, student refused); g2 add_people 7, user_observees 48, users_api 274 both modes; g3 invite 2/2 Rust.

g4: dropping the name pronunciation empty message failed `profile_spec.rb:556` in Rust mode; reverted.

Allowed diffs, normalized in the scripts: setup ids, uuids, tokens and timestamps; layout whitespace; `/grades` rows sorted (Rails reads `@user.enrollments.current` with no ORDER BY, and its order changed between runs); `PASSWORD_POLICIES` keys sorted (`Account.root_accounts` with no ORDER BY).

Left, with reasons:
- Real blockers: users#show enrollment order ties (temporary_enrollment_spec; Rails sorts without a tiebreak), profile#settings several access tokens (no ORDER BY), users#media_download (Kaltura), account users include_deleted_users (Rails 500s: this schema has no `users.delete_me_frd`; the example is not in the check suite).
- Not ported (large): user merge with enrollments (2, UserMerge), api_show of a merged-away user (2, policy facts lack the merge chain), users#create SIS reactivation (1, update path through create.rs; w13 measurements in the archive), users#show masquerade case with a stale enrollment state (1, needs enrollment state recalculation).
- Other areas: `POST users/self/tokens/:id` and `POST /users/:id/pseudonyms` are `routes/auth*` (page-shell); `/profile/null` is a router 404; "users invalid page" is in `routes/courses.rs`.

Debug binaries are too slow for `global_grades_spec[1:2:4]` (gradebook race); g2 used release builds.

Cost: Ruby lines 12,263 (users, route-groups.md). Rust +1019/-115 over 4 commits, gate scripts +863/-4. No shared-layer changes. Slowed by cargo-slot queues (often 20-40 min per release build) and one bad rebase of my own (a `--3way` apply staged changes that a later `git diff` missed; recovered from saved patches).
