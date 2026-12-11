# Wave 22: lti-launch (slot 3)

Area: `routes/lti/launches.rs` and `launches/*`, `authorize.rs`,
`deep_linking_response.rs`, `return_pages.rs`, `public_jwk.rs`,
`external_content.rs`, `resource_links.rs`.

## Commits

1. `8340809470c` — lti: port lti 1.3 launch paths and launch errors
   (all code, the `rust/scripts/lti-launch/` gate scripts, and 12 jwk
   cases in `rust/scripts/lti-tail2/jwk_diff.py`).

## Counts

- Proxied reasons in the cp21 check suite for the area: 0 -> 0.
- Unregistered routes in the area: 0 -> 0.
- `Fallback(` sites in the area paths: 193 -> 155.

| file | before | after |
|---|---|---|
| `authorize.rs` | 18 | 12 |
| `deep_linking_response.rs` | 8 | 6 |
| `external_content.rs` | 14 | 9 |
| `launches.rs` | 60 | 54 |
| `launches/deep_linking.rs` | 17 | 12 |
| `launches/eula.rs` | 14 | 12 |
| `launches/jwt_token.rs` | 4 | 4 |
| `launches/report_review.rs` | 18 | 13 |
| `launches/resource_link.rs` | 12 | 7 |
| `launches/variables.rs` | 2 | 5 |
| `public_jwk.rs` | 8 | 5 |
| `resource_links.rs` | 11 | 11 |
| `return_pages.rs` | 7 | 5 |

## What changed

- LTI 1.3 launches from course `external_tools#show` (HTML), account and
  user `external_tools#show`, `retrieve`, and module items: the
  `Vars13` variable expander (`launches/variables.rs`), one
  `eula::login_key` for the developer key / OIDC login URL / `iss`, one
  `deep_linking::target_link_uri`, and ToolFinder's context-control
  filter under `lti_registrations_next` (hidden tools redirect as in Rails).
- 1.1 launches: `URI.parse` strictness (`crypto::uri_parses`); an invalid
  launch URL now gives Rails' flash error + redirect to the context
  (`lti_launch`'s rescue) on course/account show, `retrieve`, and
  `resource_selection`. `users#external_tool` has no rescue, so it proxies
  before the `lti_context_id` write.
- `find_tool`'s `verified_user_check` (`require_confirmed_email`):
  flash warning + `redirect_back_or_to` on course/account show and
  `resource_selection` (not for `editor_button`).
- `tool_not_found` and the launch-error redirects keep Rails'
  `cache_buster` headers (`no-store`, `Pragma: no-cache`).
- Quizzes 2 launch fallbacks removed (the 1.1 path covers them).
- `authorize`: missing course/account/developer key → 404;
  `client_id.to_i`; a missing `redirect_uri` is Rails' `NoMethodError`
  500 with the context's meta; the borderless pages carry the context's
  `INST.editorButtons` and no `cache_buster` (an /api/ request).
- `public_jwk`: non-hash `developer_key` / `public_jwk` are Rails' 500s;
  AGS/JWK 422 bodies escape `<>&` like `render json:` (`ags_writes.rs`).
- `resource_links` bulk: non-list `_json` is Rails' `NoMethodError` 500.
- `external_content` cancel/success: non-HTML formats are Rails' 406
  (`page::handles_any_format`); context lookups use `api::find`.
- `deep_linking_response`: contexts resolve through `api::find`
  (SIS ids, `self`, `site_admin`) with Rails' 404s.
- `return_pages`: `mock_lti` outside test mode → `RoutingError`.

## Gates

- Gate 1 (`rust/scripts/lti-launch/run.sh SET`, slot 3): show13, item13,
  acct13, content, authorize, misc, inv, unv (`SEED_EXTRA=unverified.rb`);
  `lti-tools/run.sh b2b seed_b2b.rb` 42/42; `lti-tail2/common.sh jwk nrps`.
  Every case SAME except noise the scripts don't mask (proxied error
  reports' `HTTP_X_FORWARDED_FOR`, progression timestamps; the jwk
  script's per-side key ids and `Mime::Type#hash`).
- Gate 2 (both modes, slot 3): asset_processor 2, context_modules_external_tools 4,
  assignments_external_tool 10, context_modules_menu_tools 23, lti_app_api 22,
  gradebook_post_grades_enhanced_modal 9, context_modules_student 93: 0 failures.
- Gate 4: `Person.name.full` → sortable name (variables.rs); `show13` on the mutant: 15 of 29 identical (all expanded launches differ).

## What is left

All 155 remaining sites are pre-write proxies; none was hit in the cp21
check suite. Grouped by cause:

- Rails raises after writes, so only Rails can answer: "missing tool
  launch url" (4, `RuntimeError` after `prepare_tool_launch`), "lti 1.3
  html launch" (4, `InvalidMessageTypeForPlacementError` after
  `CanvasErrors.capture`), "user external tool with an invalid launch url"
  (Rails' 500 page carries the action's `js_env`).
- Unported launch shapes: content-item (1.1 `ContentItemSelection*`, 4),
  `resource_selection` / `show` / `retrieve` complex params
  (`selection`, `parent_frame_context`, `resource_link_lookup_*`,
  `launch_token`, 1.1 tools on other placements; 7), sessionless
  launches (5), `assignments#show` external tool edges (8), quiz_lti and
  line-item-creating 1.3 launches, EULA and report-review edges (19).
- Malformed stored data Rails raises on (non-hash custom fields, YAML
  scopes, bad JSON in link settings, non-string values; ~20).
- `authorize`: hints without verifier/context, cached launch shape,
  `parent_frame_context` edges (12).
- `external_content#success` signed messages / return types (9),
  `deep_linking_response` assignment/module creation (6),
  `resource_links` destroy with line items and lookups (11),
  `mock_lti` UI decode errors (5), `jwt_token` (4).

Outside the area: `ags_writes.rs` (lti-tools) 422 bodies now escape
`<>&`; `page/context.rs` gained `into_editor_buttons`; `reg_services.rs`
(lti-reg) exposes `supported_message_type`.
