# w29 tail-fixes

Small items left by wave 29 workers. Slot 3, Opus.

## Landed

| SHA | Item | What |
|---|---|---|
| 6bee6a96441 | 1 | `web/tests/ctx.rs` (`App.cookie_key` is no longer an `Option`) and `serializers/tests/differential_assignments.rs` (`unlock_at` is a `WideTime`). `cargo test --workspace --no-run` now builds every test target; these were the only two broken ones. |
| ff84d9b6ce4 | 6 | canvas-core `ruby_fixtures`: the decoder was right. Real Ruby (3.4) `Marshal.load("\x04\bf\b1.5")` is `1.5`, and the decoder has handled floats since d99cb99188e; `unsupported.json` was stale. Float moves to `marshal.json` with 21 cases from real `Marshal.dump` (±0.0, nan, ±inf, 5e-324, `Float::MAX`, exponent forms, a shared link), described by IEEE bits. Encode round-trips all 21 byte for byte. `cargo test -p canvas-core` passes. |
| 4cb0b880a5d, 84bc6636c68 | 3 | hyper-util dropped from canvas-web-core: the lock first, then Cargo.toml (lesson 27). |
| f71ed08187a | 4 | Upload failure email parity (below). |
| ed1def2ec5b | 4 | Copyworker gate sends both servers' mail to a loopback SMTP sink and diffs it. |

Item 5 (canvas-serializers lock drift): already fixed by cca03e986ef. A build on rust-port (gate build and `cargo test --no-run`) writes no change to `Cargo.lock`.

## Item 4: failure email

`rust/scripts/w29-jobs-copyworker/run.sh` now mounts a gate-only `outgoing_mail.yml` (`test:` → `smtp.fake.test:1025`) into both servers. `fake_smtp.py` runs on the gate's `--internal` network, so nothing leaves the box. `gate1.py` diffs the captured messages, minus Date, Message-ID and MIME boundaries. Result: `submit_failure` sends 1 email, and it is identical in Rails and Rust.

The comparison also found a parity bug. When the student has no email address (`to: nil`), Rails' `EmailWorker` raises `ArgumentError: SMTP To address may not be blank: []`. Mail builds the SMTP envelope for `:test` too, and for `:smtp` after it connects and authenticates. The job then fails, writes a `failed_jobs` row and writes an `EmailWorker` error report from `on_permanent_failure`. Rust skipped the send instead (the no-op added in 9006db82b75). f71ed08187a raises the same error in `otp_mail`, keeps Ruby's message as the job error, and ports the `on_permanent_failure` report. The gate no longer masks EmailWorker reports or `last_error`, and the `submit_failure_no_email` case is back.
- Gate 1: 13/13 identical (`/scratch/wave29/tail-fixes/mailgate4.log`). The pre-fix binary fails only `submit_failure_no_email` (`mailgate2.log`), so the gate catches the old behaviour.
- `cargo test -p canvas-web --lib upload_failure`: 2 passed. Write safety: 0 fallbacks after a write.
- RUST_JOBS_ONLY effect: the 5 `submissions_api_spec` EmailWorker jobs fail again, as Rails' own worker does under the test config (connection to localhost:25 refused). jobs-only-suite has a note in `/scratch/wave29/jobs-only-suite/FROM-tail-fixes.md`.

## Item 2: gradebook-message spec

No Rust difference found, and the failure does not reproduce at current HEAD:
- Rails: 12/12 (3 cold-browser rounds of `:221` and `:236`, both flag states).
- Rust, binary at 9006db82b75: the full file 24/24, then 16/16 cold rounds. Rust at HEAD: 16/16 in 4 cold rounds. Synthetic load on the Rust server overlapped round 1 only.
- The `/courses/:id/gradebook` body is byte-identical between the two servers. Static assets go through no middleware since f2ce804e4b0, as in Rails. Under load, Rust serves the dialog's chunk at p50 0.4 ms (Rails: 61 ms), so a slow asset doesn't explain it.
- The spec clicks the menu item and types into `#body` without waiting for the dialog. The dialog opens after a dynamic `import()`, so the race exists in both modes. The patch stays dropped under the timing-mask rule. If it recurs under parallel load, capture the browser console and network log for the failing example.

## Left

- The Rust job worker writes no `BackgroundJob` error report when a job fails. inst-jobs' error callback writes one for every failure (category is the exception class). The copyworker gate skips those rows and says so. This belongs to the jobs framework (`canvas_jobs::worker`), and it needs `JobError` to carry the Ruby exception class.
- Rust `last_error` has no Ruby backtrace, so the gate compares only its first line.
