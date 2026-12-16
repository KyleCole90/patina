# Wave 28 Switchman server routing

5327e1a66a2 resolves database_server_id before opening transactions.
Account creates and updates use the owning schema and return login-relative
IDs. Cache jobs carry a local record ID, global singleton and owning shard.
Cross-server joins use postgres_fdw imports, while writes use direct pools.
See [setup and fixtures](../../scripts/w28-gaps-shard/README.md).
The touched files had zero `Fallback(` sites before and after.

## Verification

- Slot 7, two PostgreSQL 14 servers with public schemas and overlapping IDs.
  45/45 requests served in Rust. Status, selected headers, JSON and database
  rows matched Rails, normalizing generated account UUIDs and their LTI GUIDs.
  Coverage includes authorized, denied and logged-out writes.
- Rails and Rust inserted an enrollment with a shadow user on the course
  shard. All non-key columns matched. Checked the returned global key against
  the stored row and rolled both transactions back. ID conversion tests passed.
- 59 files, 2,154 examples in both modes. Rails passed all. Rust had seven
  missing Selenium frame errors. The full dashboard file passed 40/40 on
  rerun. 16,263 plus 679 example-tagged Rust responses, zero proxies.
- Gate 4 caught both wrong statuses after bypassing the scoped course read.
  Clean repeat passed 45/45. Write safety unchanged, including seven existing
  web-core findings outside these paths.

The enrollment comparison covers the storage API with an existing user shadow.
General enrollment HTTP callbacks, creating missing shadows and unrelated
writes that explicitly target public remain outside this coverage.
