# Course and account page shells

A Rails page whose `@context` is a course or an account gets its left nav, its first crumbs, and part of its `ENV` from the context. In Rust a handler gets these from a shell value in `crates/web/src/page/context.rs` and returns a `Page` as usual.

## Use one

```rust
async fn my_page(req: Req, course: String) -> Result<Response, Fallback> {
    let course: i64 = course.parse().map_err(|_| Fallback("non-numeric id"))?;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course, &["update"]).await?;
    if !ctx.can("read") {
        return Err(Fallback("not authorized"));
    }
    let page = ctx.page(Page {
        title: Some("My Page".into()),
        js_bundles: vec!["my_bundle"],
        env,                                    // the action's js_env keys
        crumbs: vec![Crumb::text("My Page")],   // after the course crumb
        active_tab: Some("my_tab"),             // set_active_tab
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}
```

`AccountShell::load(&req, &shell, account_id, &[])` works the same way for an account. `routes/context_pages.rs` has two worked examples: the developer keys page (account) and the accessibility checker page (course).

- `ctx.can(right)` answers `context.grants_right?(user, right)` for the rights the nav reads (`nav::rights::course()` or `nav::rights::ACCOUNT`), plus the rights you pass in `extra`. It panics on any other right, so a missing right fails the first test that asks for it.
- `ctx.tabs()` is the `tabs_available` list after `AvailableSectionTabs`. Use it for `tab_enabled?`.
- `ctx.page(page)` puts the context crumb before your crumbs, and sets `tabs`, `context_asset` and `context`. The layout then prints the context's `ENV` keys: `context_asset_string`, `current_context`, `ACCOUNT_ID`, `CONTEXT_TIMEZONE`, `DIRECT_SHARE_ENABLED`, the course `FEATURES`, `badge_counts`, and the others.

Authorization stays in your handler. When the user may not see the page, return a `Fallback`, and Rails renders its 401 page.

## What the shells build

- `nav::account_tabs`: `Account#tabs_available` for a root or sub-account below site admin. This covers the built-in tabs with their permission and flag gates, the `account_navigation` LTI tabs, and the `visibility: admins` filter.
- `nav::course_tabs`: `Course#tabs_available` with `include_hidden_unused`. This covers the saved `tab_configuration` order and `hidden` flags, the `course_navigation` LTI tabs (`default: disabled`, `windowTarget: _blank`, `visibility`), the unused-content marks, and every permission removal.
- `Tab::html` is `SectionTabTag`. It renders the hidden, unused, new-pill, `rel` and `target` markup.
- `CourseShell` writes the `content_participation_counts` row that Rails creates on a non-student's first course page view. A student's first view falls back.

## What falls back (named reasons)

- K-5, Horizon, homeroom, smart search, YouTube migration, item banks, `canvas_k6_theme`, `a11y_checker_eap`, and limited access for students.
- A course or account time zone other than UTC, or a term other than the default term.
- An LTI 1.3 tool, a tool with a `tool_id`, or a tool with any placement other than course or account navigation. This is checked in `Shell::load`, so it applies to every page.
- Tool `labels`, `required_permissions`, or `root_account_only`, or a tool labelled `Item Banks`.
- LTI 2 message handlers, or any enabled `plugin_settings` row (conferences, collaborations).
- Sub-account crumbs, tools on a sub-account page, and site admin.

To lift a fallback, port the piece, then add a case for it to `rust/scripts/page-parity` (`setup.rb` builds the world and `parity.py` lists the cases). Then run `SLOT=n rust/scripts/page-parity/run.sh` until it reports 0 differences.
