# Wave 20: quizzes (slot 11)

Area: `crates/web/src/routes/quizzes`, plus `question_banks_api.rs`.

## Counts

- `Fallback(` sites in the area: 354 before, 350 after.
- cp19 proxied reasons in quizzes: 2 of 3 ported.
  - Unregistered `POST .../submissions/` (web create): ported.
  - History page for a submission that needs grading: ported.
  - "page without a login": left, owned by accounts-shell (it needs a
    logged-out Shell).

## What changed

- Question banks:
  - Show page: a missing bank renders the 404 page with legacy math.
  - Bank questions: bookmarked banks are readable. With `inherited=1`, a
    root account matches any bank, as Rails does.
  - Web responses get the `no-store` cache buster. XHR responses do not.
- Question banks API: a logged-out caller gets 401 without `no-store`.
- Quiz submissions:
  - Web create, backup and answer posts get the cache buster.
  - Version YAML follows the attribute read order of each path (web,
    API, outstanding). `finished_at` shares the `end_at` anchor when
    Rails passes the same Time object.
  - Submissions now rebuild their attachment associations (delete, then
    copy from the quiz and its active questions), as
    `update_attachment_associations` does. Answers that link files still
    fall back before any write.
- Submission questions API: the output is always censored, as in Rails.
  Answer and flag render before they write, so a render fallback no
  longer turns into a 500.
- Show, edit and history pages: crumbs and form actions are paths. The
  history forms carry `utf8` and the CSRF token. `SECTION_LIST` moved
  before `ASSIGNMENT_ID` in the edit page env.
- `ErrorAt` gains `legacy_math` (files.rs literals set it false).

## Gates

- Gate 1 (`scripts/w20-quizzes`): 102 of 114 identical. Writes: 10 of 17.
  Every remaining diff is listed below and was there before this wave.
- Gate 2: 17 check-suite specs pass in external and Rust modes.
- Gate 4: a mutant title in the banks API must show DIFF.
- `write-safety/check.py`: 0 fallbacks after a write.

## Left, with owners

- Results renderer (question markup on show and history pages):
  quizzes templates, listed in w19-html-b.md.
- Edit page renderer attribute whitespace: quizzes templates.
- Answer and flag API: no `question_answered` event; YAML is a plain
  hash with `:validation_token`, not HashWithIndifferentAccess: quizzes.
- `score_statistics` id is one higher (Rails upserts twice) and
  `grade_by_ids` with several submissions swaps version order: grading.
- "page without a login": accounts-shell.
- `question_banks/{id}/edit` and `quiz_submissions/{id}/questions/{id}`
  stay proxied for the Rails routing 404: quizzes.
