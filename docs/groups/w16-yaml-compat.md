# w16 yaml-compat

Slot 3, 2026-12-03. Log: /scratch/wave16-leftovers/yaml-compat/LOG.md.

**YAML-named `Fallback(` reasons: 294 before (`3a30ea8dc64`), 133 after (`4ada34df669`). `Fallback(` lines in the 96 files
touched: 2,966 before, 2,763 after** (these files also carry other workers' commits from the same window).

## What changed
- `09cc6588cfa` shared: `canvas_core::yaml` checked against Canvas's own `YAML.load`.
  - `fixtures/psych_diff.rb` runs each input through Psych with `~safe_yaml.rb`'s permitted classes and records
    the value, the re-dump, the ActiveSupport JSON, or the exception. 429 cases: 201 distinct rows from every slot
    DB (versions, stream items, course/account/tool settings, preferences, quiz data, prerequisites), plus edge
    cases and the old fixture files. `decodes_and_fails_like_canvas_psych` holds Rust to all of it.
  - Fixes it found: base-60 numbers (`1:30` is 5400), repeated keys and `<<` merge keys, nil keys (`! ''`),
    anchored sequences at the key's indent, first document only, comments after `---`, `!ruby/sym`,
    `!ruby/string`, `!!seq`, `!!map`, `!ruby/hash:Hash`, `WeakParameters`, `Set`, and Psych's quoting of
    `"a\n\n"`. A class `SafeYAML` refuses is `Error::Disallowed` (`Psych::DisallowedClass`).
  - `Value::as_json` (`yaml_json.rs`): Rails' JSON for a loaded value. canvas-core now depends on `serde_json`.
  - `api::raised::yaml`, `yaml_err`, `yaml_json`: one way to load a column. `after_write` reports Psych's class.
- `46fdc01daf5` modules: the four `modules_rows` parsers return `StoredYamlError`; 45 sites map it through
  `raised::stored_yaml`. Only an unmodeled shape keeps its own reason.
- `c7b60af7988` web: 110 `yaml::decode(..).map_err(|_| Fallback(..))` sites use `raised::yaml` (codemod:
  `/scratch/wave16-leftovers/yaml-compat/tools/codemod_decode.py`).
- `4ada34df669` web: 10 local `yaml_to_json` copies (accounts settings and web update, sis jobs, help links, rubrics
  API and views, gradebook rubrics, grade summary rubrics, sections, sis import pages) are `raised::yaml_json`.
  They used to fall back on non-string keys, dates, times and `BigDecimal`; Rust now serves those.

## Why decode errors still go to Rails
Gate 1 tried answering Rails' 500 from Rust for a refused class. Rust's after-write 500 is a bare body; Rails
renders its HTML error page or JSON with `error_report_id`, and its message adds "caused by uninitialized
constant Foo". Before a write, proxying is exact, so every YAML error now goes to Rails under one reason. The
corpus shows Rails-written rows never take that path.

## Gates
- Gate 1 (`rust/scripts/yaml-compat/run.sh`, slot 3, HTTP + full DB rows, teacher, student, outsider,
  logged out):
  - modules, clean seed: 22/26. The 4 diffs predate this work: modules page whitespace, XHR
    `cache-control: no-store`, progression `created_at`.
  - modules, refused class and `!!int` planted in the module and progression columns: 22/26 each. Every bad-YAML
    request goes to Rails and matches, `error_reports` included (the proxy's `HTTP_X_FORWARDED_FOR` masked).
    Left: `item_redirect` for a student answers 302 in Rust where Rails 500s (Rust never reads the module YAML
    there). The proxied modules page writes a folder and a participation count before falling back (old
    ordering; `check.py` doesn't see it).
  - converters (raw account settings with a Date, a nil key, a BigDecimal and a Time; a Denver
    `TimeWithZone` in `timetable_data`): 8/8. Account settings went to Rails before and Rust serves them now.
    Rails renders the timetable's `TimeWithZone` in UTC where `as_json` keeps its zone, so `yaml_json` hands
    any `TimeWithZone` to Rails and the calendar converter stays as it was.
- Gate 2 (both modes, check-suite ids):
  - modules (14 files, `scripts/modules/gate2_check_suite.sh`): all pass in rust mode;
    `rules_api_spec` fails 1 in external mode only.
  - decode codemod: accounts_api 194, users_api 274, user_profiles_api 12, sis_imports_api 45, dashboard 36.
    One rust-mode failure (`users_api_spec.rb:1565`, bookmarked pagination) passed 2 of 2 reruns.
  - converters: accounts_api 194, sis_imports_api 45, rubrics_api 66, sections_api 79,
    account_admin_settings 28, assignments_rubrics 33, student grades 12, help_dialog 12, rubrics_teacher 19;
    all pass in both modes.
- Gate 4 (`/scratch/cargo/yaml-compat-neg`, decode errors become empty requirements): refused-class seed
  drops from 22/26 to 12/26; Rust serves 500s for 14 module requests Rails answers itself.
- `write-safety/check.py`: 0 before each commit.

## Left, and why
- 133 YAML-named reasons. Most are shapes a handler doesn't model (version YAML fields, quiz submission versions,
  grading standard shapes, `LLM config YAML` read with `yaml_rust2`, eportfolio and pacing converters on
  `yaml_rust2`). Each needs that action's Rails behavior for the shape, not the decoder.
- Serializer sites (`canvas_serializers`) map module YAML errors to `Unported` and can't use `raised`.
- `Error::Syntax` doesn't prove Psych raises: libyaml folds some deeper `- ` lines into a plain scalar, which
  this parser rejects. So no YAML error is answered in Rust.
