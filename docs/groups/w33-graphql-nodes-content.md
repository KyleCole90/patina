# GraphQL content nodes, wave 33

- d1a3c89e221 shares content projection between roots and connections after
  the loader checks visibility. It reads module item sequences, progress and
  requirements, handles discussion fields and participant writes on demand,
  and projects file, folder, media, tool and page fields. Outcome nodes reuse
  the existing resolvers, including for public viewers.
- a45b60c34cc supplies sample IDs in the offline direct-root check. Both
  GetModuleSequence and GetRubricOutcome already ran live. The inventory
  now recognizes both plain and Apollo forms. Of 228 documents, 220 → 222
  dispatch and six are never sent by the browser.
- fed138e3f4f covers the invalid ExternalTool state enum and aliased error path.

## Five-role replay

Slot 10 used the wave 32 public set C snapshot and the field generator
from 82c6d132442. The baseline uses the wave 32 http-tail server. Each side
starts from the same snapshot. The gate checks status and body, then compares
public tables using the wave 30 masks. No outside services were called.

| Type | Baseline matches | Final matches | Reached keys |
|---|---:|---:|---:|
| Discussion | 8 | 370/370 | 296 |
| DiscussionEntry | 8 | 165/165 | 132 |
| ExternalTool | 21 | 105/105 | 0 |
| File | 150 | 150/150 | 0 |
| Folder | 76 | 110/110 | 0 |
| LearningOutcome | 84 | 105/105 | 105 |
| LearningOutcomeGroup | 56 | 70/70 | 70 |
| MediaObject | 8 | 45/45 | 0 |
| Module | 45 | 95/95 | 90 |
| ModuleItem | 56 | 100/100 | 100 |
| Page | 75 | 75/75 | 0 |
| Total | 587 | 1390/1390 | 793 |

The content changes alone reached 1,306/1,390. All 84 remaining probes
went through allCourses, supplied by the people worker.
With 34f6413428a all responses matched,
but standalone File.submissionPreviewUrl still produced a different
error report on missing rows. 2f8ac17b66e lets the file loader run
before returning a null preview without a submission. All 1,390 responses,
including 278 anonymous, then matched with no database differences.
The baseline differed in context_module_progressions, users,
discussion_topic_participants and error_reports.

The generator reached selected keys in only 793 responses. In particular,
File and Page probes encounter missing rows, Folder and MediaObject have null
parents and the allCourses tool list is empty. The w33/content.py replay
adds actual rows on set C, nested selections, cursors, aliases and role
checks. It compares database changes per case, including Rails error rows.
The original 24 cases improved from 2/24 to 24/24. Adding an alias on
the tool state error and selecting the standalone preview gave 25/25
identical, all served by Rust.

## Regression checks

The first pass across 29 files matched 3,945 of 3,948 cases. The table
shows the full reruns where noted. All other lines are first-pass results.

| Suite | cp32 | This worker |
|---|---:|---:|
| w30 six files and teacher | 462/462 | 462/462 |
| w31 gradebook and dashboard | 154/154 | 154/154 |
| w31 audit B, eight files | all | 1,240/1,240 |
| w31 audit A reads, modules, notifications | 762/762 | 762/762 |
| w31 audit A discussion writes | 156/156 | 155 then 156/156 |
| w31 audit A inbox | 266/270 | 269 then 266/270 |
| w32 public | 694/694 | 693 then 694/694 |
| w32 sweep, anon, adhoc, adhoc2, both avatars | 210/210 | 210/210 |

Both inbox runs differed in createConversation participant order. Discussion
writes differed only in notification policy row order. The first public
run matched bodies but the unordered favorites seed assigned different IDs
for rich-teacher-card-k5. All seven card-k5 probes matched on retry.
One matching student request was marked Rails on the first pass. All 14
external-tools cases were served by Rust on retry.

- The G4 control incremented moduleItemsTotalCount. The teacher query went
  from 1/1 to 0/1 with HTTP 200 on both sides. The first module returned
  4 instead of 3. The clean source was restored and the case passed again.
- GraphQL library tests passed 55 with one ignored. Write safety found
  zero fallbacks after a write. Gate-profile check and server build passed.

## Limits

The counts measure the generated selections and the populated cases.
They do not establish arbitrary depth or argument combinations. Some child
selections only request identity fields. The fixtures do not establish
full coverage of graded discussion submissions or nested folder trees.
ExternalTool state errors use the first visible list position. An outer
allCourses list with tools only on a later course can produce a different
index in the error report. The populated error case uses a single course.
Standalone file previews cover the argument-free field. The dedicated
grading queries handle submission-specific previews.
