# Wave 26 course home

## Scope and counts

Starting at 4a8bbeffaa5, the files under `routes/courses/` other than
`writes.rs` and `extra_actions.rs` (courses-writes), plus `routes/courses.rs`,
went from 63 literal `Fallback(` sites to 1. All 61 handler sites and the
local flag error conversion are gone. The brief counted 62. There were
two shared conversions in the parent module.

The one remaining site is the workspace-wide `From<canvas_serializers::Unported>`
conversion in `routes/courses.rs`. It is used outside courses too.
It still carries live serializer errors, including incomplete module,
assignment, attachment and course projections. Removing it depends on the
serializer owners (other, assignments-api, files-core and api-users for the
web error boundary) resolving those paths. Changing the conversion to a
generic HTTP error would lose the Rails response on those requests.
No new crate was needed.

## Commits

- df4b4ab579e escapes Markdown substitutions in titles with the shared
  Redcarpet renderer, including self-enrollment.
- a8ca3afc830 shares profile, observer and course page helpers.
- 41458a883fe applies differentiated module and assignment visibility,
  grading periods and lock rules to progress and effective dates. It also
  handles course includes, roster services, role errors and K–6 tabs.
- 47415b86395 restores syllabus version YAML and handles conditional
  release, YouTube conversion and offline export progress and jobs.
- 021cb6038a4 renders localized activity, feedback, classic module and
  syllabus views and shares the locked wiki page projection.
- 7728283072c handles observer, K–5, Horizon, public and invitation home
  flows, including preview sessions, registration, date restrictions,
  multiple sections, rejected invitations and non-HTML errors. It also
  publishes grades through the Instructure CSV plugin and schedules
  expiry for pending publications.

## Verification on slot 3

Gate 1 used the w25 driver extended under `/scratch/wave26/courses-home/`.
The driver checks the serving backend and compares HTTP responses and
public-schema rows from the same snapshot. Two Rails runs showed wall
clock variation in module progression created_at and updated_at. Those
two columns were added to the existing timestamp masks.

| Cases | Matching responses and database changes |
|---|---:|
| Main home, permissions, tabs, roster, Markdown, progress, includes | 65/65 |
| Missing built-in role | 4/4 |
| Non-HTML templates | 2/2 |
| Restore, mastery, offline, scan and conversion | 29/29 |
| Activity, classic modules and syllabus | 25/25 |
| Spanish instructor | 2/2 |
| Invitations with previews off and on | 34/34 each |
| Wiki home, including locks and editor attributes | 12/12 |
| SIS status and publish, including unauthorized requests | 5/5 |
| SIS timeout, missing endpoint, disabled plugin and bad format | 4/4 |

The SIS fixture in `rust/scripts/fakes/grade_export.py` runs on the
private Docker network at port 8093. Seven paired uploads matched exactly
in content type, path and CSV bytes. One run had the same two students
in reverse order in two status responses. Rails groups an unordered
`student_enrollments.not_fake` relation. Rust uses enrollment ID order.
Both the earlier run and a fresh seed matched without sorting the test
output. Production delivery, network failures and custom grading schemes
were outside this fixture. The missing-template error text includes Rails
view paths from the test deployment. Refresh `view_paths.txt` if those
plugin paths change.

Gate 2 ran 4,349 distinct check-suite example IDs from 169 files in both
modes (4,875 selections including overlapping batches). The first 3,445
selections logged 30,448 Rust responses. Further course, syllabus/module
and wiki batches logged 2,662, 5,471 and 3,797 respectively. No proxies
appeared. A module tray test failed in each mode on different examples.
Rails also saw assignment, upload, editor focus and preview timing
failures. All eight failures passed focused reruns in both modes.
The final course invitation recheck passed 11 examples
with 104 Rust responses. Batch lists, logs and traffic are in the scratch
directory above. After merging the assignment format routes, the
rebuilt server passed both non-HTML comparisons and the invitation recheck.

Gate 4 changed the Markdown title default. Both comparisons detected
the mutation (0/2 identical), then the clean build matched. The four
canvas-web table tests passed. Write safety had no new findings.
