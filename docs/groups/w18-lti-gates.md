# w18 lti-gates

Wave 18 worker `lti-gates` (slot 1): the LTI routes real traffic proxied
most through the `lti/gates.rs` macro table.

## What changed

- `a6a2286887f` api: `serve_json_any` parses a non-object JSON body into
  `params[:_json]` (resource links bulk create). Other handlers still
  refuse arrays.
- `9cac855786d` lti: ports, each behind the same `before_action` chain
  (`gates::account_checks` / `gates::course_checks`):
  - `Lti::ResourceLinksController`: index, show, create, bulk_create,
    update, destroy (`resource_links.rs`, rows in
    `canvas_db::lti_gates_rows`). After a save Rails prints the written
    attributes first, then the ones validation read; `saved_order` copies
    that.
  - `Lti::DeploymentsController`: list, show, list_controls
    (`deployments.rs`).
  - `Lti::ContextControlsController`: index, show, update, delete, with
    the `control_edit` history entry (`context_controls.rs`,
    `controls_json.rs`).
  - `Lti::RegistrationsController` reads: list, show,
    show_by_client_id, show_by_utid, install_status, and context_search
    (also a POST with `X-HTTP-Method-Override: GET`, how request specs
    send `get ..., as: :json`) (`registrations.rs`, `context_search.rs`).
    `Lti::Overlay.apply_to` is ported for `icon_url` and the overlaid
    configurations.
  - `SimpleBookmarker` pages (`bookmark.rs`).
  - Removed `lti_apps::account_lti_registrations_list` and
    `lti_rows::lti_registrations_visible`, which `registrations::list`
    replaces.
- `046483320a8` lti_apps: `launch_definitions` no longer asks an Account
  for `participate_as_student` (no Account policy defines it, so the gate
  build panicked); lti_app_api_spec now passes in both modes.
- `c818a9f75e1` `rust/scripts/lti-gates/`: gate 1 (`run.sh
  rl,dep,ccw,reg`, 113 cases, both sides seeded by `setup.rb`).

Gates: gate 1 matched on every case (differences left are random
`lti_guid`s, opaque ids and ids inside control `path` strings); gate 2
in both modes on `spec/controllers/lti/{resource_links,deployments,
context_controls,registrations}_controller_spec.rb` failed the same
examples as Rails alone (1, 1, 5, 26); gate 4 (one patch breaking a field
in each area) dropped gate 1 to 60 of 113; write-safety check clean.

`Fallback(` count: 7,803 at base, 7,878 after. Each ported action now
falls back only for the cases it can't model instead of as a whole.

## Proxied hits on the four controller specs after

| reason | hits |
|---|---|
| lti registrations action (create, update, destroy, validate, bind, install_from_template, update requests) | 147 |
| lti registrations list with inherited registrations | 34 |
| lti context controls or deployments action (controls create, deployments create/destroy) | 31 |
| JSON body that isn't an object (controls bulk create) | 28 |
| lti registrations next action (reset, overlay_history) | 13 |
| lti registrations unbind | 11 |
| (unregistered) POST .../update_requests/:id (method override) | 8 |
| lti registrations history | 7 |
| lti registration owned by Site Admin | 4 |
| lti registration overlay versions | 2 |

Gone: resource links read/write, deployments and controls reads, control
update/delete, registration show/lookups, "list with registrations"
(now only its inherited case), context_search.

## What is left and why

- Registration writes (create, update, destroy, bind/unbind, reset,
  install_from_template, validate, apply update request): each runs a
  service (`Lti::CreateRegistrationService`, `UpdateRegistrationService`,
  `AccountBindingService`) that writes developer keys, tool
  configurations, overlays and history; not started.
- Update request show/latest: the JSON is `as_json`, which adds
  `internal_lti_configuration` from the stored jsonb
  (`Schemas::InternalLtiConfiguration.from_lti_configuration`, not
  ported). Port that, then route the POST method override like
  `context_search`.
- List without `lti_registrations_templates`: Site Admin registrations
  forced on and inherited bindings (cached through `MultiCache`), and
  Site Admin-owned registrations everywhere: fall back.
- Controls create/bulk and deployments create/destroy: they create tools
  through `Lti::ContextControlService` and `new_external_tool`.
- history, overlay_history, overlay versions: serializers not ported.
- A Rails server boots with the special account ids it finds: start
  slot servers after Site Admin exists, or tokens fail (setup.rb's
  tokens hang off whichever Site Admin owns `DeveloperKey.default`).
