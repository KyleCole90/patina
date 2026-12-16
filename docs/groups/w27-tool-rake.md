# Wave 27 Canvas tasks

The [inventory](w27-tool-rake-inventory.md) found 86 Canvas tasks at
f8f61656ae6. Excluding 13 JS-only or migration and test database tasks
leaves 73. The CLI now handles 73 names, up from 70 in 3838ffe0457. This counts
aliases, adapters and commands with limited modes. It measures dispatch
coverage. The fixture results below define the tested behavior.
The CLI has zero `Fallback(` sites before and after.

Use [canvas TASK](../../crates/cli/README.md) explicitly. No harness,
runner, deployment or web-server path changed. The CLI uses PostgreSQL,
canvas-console for setting writes and canvas-migrate for installation.
Some commands require Yarn or Bundler. In particular, the Ruby adapters
use the project's YARD, route DSL, Action View, I18nliner, serializers,
Prism, DressCode and RSpec libraries. They do not boot the Canvas Rails
application. Specs can load it themselves. The i18n processor still
comes from the project rake file.

| Commits | Scope |
| --- | --- |
| caa209d0d61, c61fcc2751c | Inventory, callers, runner scripts and generated selectors |
| 2df724bed7d, 436e786701f, 98fee74555d | Workspace lock entries |
| f59a365688a | CLI, locale bundles, GraphQL schema and maintenance |
| ac0ea94f8d3 | Asset builds, brands, docs, specs, imports, CDN and LTI audit |
| dbdeb0b1b19 | Ruby extraction, setup, notifications, ignored columns, partition and quiz operations |
| 6d90cc8d26c | English export and statistics reporting |
| 19a6d7ceb5e, a638a216fb1 | Shared admin provisioning and two failure paths |

## Comparisons

Each side ran on separate fresh PostgreSQL clones from slot 11, with
matching prerequisites for each case. Compared gate_db public table
rows, schema-only dumps, exit status, stdout and relevant generated
files or captured requests. Normalized generated timestamps, UUIDs and
derived LTI identifiers, dump restriction tokens, PIDs and elapsed times.
Stderr was diagnostic. Mutated builds changed the observed results.
Six CLI unit tests cover individual transformations. No web changes
required a Selenium run.

* JS extraction covered 9,132 files and 19,842 strings. All 48 locale
  bundles matched byte for byte. Full Ruby extraction counted 13,533
  strings in 4,442 files in the private checkout. File generation
  also used a single-model filter and precompiled JS. Checked import,
  autoimport, locks, LOLZ and export against a previous YAML file.
  Export leaves publishing and branch changes to the operator.
* GraphQL schema and Apollo types matched using the Rust introspection
  snapshot. Refresh that input when the API changes. Compared 900 HTML
  documentation files and OpenAPI output (703 endpoints, 259 schemas).
* Checked three brand configurations, inheritance, expiry and single
  generation. Asset orchestration used one worker and recorded Yarn
  calls for the separate JS build. Used local service doubles for S3
  (four PUTs), Consul, Vault and Sentry. Production provider credentials,
  instance roles and every MIME type remain untested. Ignored columns
  use PostgreSQL column discovery for model-backed tables.
* LTI CSV included quoted names and a missing binding. Lint reported
  the same eight findings. Used a single SPEC example for selectors.
  Several installed RSpec tasks already fail on spec_opts= or missing
  CodeStatistics, and the server script is absent. Matching a failure
  status here says nothing about the full suite.
* Used expanded test security settings because the reference rejected
  aliases. Checked key validation, accounts, notifications (93 types),
  reports, the installer, noninteractive account naming, anonymized
  reporting and opt-out. The first anonymized Rails run could have sent
  synthetic test counts and a generated installation UUID to Instructure.
  Delivery is unknown. Repeated the comparison with a loopback collector.
  The opt-out case sent nothing. Identified reporting remains untested.
* Compared monthly partition DDL and zero or one quiz snapshot. Multiple
  snapshots need separate validation of optimizer behavior. On PostgreSQL
  **db:nuke can delete data before failing**. The reference soft-deletes
  attachments before a database configuration error. Checked one
  attachment and the failure status on disposable clones only. SQLite
  reset, cross-shard callbacks and external events remain unverified.

## Final three tasks

The follow-up ran on slot 11 clones in a private PostgreSQL container.
The Rails reference shared its network namespace. Before every Rails
run the driver verified Docker network mode `none`, only the loopback
interface and an empty IPv4 route table. No statistics or reporting
comparisons ran in this follow-up.

All 11 cases matched on exit, stdout, public table rows and schema.
Compared the exception class and message or warning separately from
Ruby backtraces. For credentials, verified scrypt against the supplied
password and salt on both sides. Compared generated token lengths and
preserved fields, including the existing single-access token. Normalized
generated timestamps and random identifiers. Kept numeric IDs in the
diff, which caught a duplicate association insert consuming a sequence
value. The corrected run passed. A mutated CLI changed nine results.
Cargo check passed for canvas-cli and canvas-migrate. No web code changed.

* `db:configure_admin` uses the installer for new users, active email
  channels, priority notification policies and both AccountAdmin roles.
  It looks up normalized site admin logins before default account logins,
  applies Canvas password policy and rotates the password, salt,
  persistence and perishable tokens. Checked new and repeat runs,
  registration of a pre-registered default account user, a missing
  default role with no email channel, a rejected short password on an
  existing login and omitted credentials. Compared association and
  delayed job rows. The test environment warns and exits 0 on a rejected
  password. New credentials are validated before writing so the CLI
  never leaves a temporary password behind. Partial writes on invalid
  new credentials, production callbacks, external caches and interactive
  admin prompts were outside these comparisons.
* `db:create_user` displays the shard menu. A selection reaches
  `Canvas::DisableActivateBang` and raises NotImplementedError. Checked
  valid selection, invalid then valid selection, and EOF (EOFError).
  All exit 1 before collecting user details or writing rows.
* `canvas:quizzes:generate_events_from_snapshots` prints the count
  and exits 1 with NameError for undefined `events`. Rails rolls back
  its transaction. The CLI only counts matching snapshots. Checked an
  omitted quiz ID and a quiz with one snapshot, with no persisted writes.
  The CLI does not reproduce transient inserts or sequence advances.
