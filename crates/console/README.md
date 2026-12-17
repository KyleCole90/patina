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
a pseudonym ID and returns [account, login, provider].

## Shards

Prefix an ID command with `on SHARD_ID`. Supply local IDs for that
command only. Output uses IDs as stored on the selected shard. Other
servers use the Switchman registry and `CANVAS_DATABASE_URL_<server>`.
When a shard shares a database through a separate schema, `on SHARD_ID`
pins `search_path` to that schema (without `public`) so callbacks and
queries stay isolated from same-numbered rows on the default shard.

## Settings and caches

- Settings accept a JSON string or null. Send SIGHUP to Canvas processes
  after changing them. Plugin reads show stored YAML as JSON and the
  disabled bit. Use `plugin set sessions {"session_timeout":"45"}` to
  update settings through the web registry and validators. Pass secret
  fields by their plain names through piped input. The console encrypts
  them with ENCRYPTION_KEY. Enabling or disabling preserves settings.
- `cache clear settings` removes only the all_settings key. The other
  targets are rails, multi, local, redis and all. **Redis and all flush
  the entire Canvas Redis database**, including non-cache data. Verify
  the selected database before use. Configured cache stores use the
  environment's YAML and dynamic settings. A namespaced store deletes
  matching keys only (except `multi` and `ha_store`, which flush the DB to
  match Switchman). Null and process-local stores have no persistent
  entries. TLS Redis URLs (`rediss://`) and Consul-event (`consul_event` /
  `consul_datacenters`) delivery are supported using `config/consul.yml`.
- Flags use Rails model semantics. Set on or off for any applicable
  context, allowed or allowed_on for accounts. A set returns its state.

## Jobs and reports

- Jobs list shows up to 100 due rows, newest ID first, with ID, tag,
  attempts and lock owner. Failed jobs show ID, tag and attempts. Hold
  and unhold return the affected count. Requeue accepts a failed-job ID.
  List, failed and run take an optional queue name and default to all.
  Run requires ENCRYPTION_KEY. It returns the count dispatched, including
  attempts that fail. Unregistered Rails handlers stay queued.
- Reports list up to 100 nondeleted reports of a type, newest first.
  `report run 1 17 public_courses_csv [JSON_PARAMS]` writes the file, sends
  the `Report Generated` (or `Report Generation Failed`) notification unless
  `skip_message` is set, and returns the completed report ID. Use the report
  names from AccountReports. Reports infer locale from the user/account,
  support non-default JSON options and `CSVWithI18n` formatting, include
  external New Quizzes outcomes when provisioned, and support multi-file
  SIS/provisioning ZIPs. Use `report enqueue` for asynchronous work.

## Access

- Enrollment changes take both course and enrollment IDs. Unlock
  unsuspends a suspended login, rotates its perishable token, writes
  the configured audit record and clears both Redis login counters.
  Deleted logins stay deleted. For password resets, pipe one line from
  a secret source to `canvas-console -c 'password reset 17'`.
- Developer key creation returns the ID with the account binding off.
  Token creation takes a key ID or default, user ID, and optional JSON
  array of scopes. It checks key usability and required scopes, then
  applies key, public client and site admin expiration rules. Global
  keys use the user's first active login. Masquerade takes the target
  user before the acting user and checks permission. Token issuance
  needs the server's ENCRYPTION_KEY. Protect stdout, which contains the
  new token. Key and token lists omit secrets.
