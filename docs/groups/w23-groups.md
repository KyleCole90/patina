# Wave 23 groups

No implementation SHA landed before the coordinator stopped the wave.
The checkout started at `d6b92e350f3`. The landed count of `Fallback(`
remains 239 to 239 (190 groups, 36 portfolios, 13 accessibility).
Both cp22 runs had zero area proxy hits, so the baseline remains zero.
The route inventory had no unregistered actions for these controllers.

## Left

The full ungated work is in `/scratch/wave23/groups/ungated.patch`.
It applies to `4a2d6fee888269d87e2fd1a2641397d843123c0a`. Logs, case
lists and response dumps are in the same directory. The patch reached
72 sites locally (63 groups, 1 portfolio, 8 accessibility).

* Groups covers roster and category writes, membership broadcasts,
  imports, group pages, collaboration saves and conference scheduling.
  Preserve the first write when a later callback raises. Legacy member
  JSON deliberately leaves OTP ciphertext and salt null.
* Portfolios covers rendering and saving sections, spam checks,
  submission previews and exports. Accessibility covers guard failures,
  invalid resources and scan limits.
* Remaining dependencies include LTI launches (lti-launch), Google Drive
  and conferencing plugin APIs (groups), assignment overrides and late
  policy (assignments and grading), discussion refresh and graded content
  (discussions), cross-context events and localized dashboard content
  (calendar-dash), non-course submissions (grading), syllabus versions
  and shared YAML, collation and sharding support.

## Verification before shutdown

Gate 4 caught the spam classification mutation in the eportfolios table.
The mutation was reverted. Thirteen focused tests passed on an earlier
revision. The last write-safety scan reported only the three existing
bookmarks findings.

Gate 1 compared HTTP and public database rows on slot 14. Checker cases
passed. The latest completed build still had differences in conference
HTML, event association caching, error reports, navigation, section pages
and portfolio previews. Participant ID lists were compared unordered
because the Rails query has no ordering. See `final.*.log` and
`rerun.*.log`. Subsequent fixes need a rebuild and new comparisons.
Build 4 failed against stale API parameter helpers. The matching upstream
helpers were restored locally before the queued rebuild was cancelled.

Gate 2 completed 97 external spec files plus 10 calendar files. Rails
alone hit a duplicate default account setting in the SpeedGrader
gradebook navigation example. The first five Rust API files passed
250 examples. The rest of the Rust run and calendar coverage remain
outstanding. No area completed every gate.
