# W32 yaml-emitter

Wave 32, slot 1. The area: YAML that Rust writes and Rails reads back
(`versions.yaml`, `stream_items.data`, serialized settings, error-report
data) must match Psych 5.3.1 / libyaml 0.2.2 byte for byte.

Commit: 0c16aeaac8b (emitter, fuzz harness, callers, replay mask).

## Results

| Gate | Before | After |
|---|---|---|
| Fuzz corpus, Psych vs `canvas_core::yaml` (48,644 cases: 487 named shapes + seeds 2-12) | 18 of the first 433 cases differed | 0 diffs |
| G4 fuzz: BOM printable again | - | 196 diffs |
| G4 fuzz: invalid-octal quoting rule removed | - | 1,915 diffs |
| Round trip: Rails loads every YAML row in the replay DBs and Psych writes it back unchanged (1,387 rows: w31a 608, w30 602, shard 177; 103 of them Rust-written, not in the seed) | - | Rust side: 0 errors that Rails' own rows don't have (see below) |
| audit-a `disc_writes` `cde-announcement` | "random" stream-item diff (w32 notifications) | 20/20 runs identical, with the uuid mask checking quoting |
| w31a replays (disc_writes, notif, inbox, modules) | - | 889/890 (inbox `cc-context-recip`: participant-order flake, 4 DIFF then 8 OK on the same binary) |
| w30 replays (assignments, rubrics, teacher, discussion, notifications, outcomes, share) | - | 462/462 |
| shard-lti-content harness, quote-stripping normalizer removed | devkeys 0, lti11 0, lti13 1, content 11 | devkeys 0, lti11 0, lti13 1, content 11 (same diff set) |
| G4 replay/shard: quote every uuid-shaped string | - | cde 23/23 -> 14/23 (cde-announcement among them); shard lti11 0 -> 2, lti13 1 -> 3 |
| write-safety check.py | - | 0 fallbacks after a write |

## What changed (0c16aeaac8b)

- `canvas_core::yaml` already was the one shared emitter. Its scalar layer
  was an approximation of libyaml. It is now a port of libyaml 0.2.2's
  `analyze_scalar`, `select_scalar_style` and the plain, single-quoted,
  double-quoted and literal writers, including their emitter state
  (`indent`, `whitespace`, `indention`, `column`). That fixed:
  - U+FEFF is not printable: it is escaped `"\uFEFF"`.
  - NEL, LS and PS are line breaks: keys that hold one are explicit (`? `),
    and LS/PS in a single-quoted scalar break the line the way libyaml does.
  - A symbol that needs quotes gets libyaml's `!` tag (`! ':a b'`), because
    Psych passes `quoted_implicit = false` for symbols.
  - `Time` and `DateTime` values fold at a space past column 80 like any
    other plain scalar.
- Psych's "would this load as a non-String" check (`ScalarScanner#tokenize`):
  - Ruby's `Time.utc` takes day 31 in any month, `24:00:00` and second 60,
    and rolls them over. So `'2023-02-30 01:02:03'` is quoted, and the
    decoder now loads it as 2023-03-02 01:02:03, like Ruby.
  - Time offsets up to `+23:59` and minute fields up to 99 are accepted
    (`+12:60` is +13:00). `+24:00` is not.
  - An integer-shaped string too large for i64 is a bignum in Ruby, so it
    is quoted.
- `Float#to_s`: fixed notation up to 16 integer digits when there is a
  fraction and 15 when there is not (`1.0e+15`, `1640022349180171.2`).
  A tie between two shortest digit strings rounds to even, as Ruby does.
- Callers that built YAML by hand with dynamic strings now call the
  emitter:
  - The report worker's `locale: no` is now `locale: 'no'`.
  - Incoming mail error-report data: `:ref:` is a random uuid that needs
    Psych's quoting. `:to:` is `message.to.to_s`, a string, not a flow
    sequence. The empty-data row is `--- {}`.
  - The YouTube fixup version yaml no longer embeds a JSON string.
  - The stream-item writer's private `yaml_quote_str` (a hand-written
    escaper) is gone.
  Other hand-built YAML writes only integer ids or constant text.
- `encode_ruby_unwrapped` (for `line_width: -1`) is now public, so the
  fuzz test can exercise it.

## Harness

- `rust/scripts/yaml-fuzz/gen.rb SEED COUNT named.json` runs in the
  `canvas-lms-web` image with `--network none`. It writes JSON lines, one
  per case: a random Ruby value (strings shaped like numbers, octals, uuids,
  dates, times, sexagesimals, `yes/no/on/off`, multiline, control and
  non-BMP characters, symbols, nested hashes/arrays/HWIA, objects,
  `TimeWithZone`, `Date`, `DateTime`, `BigDecimal`, binary strings, shared
  objects with anchors), its tagged JSON form, and `Psych.dump`, with
  `line_width: -1` for every tenth case.
- `crates/core/tests/yaml_psych_fuzz.rs` rebuilds each value as a
  `RubyValue` and compares bytes. The committed fixture
  (`psych_fuzz_named.jsonl`, 487 cases) runs on every `cargo test`. To run
  more corpora, set `YAML_FUZZ_CORPUS=a.jsonl,b.jsonl`.
- `rust/scripts/yaml-fuzz/roundtrip.rb` runs under `rails runner`. It takes
  the YAML values a replay left behind (`probe.py` with `YAML_DUMP=file`),
  loads each one, and checks that `YAML.dump` gives back the same bytes.
- The `probe.py` mask now replaces a random uuid only where its YAML quoting
  is Psych's for that uuid. A wrongly quoted or unquoted uuid now diffs,
  where it used to be masked away or flake.
- The shard-lti-content harness got the same change, in
  /scratch/wave32/lti-content-tail/two_server_w31.py (backup next to it) and
  in this worker's copy, /scratch/wave32/yaml-emitter/shard. The
  `'?...'?` normalizer that stripped quotes is gone. A uuid is masked only
  when it carries Psych's quoting.

Why masking and not an exact match: each server makes its own random
`lti_id`/`lti_context_id`, and Psych quotes about 1.6% of v4 uuids (those
matching `\A0[0-7]*[89]`). Different ids can therefore legitimately be
quoted differently. The fuzz corpus proves that the same value gives the
same bytes. The masks prove that each side quoted its own uuid the way
Psych would.

Round-trip details: on both sides, the only redump differences are the
seeded `rubric_assessments.data` `comments_html: !str` rows (an
`ActiveSupport::SafeBuffer` loads as a plain String). The only load errors
are `delayed_jobs.handler` rows whose `!ruby/ActiveRecord` record isn't in
the checking DB. The counts per table are identical for Rails and Rust.

## Left

- The decoder still returns a bignum-shaped plain scalar as a `Str`
  (`Value` has no bignum). The emitter's quoting is right; only reading such
  a value differs from Ruby.
- The YouTube fixup's version yaml holds only `id` and `body`, while Rails'
  simply_versioned writes every attribute. That is a content gap in the job
  port, not in the emitter.
- `web-core/src/page/shell.rs` uses yaml_rust2's emitter for an in-memory
  re-parse only. It never reaches the DB.
