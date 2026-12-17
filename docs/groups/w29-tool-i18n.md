# w29 tool-i18n (slot 15)

Ported every `canvas` CLI i18n task off Ruby. The CLI no longer runs
`bundle`, `ruby` or I18nliner for any `i18n:*` task.

## Counts

| | before (cp28) | after |
|---|---|---|
| i18n tasks that start a Ruby process | 10 | 0 |
| Ruby sources embedded in `rust/crates/cli` for i18n | 2 (`locales.rb`, `PROCESSOR`) | 0 |

Tasks: `i18n:lock`, `i18n:generate_lolz`, `i18n:import`,
`i18n:autoimport`, `i18n:export`, `i18n:i18n_environment`,
`i18n:check_rb`, `i18n:check`, `i18n:extract` and `i18n:generate`.
`i18n:generate_js` was already Rust and was verified again.

## SHAs

- `7cba52af5e1` Port i18n lock, lolz, import and export diff to Rust
  (deleted `cli/src/locales.rb`).
- `41cc0e0b40e` Port i18n check and extract to pure Rust (new
  `cli/src/translations/i18nliner/`: Ruby lexer and call extractor,
  ERB pre-processor, Globby and `.i18nignore`, inflector and key
  inference, embedded gem en locales, and feature flag YAML).
- This report.

## Gates

The Ruby reference is the old `PROCESSOR` and `locales.rb`, run in
`canvas-lms-web` with `--network none` on the same tree.

- Gate 1 (`/scratch/wave29/tool-i18n/gate1_locales.py`): 27/27 byte
  checks. These cover lock, lolz on 30k strings, import, autoimport,
  export all and export diff. The lolz and export checks now run the
  full Rust extraction on a copy of the tree. They no longer use a
  `bundle` stub.
- Gate 2 (`gate2_extract.py`, plus live Ruby runs on the current
  tree): `config/locales/generated/en.yml` from `i18n:extract` and
  `i18n:generate` is byte-identical (1.7 MB). Full `i18n:check_rb`
  matches with 5797 files, 13390 strings, 1 failure and exit 1.
  Its stdout is identical, including the progress-dot positions.
  `ONLY=config/feature_flags`, `ONLY=app/views/courses` and `ONLY=lib`
  match on stdout and exit code. `i18n:i18n_environment` exits 0 with
  no output in both.
- Gate 4: undoing the `:a=>` symbol fix makes gate 2 fail on
  `app/views/eportfolios/_page_section.html.erb`. The mutant was
  reverted, and `git diff` is clean.
- `cargo test -p canvas-cli`: 13/13. Write safety: 0 fallbacks.

The live gate found 4 bugs in the drafted extractor. A unit test
(`ruby_shapes_found_in_canvas_tree`) now covers each one:

- The lexer read `:a=>` as the setter `:a=`.
- Calls in `def` default arguments were skipped.
- Block params such as `|t, s|` leaked out of the block, so later
  `t 'x'` calls looked like local variables.
- In `#{...}`, a `%r{...}` that contained `"` or `` ` `` ended the
  interpolation early.

The extractor also matches I18nliner in two smaller ways. It prints no
progress dot for a file that holds only comments, because Prism
returns nil for it. A word that starts with a digit is no pattern
match.

## Left

- One known difference: the error for
  `rust/scripts/policy/gen-registry.rb:73` reads `invalid signature on
  line 73`. Ruby adds ` (got [#<Object:0x...>])`, where the object
  address changes on every run. The file, line, count and exit code
  match.
- `i18n:check` still runs `i18n:check_js` through yarn and the
  `@instructure/i18nliner-canvas` node binary. That is JS tooling, not
  Rails.
