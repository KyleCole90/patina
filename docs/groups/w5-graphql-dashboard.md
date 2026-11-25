# w5 graphql-dashboard (slot 3)

Gemini worker ported all 7 ops in 76c3494a43f (db module) and
f37260e25a5 (ops + gate scripts), then hit a quota error during
its final build. Opus took over: rebuilt HEAD (f37260e25a5, my
files unchanged at c0001769a91), ran gates 1-4. No code changes.
Start 2026-11-24T22:01Z, end 23:50Z.

## Requests moved (Gate 3, 24 spec files, rust mode)
Before: every op proxied (stubs at 492d6a08457). After:
| op | rust | proxy |
|---|---|---|
| GetDashboardNotifications | 172 | 0 |
| GetUserCourses | 144 | 0 |
| GetCourseInstructorsPaginated | 137 | 0 |
| GetUserAnnouncements | 133 | 10 |
| GetUserCourseWork | 130 | 17 |
| GetUserCourseStatistics | 113 | 0 |
| UpdateWidgetDashboardConfig | 63 | 0 |

## Gates
1. http_diff.sh: 43/43 identical (37 reads, 6 writes), incl.
   refused-user requests.
2. gate2.sh, 24 files: all pass both modes (external and rust,
   258 examples each). Run was killed mid-way once; the
   remaining 17 files were rerun on the same servers.
3. Above. Fallback reasons: GetUserCourseWork non-student or
   non-active section override (10), complex assignment
   override (6), adhoc override (1); GetUserAnnouncements
   api_user_content (10).
4. Emptying GetUserAnnouncements nodes: 5 of 8 examples in
   dashboard_announcements_spec fail; reverted: 8/8 pass.

## Remaining fallbacks
- GetUserCourseWork override variants: Rails override
  visibility rules not ported.
- GetUserAnnouncements messages needing api_user_content
  rewriting (links/media) still go to Rails.
Shared code: none. Rust lines: +4540 (db 799, ops 3741).
