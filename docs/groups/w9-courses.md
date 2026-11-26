# Wave 9: courses (slot 9)

One target done: `courses#show non-empty classic modules` (93 proxied
requests at cp8, the largest courses fallback).

## What changed
`courses#show` with a modules home view now renders the content
through the modules group's index renderer instead of handing any
course with modules to Rails. `index_page` is split into
`index_build(.., course_home)`; `course_home_classic` returns the
`load_modules` ENV, `_content_next` HTML (h1 swapped for the
course-home name div + h2), keyboard nav and bundle flags. In course
home mode it skips the students' modules tab check, the index side
effects (progression evaluation, `modules:` asset access) and refuses
V2, matching Rails' courses#show, which does none of those.
Students without a progression row for every module still fall back
(`courses#show modules student progression`): Rails renders unevaluated
state there and the renderer doesn't model it.
The re-export lives in `modules/progression.rs` (already `pub(crate)`)
because `modules.rs` and `html_fragments.rs` held the modules worker's
uncommitted edits; the modules owner may move it to `modules.rs`.

## Gates (worktree at 0c31cb3f203 plus this work)
1. `rust/scripts/courses/w9-home/http_diff.sh`: 11 of 11 identical
   (status, headers, ENV, #content/#right-side DOM, bundles, tokens):
   teacher, admin, TA, student, observer, outsider (401), logged out
   (302), unpublished course, student without progressions. 7 served
   by Rust; observer, outsider, anon and no-progression student fall back.
2. 55 check-suite ids (context_modules_teacher_homepage,
   context_modules_progressions, coursepaces_landing_page): 55/55 pass
   in external and in rust.
3. During gate 2: GET /courses/:id 34 rust, 5 proxy (student
   progression, not authorized, observer enrollment, special query
   param, page without a login).
4. Negative control: not run (timebox).

## Remaining (cp8)
courses#create (36), update complex field (26), show dynamic
stream/events/todos/tools (25), update web form (19), non-feed home
view (17), copy HTML form (16), and the rest of fallbacks-by-area.tsv.

## Security
No widening: courses#show authorizes `read` before this path, the
renderer reloads its own rights (INDEX_RIGHTS) and applies the same
visibility filters (modules_visible_to, DA) as the modules index.
Course name is HTML-escaped.
