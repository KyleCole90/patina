# Wave 8 worker: assignments (slot 7)

Window: 2026-11-26 ~10:50 to ~12:45 UTC, from HEAD 23510ea0fe4.

## Done
| Target | cp7 requests | Commit |
|---|---:|---|
| `assignments#show locked` (A2 student, date-locked) | up to 16 | assignments: serve date-locked A2 student show |

The `locked` fallback now runs after the A2 student branch. Rails renders
A2 for date-locked assignments. `PREREQS` is now `{unlock_at, asset_string}`
when the lock comes from `unlock_at` and `{}` when `lock_at` has passed.
Module locks still fall back (`in_module` and the serializer's prerequisites
fallback). The classic (non-A2) locked page is still a fallback. The cp7
count covers both views, so A2 moves about 7 of the 16.

The same commit fixes an existing A2 parity bug. `OBSERVER_OPTIONS`
was hardcoded to `[]` and `CAN_ADD_OBSERVEE: false`. Rails sends the
student's own `user_json`, and `CAN_ADD_OBSERVEE` follows `self_registration`.
The code mirrors `courses/home_html.rs`.

## Gates
1. `rust/scripts/assignments/locked/http_diff.sh`: 4 assignments (past-locked,
   future-locked, open, ADHOC-override-locked) x student, other student,
   teacher, outsider, anonymous gave 20 of 20 identical on status,
   content-type, location and ENV. The full HTML body differs on the
   unchanged open page too (robots meta, `<title>`, escaped preload hrefs).
   Those are existing shell differences, not this target's, so the gate
   compares ENV the way the courses-dashboard gate does.
2. `assignment_locked_spec.rb` check-suite ids, 7 of 7 passing in both
   external and rust modes.
3. Rust log, slot 7: assignments#show had 20 `served="rust"`. The remaining
   fallbacks were unauthorized/anonymous (by design) and 3 for module
   prerequisites from spec 1:1:3 setup.
4. Negative control: not run (timebox).

## Left
Everything else in the cp7 list: classic student view (70), complex params
(53), `#create web` (25), `#syllabus` (24), active rubric association (24),
classic locked page, and so on. The draft templates for classic show and
syllabus are in /scratch/wave8-leftovers/assignments/.

## Slowdowns
- The shared tree did not build (another worker's uncommitted
  `render_submissions_batch` change), so the work moved to a private worktree.
- commit-guard runs every commit one at a time on one shared target. My
  first commit-paths waited over 30 minutes and was killed.

## Security
Authorization is unchanged. The lock only changes env for users who already
pass `read` and visibility. Gate 1 covers the outsider and anonymous cases.
