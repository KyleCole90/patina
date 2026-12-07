# w19 graphql-e: GraphQL leftovers (slot 7)

Worktree base d603baf3b80. `Fallback(` in routes/graphql: 740 -> 724;
all rust/crates: 6914 -> 6898 (same count at base and after). Proxied
hits on these sites in cp18-rust/cp18-proxied: 0 before, 0 after (spec
traffic sends no GraphQL request to Rails for them).

## What changed
- b199751466e Times print in the request's Time.zone (user, else root
  account default), as `Types::DateTimeType` does; Rust printed UTC with
  no guard (a Denver teacher got `Z` for `-07:00`). Shared helpers:
  node_id/node_row_id, list_id, alias-aware field_path_pos,
  root_field_error_t; exec sends a projection that would reorder field
  errors to Rails.
- 5d437c2d060 legacyNode Discussion/ContextModule with a relay,
  non-numeric or missing id: Rails' NoMethodError 500 (+ ErrorReport)
  instead of null (10 handlers).
- 5e2a2dd0492 GetStudentSubmissionComments/NextSubmission via node(id:);
  GradebookStudentQuery userId and GetGradeSummary studentId as list
  prepares (wrong type 500, non-base64 Invalid input).
- 13cfe435d1a Outcome mutations (Update, Create, CreateGroup, Move,
  SetFriendlyDescription, ImportOutcomes): Rails' I18n execution errors
  in Rails' check order, prepared ids, Ruby blank? context args.
- af6e2dda4a1 CreateDiscussionEntry with a relay topic id: write, then
  the 404 from prep_page_view's `find`, no page view (was a fallback).
- ba52d63c44b GetProgressOverview/LtiAssetReports relay ids; dropped the
  user/account-zone guards in ops_reads (6) and ops_inbox_outcomes (3);
  GetStudentAssignment `__typename` order (pre-existing).
- dd95bb58edb Gate cases: rust/scripts/graphql/w19.

## Gates
- Gate 1, slot 7: w18 id-argument harness 13279/13340 (61 = new row
  ids/timestamps of mutations both servers ran; the 2 real ones fixed,
  170/170 after); outcome cases 151/151; gradebook 20/20; zone cases
  14/14; exec harness with fixture users in America/Denver 1648/1648.
  Rows: relay CreateDiscussionEntry writes the same rows on each server
  alone; ErrorReport rows equal but request_id/X-Forwarded-For.
- Gate 2: 16 check-suite files on /api/graphql, rust 397/397, Rails
  alone 370/397 (27 = React `ref` warnings, outcomes/insight specs).
  Rust served 2157, proxied 6 (none of these sites).
- Gate 4: dropping one GradebookStudentQuery error: 19/20 vs 20/20.
  (A message-only mutation of legacyNode passed the body harness: the
  500 body hides the message; the ErrorReport row check covers it.)
- write-safety check.py: 0. Unit tests routes::graphql pass.

## Left, and why
- GetDiscussionQuery perPage 0: the projection runs the known document,
  so the handler can't tell whether entriesTotalPages was selected.
- wave10 groupCategoryId/fileId: raw attribute casts, low value.
- StudentContextCard $studentId (read 4 ways), GetStudentAssignment
  submissionID (2 ways): per-field id reads still to map.
- UpdateConversationParticipants/ReplyConversation participant ids:
  padded ids compared as strings; needs probes.
- Zone: course-zone guards and module guards stay (lock text formats
  dates in Time.zone); dashboard ops parse date inputs.
- Deleted-topic guards (w17 graphql-c): CreateDiscussionEntry on a
  deleted topic is a 422 "Requires non-deleted discussion topic" with no
  write; the participant updates are normal 200s. Not ported.
- Mention parsing: done by html-b (517d4c164f6).
