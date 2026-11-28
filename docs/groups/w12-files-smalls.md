# w12 files-smalls (slot 14)

Gates: HTTP parity scripts in `rust/scripts/files-smalls/w12/` (run.sh),
both-modes on the listed specs, served="rust" counts, negative control.

| commit | target | cp11 reqs |
|---|---|---|
| a73e01d416c | rce_linked_file_instfs_ids | 9 |
| 3a860745331 | content_shares GET/PUT/DELETE | 13 |
| bbce1e5ea78 | /epub_exports HTML | 6 |
| 2ee3ca54b66 | eportfolio show HTML | 26 |
| f5c7f82b556 | audit grade_change custom standard | 8 |
| 06ca9be00c3 | conversation stream items | coord |
| 8d43b5b8ea3 | files pages and file API tail | ~45 |
| 1e50699e34e | content_shares POST, /dashboard/eportfolios | 8 |
| c64676a4b1f | eportfolio page sections, file tree | tail |
| b13af72b438 | conv DELETE stream items, page comments | tail |
| cbec889bb98 | ai_experiences 401/404, group files 401 (G1 7/7) | 3+2 |

Blockers: Kaltura media (61, external); inline_view CSRF 422 page
(slot 3); migration_selection LTI (8); quizzes2 export (New Quizzes);
AccessVerifier/session writes: safer files domain, verifier, flash
(slot 16); Rails lacks ORDER BY: eportfolio file lists, multi-receiver
shares, /files with several enrollments (nondeterministic).
