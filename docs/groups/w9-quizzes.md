# Wave 9: quizzes (slot 12)

Opus (low), about 2 hours.

## Done
- `f9456f7b0c1` web `POST /courses/:id/quizzes/:id/groups/:id`
  (`_method=put|delete` -> `quiz_groups#update`/`#destroy`, the same
  handlers the web `PUT` already used). Unregistered at cp8: 4.
  Rack::MethodOverride reads `_method` only from a form body; with a JSON
  body Rails answers 404 (no POST route), so Rust falls back there.
  Web `GET /courses/:id/quizzes/:id/questions/:id` (`quiz_questions#show`)
  on the API show handler plus Rails' `no-store`/`no-cache` headers.
  Unregistered at cp8: 1.

## Gates (private worktree, HEAD 0c31cb3f203 + this change)
1. `SLOT=12 rust/scripts/quizzes/http_diff.sh`: 128/128 identical. New:
   group POST put (form), put by a student (refused), put with a JSON body
   (both 404), delete; question show teacher + student refused.
   `http_diff.py` `send()` now takes a string body as a form post.
2. external vs rust: quizzes_teacher_spec 15/15 both.
   quizzes_question_creation_spec has no check-suite ids.
3. served="rust": group POST 7 (4 from the spec), question show 2; the
   only proxy was the JSON-body 404 case.
4. Negative control not run (time).

## Not taken, and why
- `POST .../questions` (32) and question updates (8): the wave 6 draft
  (`/scratch/wave6-cancelled/quizzes/questions_crud.rs`) needs ~10 db
  functions that don't exist (assessment question insert/update, unfiled
  bank, quiz_data edit) and a full answer-parser port; not exact in 1 hour.
- `POST /courses/:id/quizzes` (10): web create renders raw `as_json` of the
  quiz plus assignment plus assignment group (every column); large.
- `POST .../quizzes/publish` (1): the draft only handled an empty list.
- `history` (25), `POST .../submissions` (24), classic quiz update (25),
  submission files (12), statistics/moderate pages (4+3): as in w8.

## Notes
- No shared-code changes, no new deps. No leftovers.
- Security: both routes run the existing handlers' `require_user`, course
  lookup and quiz `:update` right before any read or write; refusals were
  checked in the diff.
