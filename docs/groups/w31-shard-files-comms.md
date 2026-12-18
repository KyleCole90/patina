# w31 shard-files-comms

Slot 7, Opus medium. Two-server shard parity for files and folders,
conversations, notifications and their preferences, communication
channels, and stream items. Harness: `/scratch/wave31/shard-files-comms`
(copied from w30 shards-tail). It runs on the `--internal` network
`w31-shard-files-comms-net`, with the login shard `public` and the remote
shard `campus7` on a second Postgres server, read through `canvas_fdw_2`.
The gate is `two_server_w31.py`. Each scenario restores both servers,
runs the same setup, then runs the cases on Rails and then on Rust. It
compares status, body, and every changed row on both servers.

## Result

| Gate | Cases | Before (be1c10cb9fa) | After |
|---|---|---|---|
| files | 27: folders, files, quota, usage rights, licenses, cross-shard copy_file/copy_folder, uploads, deletes | 17 | 0 |
| conversations | 23: create, add_message, update, star, archive, recipients, search, add_recipients, remove_messages, unread counts | 30 | 1 (see Left 1) |
| notifications | 19: communication channels, confirmations, preferences by id, path and category, account notifications | 12 | 1 (see Left 2) |
| stream_items | 14: activity stream, summary, hide and hide-all, course stream | 24 | 0 |
| stream_items_post | 5: cross-shard announcement POST and the reads after it | (was part of stream_items) | 21 (see Left 3) |
| Regression: p4 domains + enrollments | w28 gaps-shard-4 | 0 | 0 |
| Regression: w29 calendar, modules_pages, outcomes_rubrics, groups_collab, analytics | | PASS | PASS |
| Gate 4 | `same_shard` mutated to `true` in web-files | | files 0 -> 13 (caught) |

Gate 4 was one mutant build, then reverted. The worktree diff had no
mutant before the commits. With the mutant, the three cross-shard copies
answered 500 instead of Rails' 400 `cannot copy across institutions`, and
the rows after them diverged. The clean binary passes again.

`write-safety/check.py`: 0 fallbacks after a write.

Run p4 on a freshly started Rails, before any scenario that creates
`Notification` rows. `Notification.all_cached` is memoized for the life
of the Rails process (`@all ||= all.to_a`). Once one of these scenarios
has created notifications, later scenarios see stale rows on the Rails
side. Rails then sends notifications that the restored database no longer
has, and they error. The w31 scenarios rebuild the same notifications
with the same ids, so they can run after one another.

## Landed

| SHA | What |
|---|---|
| e68d559586d | Copy and upload files across shards like Rails |
| 6b823b18bdd | Match Rails on notification ids across shards |
| 78c65515100 | Match Rails on conversations across shards |

## What changed

Files:
- `copy_file` and `copy_folder` refuse a source on another shard, as
  Rails does (`cannot copy across institutions`). The copy writes its
  `ClonedItem` on the login shard. It carries the cloned item, the lock
  dates and the usage rights. It also carries the copy's `namespace`
  (`Account#file_namespace` evaluated on the attachment's shard), its
  `migration_id` (`CC::CCHelper.create_key`), `need_notify`, and the
  domain root account. `user_id` stays NULL.
- Upload preflight uses the account's global namespace when the context
  is on another shard.
- User quota counts only login-shard associations, because OSS
  `associated_shards` is the default shard.
- The files index logs asset access for User and Group contexts as
  well as courses. That part landed first in d6ffbb6d4ed, so e68d559586d
  keeps that version. The quota query keeps d6ffbb6d4ed's root-account
  filter and adds the login-shard filter.

Notifications and communication channels:
- `notification_id` is unsharded (`Notification` is an unsharded
  record). The read views and the write views leave it untranslated,
  and so do policy upserts and the GraphQL override write.
- A policy upsert whose frequency is unchanged writes nothing, as
  `save! if changed?` does. `category_index` reads the policies in
  table order, as the unordered association does.
- Account notifications: closed ids are stored relative to the user's
  shard. Stale ids are cleared even when no notification is current.
  Enrollment and account-role lookups follow OSS `associated_shards`.
- Creating a communication channel sends the confirmation message. The
  confirmation code is 25 characters for email and 4 for other paths.
  The message's `root_account_id` is the root of the channel's login
  account, as `Message#context_root_account` resolves it. User
  preference writes go through the user's shard.

Conversations and stream items:
- The address book uses login-shard courses, groups and accounts only.
  `MessageableUser::Calculator` works over the user's `associated_shards`.
- Recipient checks and recipient search use Rails' `admin_context?`
  rule: `read_as_admin` on the context, unless the sender takes part in
  that course. Before, Rust used `read_roster`, which let a student
  message anyone in a remote course.
- Known recipients come back in the requested order, as
  `AddressBook::Caching#known_users` returns them.
- A conversation stores its tags relative to its own shard. Participant
  rows are bulk-inserted with a NULL `updated_at`. After a message, only
  login-shard participant rows are updated (`Conversation#associated_shards`
  is the default shard). The create response renders ids relative to the
  context's shard.
- The request shard set now includes the `context` and `exclude`
  params, and the shards of the viewer's conversations on the inbox
  lists. Before, `search/recipients?context=course_<remote>` answered 404,
  and `scope=starred` and `scope=sent` dropped remote conversations.
- `bump_unread_count` writes through the user's shard. Before, it
  updated the union view and failed with a 500.
- Conversation stream item data counts participants on the
  conversation's shard. It stores participant ids as each user's local
  id, as `prepare_user` slices raw attributes.
- Stream item context checks name the fdw schema for a remote shard.
  Before, this was a 500 on `undefined method 'shard' for nil`.

## Left

1. Rust's conversation create sends no notifications at all, even on
   one shard. `conversations_local` (one login-shard message) shows
   Rails writing a `Conversation Message` email, its `DeliverWorker`
   job, the recipient's policy, and the author's `Conversation Created`
   policy (`cc_author`). Rust writes none of them. This is a missing
   port (`ConversationMessage` broadcast and its templates), not a shard
   gap. The one remaining diff in the conversations gate is the author's
   policy.
2. `notification_preference_categories` order. Rails' served answer
   lists policies 6..12 in table order and then 1..4. A fresh
   `rails runner` on the same rows finds all 12 in table order, which
   is exactly Rust's answer. The likely cause is the Rails server's
   memoized `Notification.all_cached`. Not changed in Rust.
3. `stream_items_post`: the cross-shard announcement POST fails in Rust
   on `discussion_topic_participants` (an untranslated remote user id).
   That belongs to shard-quizzes-discussions, who have it in a pending
   build ("announcement participants"). Rerun `SCENARIO=stream_items_post`
   once it lands.
4. `/dashboard-sidebar` whitespace reproduces for login-shard users, so
   it is not a shard issue. It was handed to http-diff-html in
   `/scratch/wave31/http-diff-html/NOTE-from-shard-files-comms.md`.
5. Not gated: usage rights PUT and account notification POST on a
   remote context, and an in-remote copy of a file that has usage
   rights. Rails OSS returns a 500 on each (the global usage_rights_id
   or account id fails the foreign key), so the scenarios seed those
   rows instead.
