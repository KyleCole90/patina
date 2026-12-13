# Wave 23 finisher: groups

Slot 14. The finisher started at f0847d800f9 with
`/scratch/wave23/groups/ungated.patch`. It landed the patch in
two gated pieces. The area (`groups_collab`, `eportfolios`,
`accessibility` routes) went from 239 `Fallback(` sites to 74
(65, 1 and 8). There is no left.patch.

## Landed

- 51ffc78b98a: portfolio saves and accessibility guards.
- 00b4d805720: group, collaboration and conference writes. This
  includes the calendar, notification, Drive and LTI support
  code those writes call.

## Fixes made to pass the gates

- The patch was cut against a newer base than the worker's
  tree, so it silently reverted upstream code. Those 7 files
  were redone as 3-way merges. The tree was later rebased onto
  c60a5cc7961, 7328d8e2e86 and dbd3be38652.
- On first visit, the group JSON lists `root_account_id` and
  `sis_source_id` first only when the group has a
  `sis_source_id`. Rails' uniqueness check reads them only then.
- `section_user_ids_map` uses Rails' own `users.*` join, so the
  rows come back in Rails' order.
- Whitespace now matches Rails: the collaboration textarea,
  iframe, `<br/>` and sidebar `</p>`.
- An invalid Google Docs title on an HTML request returns the
  unreported 422 page. Creating a Google Doc no longer touches
  the course.

## Moved back to Rails, before any write

- `groups#new` in a section context. The patch's page was
  dropped, and `/scratch/wave23/groups/ungated.patch` keeps it.
- Changing a conference's type through a calendar event. Rails
  saves the new type's settings with the old class.
- A portfolio preview of a URL submission with no screenshot.

## Gates

- Gate 1: all 31 w23 sets match, except cases Rust sends to
  Rails, where Rails' report adds `HTTP_X_FORWARDED_FOR`.
- Regression check: the w20, w21 and w22 sets were run on these
  builds and on a rust-port baseline build. Every diff left in
  them also occurs on the baseline, or is a Rails query with no
  ORDER BY.
- Gate 2:
  - P1: 37 spec files, all green.
  - P2: 94 files, green. A targeted rerun of 20 files after the
    rebase is green in both modes. Each flaky example passes
    when rerun.
- Gate 4: both mutations were caught.
- Write-safety: no new findings.

## What is left

- Plugin and remote APIs: BigBlueButton, Wimba, Google Drive
  tokens and documents, LTI collaboration launches and content
  items.
- Assignment side effects of group membership: override
  cleanup, LatePolicyApplicator, due-date audits, grading
  recompute.
- Multi-shard groups and conferences.
- Locale collation and non-English stream items.
