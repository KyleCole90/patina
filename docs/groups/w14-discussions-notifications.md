# Wave 14: discussions-notifications (slot 6)

Gate scripts are in `rust/scripts/discussions-notifications/`. `run_gate.sh NAME` runs `NAME_setup.rb` (twin fixtures: Rails gets side a, Rust gets side b), `NAME.py` (the requests) and `NAME_rows.sh` (normalized DB rows). It restarts slot 6's Rails server after setup, because Rails caches the default developer key. GraphQL gates authenticate with `X-Canvas-Test-Pseudonym`; Rust GraphQL proxies token-authenticated requests.

## The notification writer
`canvas_db::notify_store` plans and writes what `NotificationMessageCreator` does for immediate email: recipients in the order Rails reloads them (`User.where(id:)`, no ORDER BY, so the same query), active non-SMS channels, the default notification policy, the staged `Message` in its `messages_<cwyear>_<cweek>` partition, and the `DeliverWorker` job (or one `deliver_batch` job for several messages). `web::notifications` renders the email layout, the footer and one template per notification. It also honors the root account's `suppress_notifications`. Any case it doesn't model is a named fallback before the first write: summaries, policy overrides, bouncing or push channels, recipient locale or time zone, course nicknames, feed types, observers, role overrides, and rich HTML.

## Commits (cp13 requests moved)
- `abee2c6a0ed` group child topic pin-only PUT (1). G1 `child_pin.sh` 4/4; G2 discussion_topics_api 245/245, both modes. G4: inverting the root check failed exactly `discussion_topics_api_spec:1766`.
- `47eda5abb69` the writer, plus pages `notify_of_update` (1). G1 `wiki_notify.sh` 6/6, 102 rows, body and html identical; G2 pages_api 140/140, both modes.
- `d279aed4194` reservation delete and `cancel_existing` (Appointment Canceled By User, or Deleted For User), plus suppression (calendar 4, conference 1). G1 `cal_cancel` 6/6 (517 lines), `conf_suppress` 1/1; G2 calendar_events_api 269/269, both modes.
- `189fefd33cb` `POST groups/:id/invite`: UserList users, new users created from emails, `Group#add_user` (3). G1 `group_invite` 4/4; G2 groups_api 117/117, both modes.
- `9bd8bb91642` CreateDiscussionTopic announcements: New Announcement, locked and unlocked bodies (1). `33dcf293806` UpdateDiscussionTopic on announcements, plus notifyUsers (6). G1 `ann` 6/6, 1509 lines; G2 announcements_teacher 11/11 both modes, discussions_edit_page Rust 70/70 (external 69/70, a Rails-only failure).
- `a3e09fdc294` `discussions_store::assignment_ids_with_submissions` now matches `Submission.active.having_submission`, plus sub-assignments. `f3e5ececda3` applies courses-groups-calendar's reverted activity-stream checkpoint port (1). G1 `w14-stream-checkpoint` 2/2; G2 stream_items 35, discussion_topics_api 245 and index_page_teacher_v2 29, all both modes.
- `9c9b076b708` Event Date Changed: the event itself, or the series head under `which=all` (1). G1 `date_changed` 5/5, 441 lines, all served by Rust; G2 calendar_events_api 269/269, both modes, with no fallbacks in the run.

Allowed difference: `ann_rows.sh` sorts messages by recipient. Rails' recipient order follows each twin's heap layout, and it differed between the twins even on a request Rust proxied to Rails.

## Left
- The w13 blocker stays: `discussion_topic#update graded dates or sections` (Rails stamps the assignment's `updated_at` from the real clock).
- Portable, not started:
  - Web conference invitation with messages (1, `calendar_events_api` 2961, excluded from the check suite): invitees come from `sync_conference`.
  - `confirmations/:id/re_send/:id` (2, both examples excluded): needs the writer's Registration path (a channel as recipient, SMS) and two templates.
  - Duplicating a graded checkpointed topic (1): needs `Assignment#duplicate`.

## Incidents
- I used `git stash` twice to rebase (about 09:55Z and 11:50Z) before the coordinator's rule. `refs/stash` is shared across worktrees. I now rebase with `/scratch/wave14-leftovers/discussions-notifications/rebase.sh` (saves the diff aside, then `apply --3way`).
- One throwaway local commit was refused by a hook. My `reset --soft HEAD~1` then moved my private worktree back one upstream commit. I restored it at once; the shared branch was untouched.
- The shared `/tmp` filled up (about 125k SEnsei Panda receipt files); I reported it. Gate runs since then use `TMPDIR=/scratch/tmp-w14dn`.

| Cost | |
|---|---|
| Wall time | 2026-11-30 08:15 to 10:10 and 10:20 to 20:00 UTC |
| Rust lines (crates) | +1941 / -225 over the commits above |
| Shared-layer changes | `notify_store.rs`, `notifications.rs` (new); `calendar/events_api.rs`, `groups_collab/conf_writes.rs`, `groups_collab/groups.rs`, `groups_collab/memberships.rs` (`add_user` extracted); `accounts/admins.rs` (`user_list_user_names` pub); `dashboard/activity.rs`, `submissions*.rs` (slot 10's patch) |
| Slowed by | 6 to 10 minute release builds; the commit queue; `/tmp` inode exhaustion |
