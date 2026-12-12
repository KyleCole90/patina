# Wave 23 finisher: quizzes, Respondus and polls_ai

Slot 11. Landed the whole wave 23 ungated patch in two
gated pieces. Nothing was left over (no left.patch).

| Commit | What |
| --- | --- |
| 3889b7a6c1f | AI conversations, context documents, Smart Search |
| f7580d2307f | classic quizzes, banks, Respondus, shared callbacks |

| Route group | Fallback( before | after |
| --- | ---: | ---: |
| quizzes | 101 | 4 |
| respondus | 48 | 3 |
| polls_ai | 16 | 0 |
| Total | 165 | 7 |

## Fixes made to pass the gates

- Smart Search bookmarks use the Oj float format, and the
  index job records `sender_is_class: true` (self delay).
- Respondus 404 for XHR with the plugin off skips Rack::ETag
  (no Cache-Control), as Rails does.
- Unauthorized user-context pages: `user_url` is
  `/about/:id` only for the current user, else `/users/:id`.
- Rebased twice: merged upstream LTI launch rewrite
  (new_quiz_fields over the shared launch_fields), files
  purge helpers, and the late policy applicator's
  post-create path with the quiz date-change path.

## Gates

- Gate 1 (HTTP + DB, REQUIRE_RUST, slot 11, DB restored from
  a template-fresh snapshot per set): all served cases
  identical in 28 sets, including Respondus SOAP 117/117,
  AI 21/21, llm 17/17, search 26/26. Non-identical counts in
  changes, transitions, native, graded_dates and all are
  pages proxied by the shell's "course navigation flag"
  (new_quizzes_native_experience/AMS) and
  "LTI 2 apps or plugin settings" fallbacks in page/context.rs.
- Gate 2: AI piece 65/65 both modes on 4 files. Quiz piece
  rust mode on 111 files (2893 examples) vs Rails alone:
  Respondus :266/:337/:371 fail in both; rce_next:1069 fails
  Rails alone; two selective-release examples flaked once
  and passed on rerun.
- Gate 4: mutating the Smart Search relevance and the quiz
  "Take the Quiz" label gave 5 search and 3 public diffs.
- Write safety: only the three baseline bookmarks warnings.

## Left

- quizzes/common.rs: paced module deletion and quiz
  assignments with other submission types (grading and
  assignments owners).
- quizzes/submit.rs: GradeError fallbacks from the shared
  grade guard (grading).
- quizzes/take_page.rs: imported blank names need an
  Onigmo-compatible regexp; a new crate needs Kyle's approval.
- respondus.rs: non-ASCII stringprep and both LDAP login
  paths (auth).
- Not matched in gate 1: Respondus legacy-password upgrade
  crashes in Rails' Authlogic session maintenance when the
  thread holds a controller from an earlier request (depends
  on Puma thread history); course order of the legacy
  enrollment list comes from an unordered Rails query; bank
  ties of equal titles use Ruby's unstable sort.
