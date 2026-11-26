# Wave 9 worker: assignments (slot 7)

Window: 2026-11-26, about 2 hours, from HEAD 0c31cb3f203.

## Done
| Target | cp8 requests | Commit |
|---|---:|---|
| `assignments#syllabus html view` | 24 | e6df31d132c assignments: serve the syllabus page in Rust |

The handler renders the header, the edit form, the course summary table, the
mini calendar and group weights. The ENV holds rce_js_env,
CONTEXT_ACTION_SOURCE, tutorials, SYLLABUS_PER_PAGE, CAN_READ and
SYLLABUS_BODY. It logs asset access the way Rails does. Rails' `form_for
:course` has no `@course`, so the textarea is always empty; Rust matches that.
Requests that still go to Rails, each with its own named reason:
- bodies that `user_content` could rewrite (anything but p/strong/em/br and
  no `&`)
- `read_syllabus` without `read` (public syllabus, user_content is_public)
- courses with grading periods (sidebar_periods_weighting)
- immersive reader on (layout mount point; same as pages/html.rs)
- weighted groups that tie on position (ICU collation order)
- tab disabled

`deferred_js_bundle :syllabus` is emitted through `Page.prefetches`, as
gradebook/pages.rs does. The shared layout.rs had another worker's uncommitted
edits, so I left it alone. As a result the deferred push is its own script tag
after the bundles tag. Rails emits one tag. Specs don't see the difference.

## Gates
1. `rust/scripts/assignments/syllabus/http_diff.sh`: 4 courses (plain,
   weighted, no summary, complex body) x teacher, student, outsider and
   anonymous gave 16 of 16 identical. Compared: status, content-type,
   location, ENV, the #content HTML and the #right-side HTML, with whitespace
   between tags normalized.
2. The 14 syllabus check-suite ids passed 14 of 14 in external and 14 of 14
   in rust mode. The first run failed 1:1:1:1 (immersive reader) in rust
   mode; it was fixed by the fallback above.
3. Slot 7 log: 17 `served="rust"` on the syllabus path. The fallbacks were
   unauthorized/anonymous (by design), complex body, immersive reader and a
   horizon course.
4. Negative control: not run (timebox).

## Left
Classic student show (70), complex params (53), `#create web` (25), active
rubric association (24), `#edit module overrides` (16), and the smaller
reasons. I skipped classic show because its ERB covers every submission form
and could not be matched in an hour.

## Security
Rust serves only users with course `read`. Everyone else falls back as before.
Gate 1 covers the outsider and anonymous cases. Request text is never
rendered unescaped; the syllabus body is output raw only when it is plain
markup, which Rails also outputs raw.
