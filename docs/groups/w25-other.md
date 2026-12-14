# Wave 25: other

Area: `routes/accessibility*`, `accounts*`, `outcomes_rubrics*`,
`submissions*`, `gradebook*`, `quizzes*`, and every remaining site no
other wave 25 brief names (pages, respondus, migrations, page views,
modules, security, rescue, time_parse, vault).

`Fallback(` sites: 77 in the area at c920e64973f, 64 after this wave.
Four more went in other areas' files (the a11y scan callers in
announcements, assignments and the syllabus). The repo total went from
887 to 870.

## Changes

| SHA | Change | Sites |
|---|---|---|
| fb53395acaf | AcademicBenchmark import API against a fake AB Connect: authorities, publications, import. Imports queue through `migrations::queue_migration_with_settings` (worker from the plugin setting, `CC::Importer::CCWorker` for `CCWorker`, Ruby's TypeError for a nil worker). The content migration JSON reads `migration_type` from string keys only, as Rails does | 2 |
| fb53395acaf | Outcomes Service alignments (`outcomes_service.rs`): HS512 JWT, `api/alignments` paging, external (Quizzes.Next) quiz alignments in `outcome_alignments`, mastery distribution and contributing scores. The logged-out `outcome_alignments` 401 runs before the context load, as `require_user` does | 3 |
| dde0fc95cdb | a11y crate parity with Ruby's checker: the css_parser port, comments, foreign (SVG/MathML) elements and namespaced attributes, raw-text parents, gumbo's depth and attribute limits, per-rule rescue, and the fixer's error messages. Content deeper than Ruby's recursion raises `SystemStackError` (scan walk past 1010 levels below body, fixer parse past 1012) after the scan row commits | 11 |
| 8b312bcbc11 | Respondus logins with fullwidth or non-ASCII unique ids go through `normalize_unique_id`; a prohibited code point raises as Rails does | 1 |

Proxied in the gate 1 sets: at HEAD every AB available and import case,
every OS alignment case (the sites proxied whenever OS was provisioned)
and every a11y case deeper than 1000 levels went to Rails. Now none do.
In the OS variants with a quiz_lti assignment, the results, rollups,
mastery and contributing cases (7 of 12) still go to Rails through the
deferred results site below.

## Gates

- Gate 1 (`rust/scripts/w25-other`, slot 16, fakes on network
  `w25o-fakes`: AB Connect, Outcomes Service, Turnitin and VeriCite hosts
  behind a gate CA):
  - ab, 13 variants (default, no plugin, disabled, 500, null partner,
    bad signature, no key, no worker, symbol keys, no user, bad user,
    no rights, junk user): 23/23 each.
  - os, 6 variants (results, alignment summary only, service down, two
    alignment pages, no provision, plain external tool): 12/12 each.
    `outcome_service_results_to_canvas` is locked on, so with a quiz_lti
    assignment the results, rollups, mastery and contributing cases reach
    the deferred OS results site and are proxied in every variant but
    `osext`. In `osext` the assignments use a plain external tool, and
    all 12 cases are served by Rust, including the `E_` alignments.
  - a11y (deep pages, scans and fix previews, logged out): 9/11. The
    two diffs are img-leaf pages 1004 and 1006 divs deep. Ruby's walk
    overflows about 6 levels earlier with an img leaf than with a text
    leaf, and Rust models only the text-leaf limit. Both answer 500;
    only the error report message differs.
  - Offline differentials against Ruby in the test container: checker
    282/282, fixer and preview 2712/2716. The 4 are depths 1013 and 1500:
    the runner's main thread has a bigger stack than Puma, and the Puma
    limit was measured over HTTP.
  - respondus (`SLOT=16`): 120/120, with the new login cases.
- Gate 2 (rust mode): 19 check-suite files: the outcome results,
  outcomes, outcomes import, LMGB, content migrations, wiki pages and
  announcements APIs, every accessibility checker selenium spec, and the
  outcomes selenium specs. 0 failures in rust mode. External mode had 1
  failure in wiki_page_accessibility_spec that passed under Rust.
  outcomes_api_spec and outcomes_import_api_spec passed again on the
  final binary.
- Gate 4 (`gate4.sh`, `gate4-run.sh`): a mutant that rewords the AB
  queue error, prefixes external contributing alignments `Q_`, and raises
  the walk limit to 1011 was caught: ab abnoworker 17/23, os osext 9/12,
  a11y 8/11 (`scan txt1011`).
- Write safety: 86 flags, the same as HEAD. `check_raised` renders Rails'
  500 page after its callers commit, and is annotated.

## Left in the area (64)

- Multi-shard (shell-dashboard owner): accounts_api x5, accounts,
  accounts_extra, admin_notices, inbox x2, audit/linked, sis_jobs jobs_v2
  x2.
- Notification rendering (notifications owner): notifications.rs x5,
  pages/api_handlers.rs:1562, GradeError passthroughs in
  gradebook/update_submission x5, submissions/updates, quizzes/submit,
  db submissions_grading x2.
- LTI asset processors (lti owner): misc.rs x2, submissions/updates,
  db submissions_grading.
- JOSE services JWT conduits (shell-dashboard): chrome.rs x5, auth.rs x2.
- Vault AWS IAM and respondus LDAP x2 (auth-ldap owner).
- release_notes `User#save with callbacks` (api-users owner).
- k5_subject (discussions owner).
- accessibility.rs: syllabus versioning (courses-writes owner); graded
  discussion topic fix (needs an `Assignment#save` port).
- outcome_results.rs:519: Outcomes Service results conversion. This is
  Rails' in-memory LearningOutcomeResult build with its Rails.cache, a
  large port of its own.
- rubrics_writes x2 and quizzes/common: `Assignment#destroy` point
  folding and uniqueness on rubric association destroy.
- Turnitin support_helpers x2 and show_vericite: the fakes are on the
  gate network, but the Turnitin/VeriCite clients aren't ported yet.
- comments_pdf: Prawn TTF subsetting for non-WinAnsi text. Not started.
- page_views pv4: `Pv4Client` against config/pv5.yml (needs a fake pv4
  service).
- modules/progression publish_final_grade: `Course#publish_final_grades`
  runs `send_final_grades_to_endpoint` inline in tests (score recompute
  and the SIS post).
- modules/duplicate_content, security.rs x2, security_yml, rescue.rs,
  time_parse x2: shared helpers whose fallback depends on callers in
  every area.

## Found, not fixed

- An a11y issue whose node_path is longer than 1024 characters (about
  255 nested levels) makes the issue insert fail. Rails rescues it in
  `ResourceScannerService#scan_resource`: it writes an error report,
  marks the scan `failed` with the report id, and answers 200. Rust's
  scan handlers (pages, assignments, announcements, topics, syllabus) and
  the course scan job answer 500. This predates this wave.
