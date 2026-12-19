# W32 notifications

Wave 32, slot 1. The area: notification broadcasts Rust never sent. Each
gate compares Rails and Rust on the same snapshot.

Commits: 6ae043def24 (conversation broadcasts, group topics), ba352126606
(digest sender).

## Results

| Gate | Before (cp31 binary) | After |
|---|---|---|
| w31a inbox replay (slot 1) | 259/270 | 268-270/270 (see "Order flakes") |
| w31a disc_writes replay | 153/156 | 154-156/156 (see "Order flakes") |
| score.py: UpdateSubmissionScore x3, sa-dates, sa-clear-due | 5/5 | 5/5 |
| two-server `conversations` | 1 failure | 0 |
| two-server `conversations_local` | 1 failure | 0 |
| jobs gate `digest`, `digest_named` | 0/2 | 2/2 |
| jobs gate `conversations` (ConversationBatch, process_new_message) | pass | pass 4/5 runs (one participant-order flake) |
| G4: drop Conversation Created | - | caught: both two-server scenarios fail on notification_policies (17 vs 16, 18 vs 17) |
| gate 2: conversations, message_sending, replying, discussion_topic_show, discussions_threaded | - | external and rust match; same 4 pre-existing discussion_topic_show failures (Discussion Summary, nutrition facts) |
| write-safety check.py | - | no new flags |

The two-server harness is the w31 shard-files-comms one, copied to
/scratch/wave32/notifications/shard. The jobs gate is
rust/scripts/w31-jobs-gates plus two new cases (`digest.rb`, `digest_named.rb`).
These cases were run from /scratch/wave32/notifications/jobs and are not committed.

## What changed

1. **Conversation broadcasts.** `ConversationMessage`'s broadcast policy now runs at the end of
   `add_message_to_conversation` (`web-core/src/routes/inbox/broadcast.rs`,
   SQL in `db/src/inbox_broadcast.rs`):
   - Conversation Message goes to subscribed participants minus the author, in `User.where(id:)` heap
     order, limited to the message participants and minus pending temporary enrollments.
   - Added To Conversation goes to the new recipients of a generated `users_added` message.
   - Conversation Created goes to the author when `cc_author` is set: the single REST and GraphQL
     create, and the first message of a ConversationBatch.

   REST, GraphQL, the ConversationBatch and process_new_message jobs, and the email-reply paths all
   go through it now. Two separate `notify_conversation` copies in the email-reply handlers are
   deleted. The DelayedNotification job templates (`tpl_social.rs`) render with the same function.

   The shard gate found three template details that the old job templates also got wrong:
   - Erubi drops each `define_content` line, and `define_content` eats the newline before it. So the
     text starts with one newline (conversation_message) or two (conversation_created), not four.
   - The author name line sits inside a `reply_to_enabled` `if`, two spaces deeper than in the shared
     author card.
   - The blank line before the attachments block is always written.
2. **UpdateSubmissionScore "Submission Graded" and the extra policy id (brief items 2 and 3).** These
   already matched Rails on the cp31 binary: audit-a's 6e821684420 fixed both. No change here.
   Rails' `immediate_policy?` returns before `effective_policy_for` for pre-registered users and
   unconfirmed channels, so the default policy is created only once.
3. **Group discussion topics (disc_writes cdt-group, udt2-group, ude-deleted).**
   - Stream-item user touches use Rails' `touch_all` SQL (`... WHERE id IN (SELECT ... ORDER BY id
     FOR NO KEY UPDATE SKIP LOCKED)`). `TopicBroadcast::send` then re-plans, so recipients follow
     the heap order at broadcast time.
   - A child topic that `refresh_subtopics` creates now broadcasts New Discussion Topic to its group.
   - Updating a deleted entry regenerates the topic's stream item.
4. **Digest sender.** `DelayedMessage.summarize` uses the root account's
   `outgoing_email_default_name`, else outgoing_mail.yml `default_name`. Before, it hardcoded
   "Instructure Canvas".
5. A fresh single GraphQL `createConversation` lists participants by id, as Rails keeps its
   in-memory insert order. outgoing_mail.yml's `reply_to_disabled` is read once, in
   `outgoing_mail::config()`.

## Order flakes (left)

These diffs move from run to run, in both directions. Each depends on the order Postgres returns
rows to Rails, through the query plan or heap order:
- notification_policies ids swap between two users: cc-group, cdt-sections, cdt-notitle, one at a
  time.
- cc-student and cc-observer: Rails sometimes lists participant 7 before 6.
- The jobs gate `conversations` case: conversation_message_participants insert order (1 in 5 runs).

Each of these cases matches when rerun on its own.

## Left

- cde-announcement (random): the entry stream-item YAML quotes some `lti_id` uuids that Psych writes
  plain (`canvas_core::yaml` quoting). This depends on the random uuid and is not in this area.
- Two-server `notifications`: categories order. This is the w31 "served-Rails oddity" and is
  pre-existing.
- Two-server `stream_items_post`: announcement messages use shard-relative ids (`2~1`), and Rust
  writes global ids. It was 21 failures at w31 and is 5 now. It is not in this area.
- iusrs-read was fixed upstream by b65ba36aec2.
