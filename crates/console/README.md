# Canvas operator console

Build with `cargo build --locked -p canvas-console` from the Rust
workspace. Run the binary in the Canvas web container, from the Rails
root or with `CANVAS_ROOT` set to that directory. Use the same
`DATABASE_URL` or Canvas database variables as canvas-server. Set
`RAILS_ENV`, `CANVAS_REDIS_HOST`, `CANVAS_REDIS_PORT` and for tests
`PARALLEL_INDEX` to match the target environment.

This is a privileged database console. Give it only to operators with
Rails console access. The database credentials determine its authority.
There is no server, user login, Ruby evaluation, command history, or
automatic routing from rails console or rails runner.

Run `canvas-console` for the REPL, `canvas-console --help` for syntax,
or `canvas-console -c 'jobs list'` for a single operation. Piped commands
run one per line and stop on the first error. Each successful command
prints one JSON value. Earlier writes remain committed on error.

## Examples

```text
user 17
user login 1 student@example.edu
course sis 1 BIO101
on 2 account 19
setting get example
setting set example "two  words"
flag get Course 12 feature_name
jobs hold 45
jobs unhold 45
```

Lookups return [id, name, state] or null. A SIS or login lookup requires
the root account ID. Ambiguous identifiers fail. The login command takes
a pseudonym ID and returns [account, login, provider]. The on command
selects a shard for one lookup and returns default-relative IDs. It does
not change where later writes go.

- Settings take a JSON string or null. Send SIGHUP to Canvas processes
  after changing them. Cache clearing targets the all_settings Redis key.
  Plugin reads show stored YAML as JSON and the disabled bit. Enabling
  and disabling preserve existing encrypted settings. Avoid logging
  output from reads of confidential settings.
- Flags use Rails model semantics. Set on or off for any applicable
  context, allowed or allowed_on for accounts. A set returns its state.
- Jobs list shows up to 100 due canvas_queue rows, newest ID first,
  with ID, tag, attempts and lock owner. Failed jobs show ID, tag and
  attempts. Hold and unhold return the affected count. Requeue accepts
  a failed-job ID. Run drains the Rust queue and returns a count.
- Reports list up to 100 nondeleted reports of a type, newest first.
  Running one schedules AccountReport work and returns the report ID.
  The report worker must support that report. Enrollment changes take
  both course and enrollment IDs.
- Unlock clears failed login attempts in Redis. A suspended login stays
  suspended. For a password reset, pipe one line from a secret source to
  `canvas-console -c 'password reset 17'`. An interactive terminal is
  refused to keep passwords out of command arguments and terminal echo.
- Developer key creation returns the ID with the account binding off.
  Token creation requires the server's ENCRYPTION_KEY and an enabled,
  auto-expiring account API key without required scopes. The command
  prints the new one-hour token once. Protect stdout. Masquerade takes
  the target user first and the acting user last, checks their permission
  relationship, and records the real user. Key and token lists omit secrets.
