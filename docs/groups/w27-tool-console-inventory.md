# Console inventory at f8f61656ae6

No Rust console commands exist. Count one operation per row item below,
independent of lookup spelling. Rails exposes arbitrary Ruby, so there
is no finite count of possible expressions.

| Priority | Operations | Rails entry points |
|---|---|---|
| 1 | account, user, course, login (4) | Account, User, Course and Pseudonym finders, including root-scoped SIS IDs |
| 2 | flag get/set, setting get/set, plugin get/set (6) | FeatureFlag, feature_enabled?, Setting, PluginSetting |
| 3 | jobs list/hold/unhold/run/requeue (5) | Delayed::Job, failed jobs and worker dispatch |
| 4 | shards list/switch, cache clear, reports list/run (5) | Switchman::Shard, Rails.cache, AccountReport |
| 5 | enrollments list/transition, unlock, reset password, grant admin (5) | Enrollment, Pseudonym, Account.site_admin.account_users |
| 6 | keys list/create, tokens list/create, masquerade (5) | DeveloperKey, AccessToken, session masquerading |

## Consumers

- At this revision git grep -i 'rails runner' rust/scripts finds 814
  lines in 723 files, including comments and wrappers. Most pass Ruby
  via stdin or load seed files. courses/w12-reset/http_diff.sh loads
  accounts and files-smalls/http_diff.sh toggles instui_for_import_page.
  These are candidates for explicit commands. Arbitrary fixture
  programs need individual ports.
- spec/fixtures/data_generation/generate_data.rb and
  spec/manual_seeding/large_gradebook_seeds.rb document manual runners.
  The check suite needs Rails for fixture setup. Keep those calls intact.
- AGENTS.md and docker-compose.spring.yml launch an interactive shell.
  docker-compose/dynamodb.override.yml initializes two development stores.
  No production startup or plugin README requires a console replacement
  in the tracked Markdown search.
- doc/app_and_jobs_gem_groups.md inspects Ruby dependencies,
  doc/using_guard_rail_in_development.md probes read-only access,
  doc/lti/02_tool_installation.md creates a ToolConsumerProfile and
  doc/lti/11_testing.md discusses console logging. These are separate
  development workflows outside the 30 operator operations above.
