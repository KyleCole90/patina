# w22 build-speed: boxed shared futures, gate LTO off

Goal: shorter gate builds for every worker. Research and full
measurements: `/scratch/wave22/build-speed/REPORT.md`.

## What changed (3e17fb3683c)

- `Ctx::build_with_params` (`ctx.rs`), `proxy::forward_parts` and
  `error_pages::invalid_authenticity` return
  `Pin<Box<dyn Future + Send + 'a>>` around the old async body (now a
  private `*_inner`). Callers still `.await` them. Their concrete future
  types reached nearly every handler, so rustc's mono graph walk spent
  ~80% of the cold `canvas_web` build on them. Cost: one heap allocation
  per call.
- `[profile.gate]` gets `lto = "off"`: local ThinLTO dominated
  incremental edits. The binary grows ~5%. Release is unchanged.
- `page/mod.rs:375` already wrapped `invalid_authenticity` in
  `Box::pin`; that is now a redundant second box, left alone.

## Numbers (gate profile, musl, `cargo-slot.sh nice`, busy host)

| Build | Stock (REPORT.md) | With both changes |
|---|---:|---:|
| Cold, fresh target | 46m57s | 19m49s (1,189 s) |
| One-line edit (`browser_support.rs:10`) | 3m23s | 54.7 s |
| Revert of that edit | | 70.3 s |
| Rebase over 16 commits (61 web files) | | 17m35s |

Edit times include slot wait and other workers' load.

## Gates

- `commit-guard.sh` (hook mode) on the patched tree: build, route table
  and introspection tests pass.
- Gate 2, slot 2, external vs rust, on `f2f4670` + patch: auth_spec,
  authorization/application_spec (masked CSRF token),
  login_logout_spec (invalid authenticity token), new_login/sign_in_page
  (no CSRF token), courses/courses_spec, courses/course_index_spec,
  discussions_edit_page_spec. Identical failure sets (23: 22 auth_spec
  and login_logout:105, all failing with Rails alone). 1,469 requests
  served by Rust, 0 proxied, no panics. Repeated on the rebased binary
  (`468a7f59dad` + patch) for all but the discussions file: same 23,
  386 served by Rust.
- Proxied path (`forward_parts`): probes with a JSON-array body, a
  `text/plain` body and a Rack-refused param shape fell back
  (`non-form request body` x2, `param shape Rack refuses`) and answered
  Rails' status and content type on both builds.

## Left

- Cold builds still spend most time in the mono graph walk; the next
  lever is splitting `canvas_web` into crates (REPORT.md, "Splitting
  crates").
