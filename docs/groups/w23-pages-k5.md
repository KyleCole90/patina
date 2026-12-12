# Wave 23 pages and K–5

Slot 16 started at d6b92e350f3. The coordinator stopped
the wave before the route gates completed. The owned
routes still have 107 literal `Fallback(` sites, down
to 11 only in the unlanded patch. Both cp22 runs had
zero proxy hits in this area. The unchanged routes
leave that count at zero on the same traffic. There
were no missing Rails registrations.

## Landed shared work

- 141d2a0c374 and fbf632dec4f expose exception details
  and preserve controller page state for errors.
- 26893334cb9 shares the HTTP Vault check.
- ecb1aaf96c4 shares discussion lock checks.
- 14ea39a192f exposes rating and Turnitin defaults.
- 1e90f775451 and fc9394eb830 share quiz version time
  zones and attachment encoding jobs. The latter fixes
  a test-only SQL dependency in the server build.
- cdfb2cbd430 and 66c8a71adaa share assignment refresh,
  image settings, roster profiles and Career validation.
- 5ab53992287 supports action features and mounts.
- 99483872dd2 decodes captured path parameters for
  error reports and shares the ETag bypass.
- a9aa8c831af localizes classic module fragments. The
  Spanish K–5 comparison still needs a rerun.

## Left

`/scratch/wave23/pages-k5/pending.patch` saves the route
changes and expanded gate harness against 4a2d6fee888.
It covers wiki/API, block templates, context restores,
roster/usage, K–5 homes, help, reports, forwarding,
Career and JWT. The patch excludes the mutation.
Finish the gates before landing any of it.

Gate 1 served all 334 requests in Rust. 331 matched
Rails. The usage fixture tied 53 updated_at values.
Spanish module labels and a duplicate syllabus script
also differed. Fixes for those three await retest.
The full DB comparison normalizes PostgreSQL wall time
on newly inserted unsubmitted rows. The route table
passed. Write safety flagged only three pre-existing
bookmarks sites. Gate 2 ran 4,966 examples on Rails
with three failures and 510 on Rust with zero failures
before interruption. Gate 4 built the mutant and
reverted the source. The queued rebuild was stopped
before the negative control ran.

Remaining patch sites include two DynamoDB calls
(shell), two JOSE cases and encrypted credentials
(auth/shell), two rescue dispatches and unsupported
request context (auth), discussion serialization
(discussions), notifications (calendar-dash), and
accessibility checks (groups). See the slot log at
`/scratch/wave23/pages-k5/LOG.md`.
