# Wave 23 finisher: pages and K–5

Slot 16. The finisher started at f0847d800f9 and applied
`/scratch/wave23/pages-k5/pending.patch` cleanly. It
landed the patch in two gated pieces. The area's
`Fallback(` count went from 107 to 11. The cp22 runs
had no proxy hits in this area, so the proxied count
stays at zero.

## Landed

- f8f89bce75e serves wiki pages, block templates,
  context restores and usage, group profile messages,
  K–5 homes and course invitations. It also fixes two
  gate 1 diffs from the wave 23 run. The Spanish module
  prerequisite label now uses the Rails
  `prerequisites_message.labels` key. The homeroom
  syllabus now says Important Info and shows no course
  summary. It was merged by hand onto 27504965fa6
  (courses): K–5 homerooms now render through the
  shared `assignments::syllabus_view`, and the courses
  anonymous flow keeps the K–5 login redirect.
- 0dd40f07248 serves help links, error reports,
  forwarding, Career validation and jwts/refresh edge
  cases (chrome.rs and chrome_counts.rs).

## Gates

- Gate 1 (v4 binary on 27504965fa6 plus the patch):
  334 of 334 identical and served by Rust. The courses
  `course_home` set was 20 of 20. JSON key order is
  normalized as in the wave 23 harness.
- Gate 2 in Rust mode. Rails mode was taken from the
  wave 23 run. The rest of pages-specs had 698
  examples. One planner example
  (`student_planner_spec.rb:550`) failed and then passed
  on rerun. The K–5 specs passed 289 of 289 on v3 and
  again on v4. The targeted chrome set had 622 examples.
  Three `account_admin_auth_providers` examples failed:
  the specs read the new row before the form save
  finishes. All three passed on rerun, and they passed
  in cp22.
- Gate 4: the template create mutant gave 21 of 23. The
  error param mutant gave 38 of 43.
- Write safety: only the 3 existing bookmarks sites.

## Left (11 sites, each owned elsewhere)

- chrome.rs: `ReleaseNote.enabled?` ×2 (DynamoDB,
  shell), JOSE token errors ×2 (auth), the reCAPTCHA
  key in encrypted credentials or the HTTP Vault
  (auth/shell), two rescue dispatches and an
  unsupported request context (auth/shell).
- pages/api_handlers.rs: updated-page notification
  rendering (calendar-dash) and `canvas_a11y` checks
  (groups).
- k5_subject.rs: discussion topic serialization
  (discussions).

Nothing is left over, so there is no left.patch.
