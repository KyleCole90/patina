# w22 discussions (slot 12)

Area: `routes/discussions*` and `user_content*`.
Worktree base: `e132e0b48a8`.

## Counts

`Fallback(` occurrences in area (`grep -o 'Fallback('`):

| area | before | after | delta |
|---|---:|---:|---:|
| `routes/discussions*` | 269 | 236 | -33 |
| `user_content*` | 23 | 23 | 0 |
| **total** | **292** | **259** | **-33** |

Proxied by check-suite traffic: 0 in area before and after. The one
discussions-adjacent proxied reason is a GraphQL one, owned by graphql.
Unregistered routes: 0.

## Changes (SHA)

All in one commit, `8809e5ce860`.

- Topic destroy (API and web) answers itself for:
  - courses that lock all announcements (`locked = true` on save);
  - group-set topics (`subtopics_refreshed_at ||= Jan 1 2000` on save, in
    the JSON too);
  - root topics: every child group topic is soft deleted with the root.
    Each child's content tags and blueprint child content are checked
    before any write.
- Announcement create and update lock the topic when the course locks all
  announcements (`lock_all_announcements` or a K5 homeroom).
- Topic create and update accept `usage_rights` in contexts that require
  them and render `include_usage_rights`. Stream recipients use the active
  participants (admins only for an unavailable course).
- Entry destroy (API and web) shares `destroy_entry_saves`: the author's
  `read_as_admin` delete right, the module `Deleted` action, the topic
  stream item's regenerate (`clear_stream_items_on_destroy`; GraphQL's
  copy moved to the shared `graphql::regenerate_topic_stream_item`), the
  unread-count decrement as Rails' `update_all` (no `updated_at`), and the
  unsubscribe of an author with no posts left (`require_initial_post`).
- Entry update runs the module `Contributed` action and answers root-topic
  entries.
- `view`: missing-view row creation, the 503 for a blank view (with
  `application/json` and the asset access row). The rebuild job carries
  `current_xlog_location` (Rails passes it everywhere) and the caller's
  sender flags (`SelfObject` from the view, `Other` elsewhere).
- Entry create and update stream items write times in the request's
  `Time.zone` (they were always `Etc/UTC`).
- `user_ids_who_have_posted_and_admins` keeps Rails' order (first post by
  `created_at`), not `user_id` order.
- Edit and new pages: `DEFAULT_DUE_TIME` and `active_grading_periods`.
- Too-long messages: Rails' delimited number and key order.
- Account announcements 500 pages keep `active_context_tab`.
- Group announcements: no tab-disabled fallback (`Group#tabs_available`
  always lists Announcements).
- `mark_all_topics_read` runs the module Read action and skips topics the
  user already read (`change_read_state`'s early return).

Shared files touched: `page/error_pages.rs` (`raised_page` keeps the noted
tab), `routes/assignments/pages.rs` and `routes/assignments.rs`
(`course_inherited_string` made `pub(crate)`), `routes/graphql.rs` and
`routes/graphql/ops_wave10.rs` (the stream item regenerate helper),
`db/src/graphql_wave7.rs` (posted-ids order), `db/src/discussions_store.rs`.

## What is left, and why

- Topic or entry destroy with an assignment: needs the assignments destroy
  cascade (owner: assignments).
- Topic destroy with content tags: `ContentTag.delete_for` re-destroys
  deleted tags (owner: modules).
- Deleted entry show: Rails logs a `DoubleRenderError` with a code-owner
  team, its own cache headers, and no `last_activity_at` write. Four small
  mismatches on a rare path; kept as a Fallback.
- Untitled announcement destroy: the save's `"No Title"` is a content
  change, so Rails makes the stream items and clears them in one save
  (orphan instances, touched users); kept as a Fallback.
- Web topic destroy of a missing topic: Rails' 404 page carries
  `rce_js_env`; kept as a Fallback (owner: page/error pages).
- Group topic edit grading periods (needs a CourseShell), non-HTML new/edit
  pages, `MessageableUser` calculator, `llm_summary`, broadcasts and
  observer alerts, entry update mention notifications, `plaintext_message`,
  and the remaining `user_content` edge cases.

## Gates

- Gate 1 (`rust/scripts/w22-discussions/run.sh`, slot 12): batch1 41/45,
  batch2 21/22 (HTTP and full DB row diff, unauthorized and logged-out
  cases included). What differs:
  - 3 proxied cases: the error report's `HTTP_X_FORWARDED_FOR`, which the
    proxy adds (not this area's).
  - `read_all`: participant ids for topics tied on `position DESC,
    created_at DESC`. Rails has no tiebreak, so the tie order is undefined.
  - `rip destroy one of two`: `user_ids_that_can_see_responses` for two
    entries with the same `created_at`. Rails' own order flipped between
    runs.
- Gate 2 (`both-modes.sh --only "external rust"`, slot 12), check-suite
  examples, 0 failures in both modes for every file:
  `discussion_topics_api_spec.rb` (245), `announcements_api_spec.rb` (37),
  `discussion_topic_users_controller_spec.rb` (4), `user_content_spec.rb`
  (57), `discussions_edit_page_spec.rb` (70), `discussions_new_page_spec.rb`
  (59), `announcements_teacher_spec.rb` (11),
  `context_modules_progressions_spec.rb` (21).
- Gate 4 (`gate4.sh`): breaking `course_locks_all_announcements` is caught
  by the lock-all cases (0 of 4 identical).
- `write-safety/check.py`: no new flags (the 3 bookmarks flags predate this
  wave).
