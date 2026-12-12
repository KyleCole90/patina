# Wave 22: lti-tools (slot 4)

Area: `routes/lti*` outside lti-reg's and lti-launch's files (`ags_*`,
`grade_passback*`, `asset_processor*`, `names_and_roles`, `advantage`,
`notice_handlers`, `external_tools`, `account_external_tools`, `tools_ctx`,
`lti_api`, `lti_apps`, `service_gates`, `gates`, `domain_duplicates`, ...)
and `routes/dev_keys*`. Base `e132e0b48a8`.

## Commits (all via commit-paths.sh)

1. `8df171f6922` time_parse: `zone_iso8601` (`Time.zone.iso8601`: Date._iso8601 extended and basic forms, range checks, rollover, zones; zoneless is local). Shared.
2. `652b4131950` assignments: `destroy_unlinked` (`AbstractAssignment#destroy` without a web `Call`); `destroy_assignment_saves` now delegates to it. Shared; linked cases fall back before any write.
3. `f154ff57b37` lti `ims_services.rs` (lti-reg's file): a raise on an LTI service route now writes Rails' ErrorReport (domain root account, `o=;n=;` meta). Before, it answered 500 with no report.
4. `fb9f75d8dd7` dev_keys: workflow events (`NoTransitionAllowed`, `update_attribute`), default key and binding `RuntimeError`s, scope removal soft-deletes tokens (`invalidate_access_tokens!`), permit/String casts for other param types, binding `deleted`/unknown states.
5. `9cdfb7d7fbf` `Lti::AssetProcessorTiiMigrationsApiController` index/create/migrate_all ported (progresses, worker jobs on `tii_migration_account_*` strands).
6. `292b397edf8` AGS scores/line items/results, asset reports, EULA, notice handlers, domain duplicates: Rails' TypeError/NoMethodError 500s, iso8601 timestamps and String casts for non-string params; first line item destroy runs `assignment.destroy!`; `dk` meta and no `@context` meta in service reports. Gate scripts in `rust/scripts/w22-lti-tools/`.

## Counts

- `Fallback(` in area paths: 238 -> 223 (-15). Two new ones are deliberate: a paged AGS index whose page holds extensions that aren't a hash (Rails' 500 carries the page's Link header). `destroy_unlinked` (assignments) has 4 for linked cases, replacing the one AGS destroy fallback.
- Proxied: 0 -> 0 (gate 2 Rust run: 253 requests, all `served="rust"`).

## Gates

- Gate 1: 113/113 (devkeys 34, tii 13, tii_off 2, domain 9, asset/EULA/PNS 31, AGS 24), HTTP + full DB diff incl. ErrorReports, refused and logged-out cases. The Mime::Type `hash` (per Ruby process) and fixture ids under 100 are masked in `tail_diff.py`/`ags_diff.py`.
- Gate 2: 60/60 both modes: `spec/apis/v1/developer_keys_spec.rb` 13, `spec/selenium/admin/account_admin_developer_keys_spec.rb` 24, `spec/selenium/lti/ims/asset_processor_spec.rb` 2, `spec/apis/lti/ims/{authorization,tool_consumer_profile,tool_proxy}_api_spec.rb` 12/7/2.
- Gate 4: `account_id + 1` in the TII index; the mutant failed `tii index admin` (12/13).

## Left, and why

- AGS line item update that saves its assignment, and create on a resource link: each needs a full `Assignment#save` (submissions, scores, versions); no shared helper yet. Owner: lti-tools with assignments.
- `create_tool_with_verification` non-string/long params, external tool XML/URL config, LTI 1.3 tool create/update: `set_tool_attributes` and config fetching are unported.
- Remaining sites are mostly invariants (row vanished after a read) or rare edges: NUL bytes, ICU tables, Nokogiri recovery in grade passback, AR `NotNullViolation`/`ValueTooLong` messages.
- Slot 4's test DB: an aborted harness step left some fixture tables with high ids (sequences reset to each table's max); harmless, noted for the next slot user.
