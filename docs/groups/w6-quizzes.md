# Wave 6: quizzes (slot 12)

Start 2026-11-25 08:59 UTC, end 11:25 UTC. Commit a8fc8f18146. The Gemini worker hit a quota error about 3.5h into its box and lost its context. Opus (medium) took over: it checked and committed the leftovers. It ported nothing new.

## Leftovers
- Tracked edits in 10 quiz files plus `quizzes_store.rs` (+2.7k lines). They compiled. Kept after these fixes:
  - edit page `return_to`: Gemini's `clean_return_to` approximated Ruby `URI.parse` (it rejects `a:/x`, which Rails accepts). Restored the 88ec14f44ea fallback and deleted the helper.
  - delete right: the closed-grading-period check used `Utc::now()`, not the test clock. Restored the `quiz delete closed grading period check` fallback.
  - quiz extensions JSON: `quiz_id` was an integer. `QuizExtensionSerializer` always stringifies ids (bug from before this wave, found by the new gate 1 request).
- 5 untracked files (classic_writes, extra_pages, history_page, question_banks, questions_crud; 6k lines) were never wired in and had 91 compile errors (missing db functions). Discarded; copies are in `/scratch/wave6-cancelled/quizzes/`.

## Security finding (classic_writes.rs extensions)
Rails `extensions` looks up the target through `@context.users_visible_to(@current_user, include_inactive: true)` (404 when out of scope), then checks `authorized_action(:add_attempts)`. Gemini's version checked any course student and wrote before deciding the response format. The fixed copy (`classic_writes.secfix.rs`) serves only a manage_grades caller with no section limit whose target is a current student. It falls back for everything else (section-limited caller, caller without manage_grades, non-student target, JSON) and decides those before any write. The file does not compile, so it was not committed or routed; the vulnerable code is not in the tree. Gate 1 now has a section-limited TA (section A) acting on student2 (section B): the submission show, the submissions index, and the API extensions POST all match Rails. For the API extensions POST, Rails also allows the TA (the API controller has no section scope).

## Gates (private worktree: HEAD 17c039008e1 plus these files)
1. `rust/scripts/quizzes/http_diff.sh`, SLOT=12: 103/103 identical, including 3 section-TA requests and 15 refusal checks.
2. 377 check-suite ids in 20 files (16 quiz API specs, da_quizzes, quizzes_teacher, edit_quiz_teacher, take_quiz_student): external 377/377, rust 377/377.
3. Quiz-path requests during gate 2: rust 423, proxy 143. On the same files, cp5 had rust 299, proxy 285 (cp5 ran whole files, so the denominators differ slightly). Top remaining reasons: `quiz delete closed grading period check` 19, `quizzes#take restricted quiz` 8, `quizzes#show not visible to user` 7, `quiz_statistics aggregate calculation` 5, `quizzes#take no submission` 3, `quizzes#edit return_to` 3, `quizzes_api update unparseable datetime` 3.
4. Negative control: making `extra_attempts` off by one in the extensions JSON failed 6 of 8 extension examples (quiz_extensions and course_quiz_extensions). Reverted.
`table_tests` passes.

## Remaining
Unregistered: classic `POST /courses/:id/quizzes/:id` (update), submissions, history, questions, question banks, groups/:id, extensions. They need the discarded files rewritten against real db functions. The closed-grading-period delete check needs the request clock threaded into `eval_quiz_rights`. `return_to` needs an exact `URI.parse` port.

No shared-code commits. No new dependencies.
