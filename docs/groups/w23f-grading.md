# w23f-grading (wave 23 finisher, slot 7)

Lands `/scratch/wave23/grading/w23-grading.patch`: submissions and
grading, gradebook, SpeedGrader, modules, pacing, and outcomes and
rubrics. The patch was rebased onto 6a2bbbe65ae.

## Commits

- dbd3be38652: Serve the grading, modules and rubrics tail

## Fallback( counts

The area covers routes/{submissions,gradebook,grading_config,grading_content,speedgrader,
modules,pacing,outcomes_rubrics}* and db/submissions_grading*.

- Area: 181 -> 31
- Repo (crates/): 2072 -> 1922 (counted at c731dce0fe0)

## Gates

- Gate 1 (HTTP + full DB diff, rust/scripts/w22-grading). On the final
  build: or 79/84, rubric_edges 164/169, module_pages 230/251,
  outcome_callbacks 78/78, submission_notices 48/48,
  submission_validation 61/61, mod 29/30. Each remaining diff is one of:
  - HTML whitespace (the parsed DOM is equal)
  - a random LTI_TOOL_FORM_ID in proxied tool launches
  - one stream item YAML key-order difference with equal values
- Gate 2: the check-suite spec files for the touched controllers, 7,181
  examples in Rust mode. There were 19 failures. Each passed on rerun in
  both modes except two flakes:
  - gradebook_grade_detail_spec has `.slick-row` lookups that fail
    intermittently. The control binary without this patch also failed
    1 of 84.
  - speedgrader_comment_library_spec:80 hit a Selenium client URI
    error once and passed on rerun.
- Gate 4: the ensure_wiki mutant was caught (courses.wiki_id and the
  wikis row differ).
- Write safety: only the 3 bookmarks.rs baseline warnings.

## Fixes on top of the patch

- Duplicating an assignment touches its assignment group.
- User rubric pages:
  - the 401 page has the right context and context features
  - the 404 page has ENV
  - the 500 page has its bundles and context
- A rubric association with no target raises before the write, so the
  rescue page can be proxied.
- Module publish warnings follow Rails' publish_failure_reason. This
  includes files that are already published.
- Legacy (non-enhanced) rubric pages in a non-English locale still
  proxy (+2 sites). Base proxied them, and the Rust page has no
  translations.

## Left, and why

- These need external services or paths that are not ported: outcomes
  service, Turnitin/VeriCite, AcademicBenchmark, eportfolio snapshots,
  LTI asset processor notifications, rubric criteria_via_llm, and TTF
  subsetting for non-WinAnsi PDF comments.
- The rubric association destroy fallbacks remain on the shared
  `AssociationDestroy` used by quiz deletion. The rubric association
  route itself handles both cases.
- The patch's display and in_rce work for module external tools was
  dropped in favor of upstream's LTI tool_item. The "item_redirect
  external tool display param" fallback remains.
- progression publish_final_grade, pv5 grading content, and the
  generic GradeError passthroughs.
