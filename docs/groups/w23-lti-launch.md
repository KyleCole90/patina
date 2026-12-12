# Wave 23 LTI launches

- `01f71f545c0` shares transactional assignment and tool-tag writes,
  controller error metadata, launch activity and native quiz navigation.
- `69cfed184aa` handles LTI 1.1 and 1.3 launches, content selection,
  deep-link assignment and module writes, resource links, sessionless
  launches, variable expansion, authorization, public keys, signed
  returns, report review, EULA and mock launches. It also covers
  malformed data, anonymous users and failures after writes.

Owned paths went from 156 literal `Fallback(` sites to zero. Additional
shared and caller paths stayed at 71. No owned route was unregistered.
The sole cp22 proxy (missing OIDC URL) was fixed before this wave in
`296660da2d6`. The cp22-proxied count was zero and remains zero.

## Checks on slot 3

- Gate 1 compared HTTP and full public-schema row changes against Rails.
  All 369 matched and served.py identified Rust for every response.
  The all23, regression, nooidc and unv sets covered 258, 89, 11 and 11
  cases respectively, including denied and logged-out requests.
- Gate 2 ran all seven applicable files in both modes, 166 examples.
  Both failed student module navigation and asset processor EULA.
  An intermittent empty assignment validation message reproduced on
  Rails and passed on the Rust rerun. No Rust-only failure remained.
- Gate 4 caught the mutated selected HTML in JWT, show and retrieve.
  The script reverted and rebuilt the original. The write-safety scan
  flagged only three pre-existing bookmarks sites in the worker base.
- The commit guard built the merged changes including the independent
  roster helper and re-export from `cf6b7f8393b`.

## Left

No known owned fallback or unregistered route remains. The three
Selenium failures above also occur with Rails alone.
