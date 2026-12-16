# Wave 27 locale (slot 6)

- `ba62e17c786` keeps the selected locale in each API action. Uses the existing
  Rails YAML, I18nliner, date, number, plural and page bundle helpers. Loads
  community.csv overrides. Translates built-in tabs, terms, pronouns,
  standard refusals and stock validations without rewriting arbitrary bodies.
- `bc1eed8db6b` dashboard cards, sidebar, activity and late policies.
- `3b61053c565` account Help defaults, settings, themes and Help dialog.
- `6cd98f7324d` tool labels, module fragments, pacing error and parity harness.
- Literal Fallback( in api/locale.rs 1 → 0. Across 19 edited Rust files
  3 → 2 (the type definition and courses flag error remain outside this task).
- Gate 1 `rust/scripts/rows-locale/run.sh localized` 35/35 HTTP + full DB,
  35 Rust, including signed out and denied, Spanish user/browser, Icelandic
  and English course, French root. Module HTML compared by tags, attributes
  and text, ignoring layout whitespace and comments. Seeded the MCC account
  before snapshots to avoid a random GUID. Three baseline probes all proxied.
- Gate 2 in both modes on 19 check-suite files. Rust 1132/1132, Rails 1131/1132.
  Only Rails failed courses_api_spec.rb[2:1:54:2:6] (quota URL download).
  Initial 1010 before the CSV override, 122 including Help after. The slot
  runs preceded other workers' queue merges. Gate 3 logged 3879 Rust requests,
  no proxies or unregistered requests. Gate 4 forced English dashboard links,
  failing Spanish Discussions, then reverted. Write safety 0. No new crates.
- Scope left unverified includes other locale/action combinations, custom
  validation messages and hard-coded copy in unrelated page templates.
  The gates establish parity for the exercised cases only.

| UTC | Rust lines | Evidence |
| --- | --- | --- |
| 03:21–06:22 Dec 16 | +213 −238 | /scratch/wave27/locale/ |
