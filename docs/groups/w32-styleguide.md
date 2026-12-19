# w32 styleguide: `css:styleguide` in the Rust cli

Kyle approved this on 12-18. `lint:render_json` is not part of it. Slot 12.

## Result

| Gate | Before | After |
|---|---|---|
| `canvas css:styleguide` vs `bin/dress_code config/styleguide.yml`, same tree | shelled out to Ruby (dress_code + Python Pygments) | **byte-identical** (84,996 bytes, 8 docs, 30 `html` blocks) |
| Synthetic stress corpus (malformed HTML, entities, CDATA, comments, PIs, CRLF, BOM, unicode, hidden dirs, non-scss files, Mustache standalone/inverted/comment/`&` tags) | n/a | byte-identical |
| G4 (Pygments `Operator` class `o` -> `op`) | n/a | caught (122 lines differ); clean binary identical again |
| `GET /styleguide` with the generated file, anon/student/teacher/admin | Rust served Rails' missing-template page; Rails served the styleguide | **identical**: status, headers, and all 1,048 non-blank body lines |
| `GET /styleguide?format=json` | Rust 200 HTML | 500 MissingTemplate like Rails (status and headers match) |
| G4 (route: `#main` class `Sg-only` -> `Sg-onlyX`) | n/a | caught on all 4 roles; clean binary OK on all 4 |
| DB writes per request (pg_stat_user_tables) | n/a | none on either server |

## Commits

- `fa63b28a318` Lock redcarpet and regex for canvas-cli (Cargo.lock only)
- `02a3b988d3a` Port css:styleguide to the Rust cli
  - `crates/redcarpet`: `render_html_with_block_code`, a C-shim hook for a
    Ruby renderer's `block_code(code, language)` override, plus `EXT_SUPERSCRIPT`.
  - `crates/cli/src/styleguide.rs`: dress_code's extractor (same regex), glob,
    Redcarpet options, renderer, and generator. Static files are vendored from
    the MIT-licensed gem.
  - `styleguide/pygments.rs`: the Pygments 2.19.2 `HtmlLexer` state machine,
    `HtmlFormatter._format_lines`, and pygments.rb's `rstrip` of the output.
  - `styleguide/mustache.rs`: the subset of the mustache 1.1.2 parser and
    renderer the template uses, including its standalone-line quirks.
- `5c94efdaf40` Serve the generated /styleguide like Rails
  - `Page::styleguide` and `templates/styleguide.html` (`layouts/styleguide`).
  - `info.rs`: reads `app/views/info/styleguide.html.erb`. Erubi drops the
    `<% css_bundle :common, :styleguide %>` line. Any other ERB is a
    template error. Non-HTML formats (`?format=json` too) get the
    MissingTemplate page.

## Harness

Everything is in `/scratch/wave32/styleguide/`:

- `ruby.sh`: runs the web image with `--network none` and the gem volumes mounted read-only.
- `synth/`: the stress corpus.
- `sgdiff.py`: full-body diff that skips whitespace-only lines.
- `info/`: the generated view, mounted read-only on the slot-12 servers.

The shared `canvas-lms_styleguide` volume was not touched. It is empty, so
every other slot still gets the missing-template page from both servers.

## Left

- Not ported:
  - Pygments' JavaScript and CSS lexers, for `<script>`/`<style>` inside an
    `html` block.
  - `guess_lexer`, for fences with no language.
  - Every other Pygments lexer.

  Canvas uses none of them. If one shows up, the command fails and names the
  block instead of writing different output.
- The body diff skips whitespace-only lines. The shared Rust `_head`
  templates (bare, layout, and so on) already drop Rails' blank lines in
  `<head>`. Everything else on the page matches byte for byte.
- Already broken before this work, in the shared `error_pages` helper (not
  this area): the MissingTemplate page for `?format=json` adds the cookie
  consent script and `Object.assign(ENV, {})`, and indents the error div.
  The old binary on the default servers shows the same 3 lines.
- `config/styleguide.yml` is read with yaml-rust2 (YAML 1.2). Psych's YAML 1.1
  booleans (`no`, `off`) for `dress_code_css`/`_js` would be read differently.
  Canvas sets `true`.
