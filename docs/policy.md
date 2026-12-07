# crate policy: Canvas permissions as data

`canvas-policy` answers `obj.grants_right?(user, right)` the way Rails does, without a session. It has two layers. The base layer is the RoleOverride permission registry and the role override resolver. The model layer is one rule table per model with a `set_policy` block. Account, Course and User are ported. Pseudonym is ported only far enough for User (`create`, `update`).

## Pieces

| File | What it is | Ruby source |
|---|---|---|
| `registry/table.rs` | 160 `PermissionDef`s, generated. Do not edit. | `config/initializers/permissions_registry.rb` |
| `registry/mod.rs` | `BaseRole`, `Roles`, `AccountOnly`, `Concluded`, `get(name)` | `Role`, `Permissions` |
| `overrides.rs` | `enabled_for`: a fold over the account chain | `RoleOverride.permission_for`, `enabled_for?` |
| `facts.rs` | Plain rows: accounts, roles, overrides, admins, courses, enrollments with their stored `enrollment_states`, users, logins | the tables |
| `load.rs` | `load(pool, &Scope)`: every row the rules can reach from the named users, accounts and courses, in about 15 queries | |
| `rules.rs` | `Model`, `Rule::Given`, `Rule::EachPermission` | `AdheresToPolicy::Policy` |
| `account.rs`, `course.rs`, `user.rs`, `pseudonym.rs` | rule tables and their helper predicates | each model's `set_policy` |

Regenerate the registry after `permissions_registry.rb` changes: `rust/scripts/policy/gen-registry.sh`. The generator translates each `account_allows` proc into a Rust closure over the `Policy` methods `feature_enabled`, `root_of`, `setting` and the others. It aborts on a proc shape it has no translation for, so a new shape gets a translation rather than a wrong table.

## Using it in a handler

```rust
let facts = canvas_policy::load::load(pool, &Scope { users: vec![me], courses: vec![course_id], ..Default::default() }).await?;
let p = Policy::new(&facts, &flags, chrono::Utc::now().naive_utc());
if !p.grants(&facts.courses[&course_id], Some(me), "read") { return Err(unauthorized()) }
```

Build one `Policy` per request. It memoizes answers and `enabled_for` results inside itself and nowhere else. Nothing is cached across requests, so a harness reset takes effect on the next request. `Features` is the feature-flag source. The server adapts crate `flags` to it, and the test uses the flags Rails recorded.

Put every user and object the handler checks into the `Scope`. A rule that reaches a row the loader did not load panics, which shows the loader is missing a fact. The loader follows users, not objects. It loads each named user's enrollments, admin rows, logins, account associations and observer links, then every course and account that those rows or the scope name, with each account's full parent chain.

## Adding a model's rules

1. Read the model's `set_policy` block. Each `given { |user| ... }; can :a, :b` becomes one `Rule::Given`. Keep the Ruby order and a short comment where the Ruby has one.
2. A `RoleOverride.permissions.each { given ...; can permission }` loop becomes one `Rule::EachPermission` with an `only` filter.
3. Put the row type in `facts.rs` and its query in `load.rs`. Load it from the users or ids the scope already names, so the closure stays complete.
4. Add an `ObjKey` variant, then implement `Model` on the row type in `policy/src/<model>.rs`:

```rust
impl Model for Group {
    fn rules() -> &'static [Rule<Group>] { RULES }
    fn key(&self) -> ObjKey { ObjKey::Group(self.id) }
    crate::model_rights!();
}

static RULES: &[Rule<Group>] = &[
    Rule::Given { when: |p, g, u| p.grants(&p.facts.courses[&g.course], u, "manage_groups_manage"), can: &["update", "delete"] },
];
```

5. Write predicates as `fn(&Policy, &Row, Option<UserId>) -> bool`. Name a Ruby helper as a `Policy` method in the model's file (for example `fn course_enrollments`), with its Ruby name in the doc comment. Call another model with `p.grants(other_row, u, "right")`, and a registry permission with `crate::account::perm("name")`. That call panics on a name the registry lacks.
6. `grants` debug-asserts that the model's rules name the right it is asked for, so a misspelled right in a rule fails in tests.
7. Add the model to `rust/scripts/policy/record.rb`'s run list in `world.sh` and to `answer` in `tests/differential.rs`. Extend `world.rb` so the new rules see both outcomes.

## Rails semantics to keep

- Rights are granted when any rule that lists them holds. Order only matters for cost.
- The `*_by_date` scopes read `enrollment_states.state` as stored, so `Enrollment::active_by_date` and the others do too. The date math lives in Rails' `EnrollmentState`. `Course#concluded?` is computed from dates against `now`.
- `enabled_for?` compares the context's id with the id of the last account that has an override, even when the context is a course. `overrides.rs` keeps that comparison on raw ids.
- Overrides on site admin apply only when the role context is site admin or the context is in site admin's own chain.
- Enrollment permission checks pass no role context (`nil`). So `account_only` permissions are never enabled through an enrollment.

## The gate

`rust/scripts/policy/world.sh` rebuilds `canvas_policy_test` from the canvas_test schema. It builds a seeded world (`world.rb`, `POLICY_SEED`, default 4242) and records Rails' `rights_status` for every (object, user) pair of the three models (`record.rb`, one process per model). `record.rb` also checks Rails against itself: `check_policy` on 10% of pairs and `grants_right?` on 2 sampled rights per pair. Every world and recorder runs behind `frozen.rb`, which freezes Rails' clock at one fixed instant and stores it in `policy_clock`; the tests use that instant as `now`, so dates like `2.days.ago` keep their answers. Then run:

```
export CANVAS_POLICY_TEST_DATABASE_URL=...   # printed by world.sh
mise exec rust@stable -- cargo test -p canvas-policy --test differential -- --nocapture
```

`matches_rails` must report 0 mismatches. `a_flipped_override_is_caught` flips one `read_roster` override that an admin depends on, and it passes only if answers change.

## Known gaps

- No session. The `session[:enrollment_uuid]` Course rule is left out, as is `permissions_key`.
- `User#trusted_account` is a transient attribute that is never set on loaded rows, so its rule is left out.
- `create_courses_right` treats `active_k5_enrollments?` as false. That only matters when a root sets `*_can_create_courses_anywhere` to false.
- Pseudonym: only the `create`/`update` rule. `passwordable?`, `change_password` and `manage_sis` are not ported.
- The loader and test world use one shard. The cross-root built-in role mapping in `preload_overrides` is not modeled, because it is a no-op for root accounts.
- `enabled_for_plugin` reads enabled `plugin_settings` rows by name. It does not check `valid_settings?`.
