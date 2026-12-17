# w29 tool-docs (slot 14)

Ported `canvas doc:api` and `canvas doc:openapi` off Ruby. The CLI no
longer runs `bundle`, `ruby`, YARD, SwaggerYard or Action Dispatch for
API docs. `rust/crates/cli/src/docs.rb` is deleted.

## Counts

| | before (cp28) | after |
|---|---|---|
| API doc tasks that start a Ruby process | 2 | 0 |
| Ruby sources embedded in `rust/crates/cli` for docs | 1 (`docs.rb`) | 0 |

`ruby_tool` stays in `cli/src/main.rs` because `spec.rs` still uses it.

## SHAs

- `9db95538051` Lock canvas-docs crate dependencies.
- `bf09c14e2ab` Port doc:api generator to pure Rust canvas-docs crate
  (Gemini worker: `redcarpet` YARD flags, `canvas-docs` routes, YARD,
  Swagger 1.2, HTML and Markdown).
- `6799e2fab57` Lock canvas-docs as a canvas-cli dependency.
- `5cacaddcd01` Leave Psych near-timestamps unquoted in YAML
  (`canvas-core` `parse_time`: a zone such as `-04:0` is not a Psych
  time, so it is emitted plain, and `-040` is one).
- `9fbc6b86746` Port doc:openapi to Rust and drop docs.rb
  (`docs/src/openapi.rs`, `run_doc_api` / `run_doc_openapi`, CLI wiring).
- This report.

## doc:openapi port

`openapi.rs` ports `lib/swagger_yard/open_api_generator.rb`,
`canvas_adapter.rb` and the swagger_yard 1.1.1 parts they reach
(`Specification`, `ApiGroup`, `PathItem`, `Operation`, `Parameter`,
`TypeParser`, `OpenAPI#to_h`). It builds the hash Ruby holds after its
JSON round trip, runs the same fix-up passes and dumps it with
`canvas_core::yaml`. Ruby quirks it reproduces on purpose:

- Every route of an action takes the first route's path and HTTP
  method, because SwaggerYard reads only the first `@path` tag.
- A nested class (including `X = Struct.new`) inside a controller
  takes over the API group, so later actions lose their paths and
  every operation in the group is named after it. Example:
  `ServiceCredentials-api_index` in `UsersController`.
- YARD's own type-list parser (`extract_types_and_name_from_text`) for
  `@argument`, `@returns` and `@model`.
- The json gem's leniency: comments, and raw control characters in
  strings, as in the `ePortfolio` model.

`yard.rs` changes for this (doc:api output unchanged, all gates re-run):
`Struct.new` / `Data.define` constants register as classes, each class
records its definition line, and a comment directly above a `module`
belongs to the module. Before, the license header attached to the
first nested class.

## Gates

References are the Ruby runs of the old `docs.rb` in
`/scratch/wave29/tool-docs/ref/` (`--network none`). Only the HTML
`Generated on ...<br>` footer is normalized.

- `cargo test -p canvas-docs -p redcarpet --profile gate`: 9 + 1 pass,
  including `full_openapi_diff` (byte-identical, 66,384 lines).
- Real `canvas` binary (`/scratch/wave29/tool-docs/e2e.sh`):
  - `doc:api`: 762/762 files, `url_mappings.json` and
    `lib/api_scope_mapper.rb` identical.
  - `OUTPUT_FORMAT=markdown doc:api`: 404/404 files, scope mapper
    identical.
  - `INCLUDE_INTERNAL_API_DOCS=true doc:api`: 778/778 files.
  - `doc:openapi` and `doc:openapi[/tmp/...]`: identical YAML (703
    endpoints, 259 schemas), and the stdout summary is identical.
    The 861 YARD `[warn]` lines are not reproduced.
- Gate 4 (mutation): all 3 mutations make `full_openapi_diff` fail
  (`PER_PAGE` 10 to 11, no `Struct.new` classes, inverted
  path-parameter fill). The suite passes again after the revert.
- `cargo test -p canvas-core`: the YAML tests pass, including the new
  `leaves_near_timestamps_plain`. `tests/ruby_fixtures.rs` has 2
  marshal failures (`float: decoded to Ok(Float(1.5))`). They come from
  marshal Float support that is already on `rust-port`, not from this
  change.

## Left

Nothing for these two tasks. Remaining differences: Ruby's `sort_by`
for the OpenAPI tag list is unstable, and the Rust port sorts stably.
This makes no difference today because no two kept tags share a name
after deduplication.
