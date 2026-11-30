# Wave 14: discussions-notifications (slot 6)

Gate scripts are in `rust/scripts/discussions-notifications/`.

## Commits (cp13 requests moved)
- `abee2c6a0ed`: a pin-only PUT on a group's child topic (`discussion_topic#update group params`, 1). The PUT is authorized on the root topic (`topic_to_check`), and `editor_id` is left alone. Then `root_topic.save` runs: it resyncs the root's children and touches the course.
  - G1 `child_pin.sh` 4/4 identical, child and root rows equal. The cases are a teacher message (403), a student pin (403, the refused user), and a teacher pin and unpin (200). All 4 were served by Rust. The diff normalizes `group_category_id`, because the twin setup ids differ.
  - G2 discussion_topics_api check-suite ids: 245/245 external and 245/245 rust.
  - G3: in the rust run the `group params` fallback is gone. Rust served 308 requests and 18 went to Rails. The fallbacks left in that run are `assignment_json discussion_topic with attachment` (10, slot 2) and `non-form request body` (4, page-shell), plus 1 each of `graded dates or sections`, `assignment update dates with overrides`, `always_complex` and `api_user_content`.
  - G4: with the root check inverted, `discussion_topics_api_spec.rb:1766` failed (1 of 3 examples run) and `child_pin.sh` showed different DB rows. Reverted.

## Left
- The notification writer is portable but was not started. It is the reason for: `UpdateDiscussionTopic notifyUsers` (4) and announcement (2), `CreateDiscussionTopic broadcast` (1), `calendar broadcast notifications` (5), `UserList email invite` (3), `web_conference invitation notification` (2) and `notify_of_update broadcast` (1). The specs check Message rows, and `announcements_teacher_spec` also checks `Message.body`. A faithful writer needs each of these:
  - `NotificationMessageCreator`: channels, policy and override rows, default-policy inserts, and summary or delayed messages.
  - `Message#parse!`: the ERB templates per notification, the email layout and footer, `html_to_text`, `titleize`, and user time zones.
  - `infer_defaults`: `reply_to` and `from`.
  - Weekly partition tables and the `MessageDispatcher` delayed job.
  - Dashboard stream items.
  I stopped before starting it because Kyle's weekly usage was at 84% and rising, and this port would take it past his 90% stop line. Suggested shape: a `canvas_db::messages` writer plus one template module per notification. Start with "Updated Wiki Page" (pages_api_spec:1292 only checks `context_id`), and port the callers one at a time.
- `graded dates or sections` (1): a w13 blocker. Rails stamps the assignment's `updated_at` from the real clock.
- `discussion_topic#duplicate` of a graded checkpointed topic (1): needs `Assignment#duplicate` with sub-assignments. Not started.
- Unregistered `POST /api/v1/courses/:id/pages/page1` and `POST .../discussion_topics/:id` (1 each). Rails has no POST route for these, and they return 200. This looks like `_method` override (Rack::MethodOverride), which the shared router would handle (page-shell or routes-tail). I didn't verify it.

| Cost | |
|---|---|
| Wall time | 2026-11-30 08:15 to 10:10 UTC |
| Rust lines | +27 / -5 (topics.rs); scripts +90 |
| Shared-layer changes | none |
| Slowed by | release builds of about 15 min; the slot DB wipe leaves Rails with a stale cached dev key, so `child_pin.sh` restarts slot 6's Rails server after setup |
