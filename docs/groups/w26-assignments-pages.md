# Wave 26 assignment pages (slot 2)

Assignment routes outside `api_crud` had 69 literal `Fallback(` sites at 4a8bbeffaa5. At 4dd3354cf98 one remains in `web-core/src/routes/assignments/submittable.rs`. The assignments-api worker owns that linked quiz update and has removed the guard in their pending change.
No new crate dependencies. Gate builds and shared assignment edits accounted for most of the wait.

- c395b7c8ae1 and 1bfa6acdb03 render localized locks and rubric/tool views, including A2 and LTI launches. Admin readers bypass the student lock per AbstractAssignment.
- 2dda6f83ea6, ab3deb57a5a, 8b2c02e2b05, 7a3b8b36137 and 00b6f9b5c87 handle Outcomes clone retries, resource links, login, terms and external content.
- c2ffe3f693e, db9be8639cd, 6adfb835e55 and e9a18880123 cover assignment broadcasts, checkpoint dates, differentiation tags and invalid topic overrides.
- af6bd47a30a, 25c7a5f7175 and d971dae9e91 load similarity settings, quiz deployments and LTI 1.3 form links.
- 66166426c1e and 5998736ad92 run linked assignment saves on quiz publication. 47d87be42c5 validates quiz dates. 2232cb86b41 syncs Mastery Paths assignments.
- 6b8ca7127cb handles version errors and nullable GUIDs. 5ee00b57458 and 0375953537f share submission visibility and deliver peer review requests.
- f1ae4d0edd6 shares wiki callbacks. ec9740bab4e deletes linked pages and peer children. 9ea3e2b1ca0 restores linked records, versions, module links and subscriptions on duplicate and blueprint retry.
- 5da3e1ad6c3, f9ed6ddd1ae, b0b436dd8cc and 400805a0ac2 add the Gate 1 fixtures in `rust/scripts/w26-assignments-pages`.

Gate 1 compared HTTP and full database rows, including unauthorized and logged-out requests and a local Outcomes fake.
After merging shared edits and migrating the split, I reran quiz dates (10), quizzes (24), versions (6), peer reviews (14), topics (10), checkpoints (16), wiki (7) and copy/delete (19). All 106 matched Rails and ran in Rust.
Launch form IDs, signatures, nonces, review slugs and submission anonymous IDs vary. On two earlier runs I compared generated submission ID sets and row contents separately because Rails allocated IDs in a different student order. The final copy run matched directly.
Gate 2 ran both modes on affected files. Rust passed the 1,501 show examples and 550 additional edit, login, launch and discussion examples after retries.
The 152 checkpoint, 260 date and 272 quiz examples passed after three widget retries in both modes. All 262 assignment, calendar and group examples passed on rerun.
Page deletion passed 271 examples on Rails and 270 on Rust. The remaining focus test passed on Rust and failed on Rails in isolation.
Gate 4 caught the French lock explanation mutant. I restored the source and verified the clean response. Write safety found six pre-existing warnings outside assignments in web-core.

| UTC start | UTC finish | Ruby + ERB in the full assignments group | Rust lines across these commits |
|---|---|---|---|
| 2026-12-14 18:30 | 2026-12-15 21:12 | 22,827 raw (13,955 code) | 2,969 added, 2,070 removed |
