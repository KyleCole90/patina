# W29 tool-verify (slot 16)

Closes the two cp28 Part 5 `verification-only` rows for operator tooling:
`canvas-console` parity gaps and `canvas-migrate` multi-server and remote
verification. Started by a Gemini neon worker, finished on Opus.

## Counts

| cp28 row | Before | After |
|---|---|---|
| `canvas-console` parity gaps | verification-only: populated reports, options, locales, schema-only shards, TLS/Consul, New Quizzes, notifications unverified | 0 open: gated Rails vs Rust |
| `canvas-migrate` multi-server and remote | verification-only: multi-server runs and S3/InstFS audit unverified | 0 open: gated Rails vs Rust |

## Landed

| SHA | What |
|---|---|
| `7ce1f0e7ef6` | canvas-migrate: Switchman-style multi-server runs (`DATABASE_SERVER`, `SHARD`, `CANVAS_ALL_SHARDS`, direct secondary mode), secondary servers enqueue into the default server's `delayed_jobs`; audit files on S3 and InstFS; `expire` matches Rails `destroy_content` + `destroy_permanently!` |
| `def5edc981b` | Cargo.lock: `tokio-rustls` for canvas-console (crate already in the lock) |
| `5187c34e41f` | canvas-console + reports: all 20 reports with options, locales, CSVWithI18n, New Quizzes outcomes, notifications; `rediss://` and Consul-event cache clears; schema-only shard callbacks |

Crate added to a member: `tokio-rustls` (canvas-console).

## Gates

Rails and Rust ran on fresh copies of the same DBs on an `--internal`
Docker network (no outbound route; checked with a curl that failed).
External services are loopback fakes.

- `gate_migrate_all.sh`: pg1 + pg2 full schema, row and sequence diff for
  Mode A (Switchman orchestration), Mode B (direct secondary), idempotency
  in both directions (Rust re-run, then Rails `db:migrate` runs 0
  migrations). Then `gate/gate_audit.sh`: S3 and InstFS write (twice, for
  md5 dedup), `infer_encoding`, and expire, comparing rows, jobs, folders,
  per-id expire outcome and the fake's HTTP log.
- `gate_console_all.py`: 20 reports on the seeded DB, 15 option and
  notification cases, es/de/ja/ar, schema-only shard isolation, TLS +
  Consul wire comparison.
- Gate 4: mutants of `data.rs` `is_default`, audit child check, Consul
  body and outcomes BOM each failed their gate; sources reverted.

## Differences found and fixed

- Audit expire: Rust promoted a dedup child (copy content, re-root). Rails
  `destroy_content` raises "must be a root_attachment" for a child, and a
  root with children loses its content before the row delete fails on the
  foreign key. Rust now does the same.
- `AccountReport#title`: Rails `titleize` has CSV as an acronym, not SIS or
  LTI ("Sis Export CSV" in failure messages).
- StudentReports add "Include Deleted/Concluded Objects;" in `initialize`,
  before term and course; zero_activity and last_enrollment_activity were
  missing it.
- user_access_tokens: Rails orders `user_id, sortable_name, last_used_at
  DESC` (NULLS FIRST); Rust ordered by token id.
- Two compile errors left by the paused worker (`percent_encoding` not a
  canvas-web dependency, now `form_urlencoded`; a temporary borrow in
  `sis.rs`).

## Gate normalizations (documented, not product changes)

- Reports whose Rails scope has no ORDER BY (sis_export, provisioning,
  last_user_access, eportfolio, course_storage, lti_report) are compared as
  row multisets. Canvas `find_each` uses the `:copy` strategy and decodes
  rows straight from `COPY (<scope>)`, so Rails emits heap order, which
  changes when a row is updated. Rust orders by id.
- S3: aws-sdk's HEAD before GET and header vs presigned SigV4 are dropped
  from the HTTP log. InstFS: multipart framing length (payload length is
  compared) and `download=1` on reads (Content-Disposition only, in shared
  web-core code) are dropped.
- The gate flushes redis before each Rails batch: cloned DBs share ids and
  `updated_at`, so Rails' feature-flag cache leaked between batches.
- The TLS fixture is now a CA plus a leaf; the old self-signed CA used as a
  server cert is rejected by rustls (`CaUsedAsEndEntity`) and is not a
  production shape.

## Left

Nothing in scope. Note for operators: Rails `CanvasHttp` blocks loopback
InstFS hosts by default; Rust does not apply that filter to the audit
upload. It only matters for a loopback `inst_fs.app_host`.

Gate scripts, fakes and dumps: `/scratch/wave29/tool-verify/` (not in git).
