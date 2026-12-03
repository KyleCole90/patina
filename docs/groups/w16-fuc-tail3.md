# w16 fuc-tail3

Slot 8, Opus. Base `8a8e38559d8`. Scripts in `rust/scripts/fuc-tail3/`.

## Ported
| Commit | Route / change |
|---|---|
| `87052cbe418` | users#grades sends Rails' SQL (no ORDER BY) |
| `3d7c7021dcb` | courses#create (web), courses#destroy (web, incl. `_method=delete`), courses#publish_to_sis (500 + ErrorReport without a grade export plugin) |
| `58cb4989a76` | users#destroy with enrollments and group memberships |
| `b6dfcb22a3a` | profile#update_profile (JSON); users#update preferences and stuck fields |
| `fa53fd0f0be` | files#reorder with sub folders (NoMethodError 500, backtrace masked); folder writes touch the context |
| `97d4febefae` | discussion_entries#create (web, course and group) |
| `4d8aa147f9c` | gate scripts |

Shared: `79c63597f4a` row helpers, `64a84aabcfb` rescue `log_only`,
`e76fcb2996f` new pseudonyms stuck `unique_id,workflow_state`, `4134c059798`
`cache_buster` (after_action) and badge counts only for HTML requests,
`c9862461467` conclude sets `conclude_at ||= now` (+stuck), default section
and assignment group columns, `f6c25e691b6` new topic participants take the
column defaults and stream item YAML strings follow Psych quoting.

## Left, and why
- pseudonyms#change_password, accounts/:id/files, files#index for group
  users, quiz and topic locks, and the 58 proxied cases from fuc-tail's sets:
  not reached. Time went to row-level parity of the create/destroy paths.
- Fallbacks kept in ported routes (all before any write): publish_to_sis with
  a grade_export plugin; web course create without a manually created
  courses account; users#destroy for observers, group leaders, appointments,
  conferences, moderated grading and similar cascades; update_profile with
  links, user services, name pronunciation or failed validations; entry
  create with a parent_id or plaintext_message, or a refused `:create`.
- Known difference: a new entry's stream item writes `last_reply_at` as a
  plain time where Rails writes an `ActiveSupport::TimeWithZone` object. The
  builder is shared with the API add_entry port, which has the same gap.
- The shared DiscussionEntry policy still treats every topic as threaded;
  Rails now checks `has_threaded_replies?`. The web entry JSON corrects
  `reply`; other users of the policy don't.

## Gates
- Gate 1 (HTTP + full DB row diff, logged-out and refused users included):
  sis_publish 16/16, course_web 29/30 (the left case is the random course
  uuid, masked after the run), update_profile 17/17, reorder_tail 13/13,
  user_destroy 10/10, users 52/52, entry_create 8/16 (the 8 are the stream
  item difference above). Masks added: `lti_id`, course `uuid` in bodies,
  `user_account_associations.updated_at` and entry participant timestamps
  (wall clock, differ between two Rails runs).
- Gate 2, both modes, check-suite ids, all 0 failures: profile_spec 51,
  courses_api_spec 427, course_index_spec 18, grades_public_spec 1,
  files_folders_spec 19, people_spec 75, discussion_topics_api_spec 245.
  The last one needs `both-modes-stack.sh` (64 MiB stack): a debug server
  overflows the 2 MiB default on topic updates, the base binary too.
- table_tests pass.
- Gate 4 (own target `/scratch/cargo/w16-fuc3-neg`): update_profile with
  the short name save disabled dropped to 13/17; the 4 short name cases
  differ in the body and in `users.short_name`/`stuck_sis_fields`. Reverted.
