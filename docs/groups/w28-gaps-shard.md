# Wave 28 Switchman server routing

5327e1a66a2 routed reads, account saves and attendance across servers.
1553ef351ec documented the first gate. 3425df251b7 routes enrollment
saves and callbacks to the course server and schema, including section
creation, associations, scores and due dates. It creates missing user
shadows, touches primary users and records the owning shard on root jobs.
See [fixtures and setup](../../scripts/w28-gaps-shard/README.md).

## Verification

- Slot 7, two PostgreSQL 14 servers. 45/45 account and attendance requests
  plus 18/18 enrollment requests on public and 18/18 on campus7 passed
  HTTP and DB comparison. Overlapping public rows stayed unchanged on
  campus7 runs. Repeated after merging date changes and jobs shard helpers.
  Later conference date and helper merges were compile-checked.
- Covered logged-out and denied requests, create, reuse, deactivate,
  reactivate, accept, conclude, reject and delete. Stock Rails fails its
  foreign key without a shadow. Rails used Switchman save_shadow_record
  before HTTP. Rust started without the shadow and matched the final rows.
- Forcing shard 0 on the root job passed HTTP but failed the delayed_jobs
  diff. Restoring the owning shard passed. Fallback sites stayed at zero.
  Write safety found the same nine existing web-core issues as the base.
- Rails passed 2,449 examples in 67 files. Rust initially missed one
  Selenium link count. Four files passed 722/722 on rerun, giving the same
  2,449 passing IDs. 17,062 + 1,502 tagged Rust responses, zero proxies.

The gate uses login users on remote courses. Reverse placement, linked
observers, bulk enrollment and notifications lack two-server fixtures.
Explicit public writes outside enrollment callbacks, including section
and term administration, still need their own routing and parity tests.
