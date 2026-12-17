# w29 tool-rake-adapters (slot 13)

Ported the last `canvas` CLI rake tasks that forked `bundle exec ruby`
with Rails gems (cp28 Part 5). None of the 9 tasks starts a Ruby
process now.

## Counts

| | before (cp28) | after |
|---|---|---|
| tasks in setup.rs, columns.rs, quizzes.rs that start Ruby | 9 | 0 |
| `Fallback(` after a write (write-safety/check.py) | 0 | 0 |

- `setup.rs`: `db:generate_security_key`, `db:load_environment`,
  `db:reset_encryption_key_hash` (file lock, ERB subset, SHA-1 of
  `[encryption_key, *previous_encryption_keys]`, settings write plus
  `all_settings` / `rails80:all_settings` invalidation),
  `db:load_notifications`, `db:evaluate_notification_templates`
  (ActiveSupport `titleize` with Canvas acronyms).
- `columns.rs`: `db:{get,set,clear}_ignored_columns` (Consul v1 KV with
  `X-Consul-Token`, existing-column filter, `schema_cache` and
  `rails80:schema_cache` invalidation).
- `quizzes.rs`: `canvas:quizzes:dump_events` (YAML quiz_data and
  snapshots, the 12 Classic Quiz deserializers, ActiveSupport JSON).
- `main.rs`: `db:generate_security_key` goes straight to setup, as
  Rails does not render `ENCRYPTION_KEY` for it.

No Cargo.toml or Cargo.lock change.

## SHAs

- `3dc55111baa` Port 9 setup, columns and quiz rake tasks to Rust.
- This report.

## Gates

`/scratch/wave29/tool-rake-adapters/gate.py`: 22 cases, Rails rake vs
the Rust binary on fresh copies of the slot 13 DB, in a runner on an
`--internal` network with no default route (checked each run). Each
case compares exit code, stdout, a full `public` row diff, a
`pg_dump --schema-only` diff, `config/security.yml`, Redis keys, and a
loopback Consul fake's KV store and request log. Result: 22/22.

Gate 4: one mutant each in setup.rs (`delay_for + 1`), columns.rs (no
existing-column filter) and quizzes.rs (`<` not escaped). The mutant
binary failed cases 8, 9, 14, 15 and 19.

## Rails behavior reproduced on purpose

The quiz dump matches Rails, including these Rails quirks:

- `qq.symbolize_keys` on a HashWithIndifferentAccess question
  deep-converts nested answers to string-keyed hashes, so
  `answer[:id]` and `answer[:blank_id]` are nil. For the HWIA
  quiz_data Canvas stores, multiple answers, fill-in blanks, dropdowns
  and matching dump blank ids (`[]`, `{"": null}`, `"answer_id": ""`).
- Plain symbol-keyed quiz_data fails Rails' `qq["id"]` filter and
  yields no events (case 22).
- More than one snapshot raises `NoMethodError` (`optimizer.run`).
- BigDecimal answers encode as floats (config/initializers/json.rb),
  and `<`, `>`, `&` are escaped as `\u003c` and so on.

## Harness notes

Run 1 found one real gap (`CANVAS_RAILS=8.0` prefixes cache keys with
`rails80:`). Cases 18 to 21 first ran in this session: case 19 seeded
symbol-keyed quiz_data, which Rails skips, so it now seeds HWIA data
like production. That exposed the three quiz gaps above, now fixed.

## Left

Nothing in this area.
