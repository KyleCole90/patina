//! `plugins#show` for the canvadocs plugin, in the Site Admin shell.

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_core::yaml::{self, Value as Yaml};

use crate::AppState;
use crate::api::Fallback;
use crate::page::{self, AccountShell, Crumb, Page, Req, Shell};

pub(super) async fn show(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    page::serve(app, req, move |req| show_page(req, id)).await
}

/// The settings the canvadocs partial reads with symbol keys: a value
/// stored under a string key renders blank, as in Rails.
fn symbol_keyed(settings: Option<&str>) -> Result<bool, Fallback> {
    let Some(raw) = settings else { return Ok(false) };
    match yaml::decode(raw).map_err(|_| Fallback("plugins#show settings yaml"))? {
        Yaml::Hash(entries) => Ok(entries.iter().any(|(k, _)| matches!(k, Yaml::Symbol(_)))),
        Yaml::Nil => Ok(false),
        _ => Err(Fallback("plugins#show settings shape")),
    }
}

async fn show_page(req: Req, id: String) -> Result<Response, Fallback> {
    if id != "canvadocs" {
        return Err(Fallback("plugins#show other plugin"));
    }
    if req.ctx.login.is_none() || !req.html_format || req.fullpath.contains('?') {
        return Err(Fallback("plugins#show login, format or params"));
    }
    let shell = Shell::load(&req).await?;
    // `require_site_admin_with_permission(:manage_site_settings)`, `set_site_admin_context`
    let ctx = AccountShell::load_site_admin(&req, &shell, &["manage_site_settings"]).await?;
    if !ctx.can("manage_site_settings") {
        return Err(Fallback("plugins#show unauthorized"));
    }
    let pool = req.ctx.app.db.default_pool();
    let Some((ps_id, settings, disabled)) = canvas_db::public_feeds_rows::plugin_setting_row(pool, "canvadocs").await? else {
        return Err(Fallback("plugins#show new plugin setting"));
    };
    if symbol_keyed(settings.as_deref())? {
        return Err(Fallback("plugins#show symbol-keyed settings"));
    }
    let checked = if disabled == Some(true) { "checked=\"checked\" " } else { "" };
    let content = format!(
        r##"

<h2>Plugin Settings: Canvadocs</h2>



<div id="settings">
  <form class="edit_plugin_setting" id="edit_plugin_setting_{ps_id}" action="/plugins/canvadocs" accept-charset="UTF-8" method="post"><input name="utf8" type="hidden" value="&#x2713;" autocomplete="off" /><input type="hidden" name="_method" value="put" autocomplete="off" />
    <div style="margin-bottom: 15px; margin-top: -10px;">
      <input name="plugin_setting[disabled]" type="hidden" value="0" autocomplete="off" /><input class="disabled_checkbox" type="checkbox" value="1" {checked}name="plugin_setting[disabled]" id="plugin_setting_disabled" />
      <label for="plugin_setting_disabled">Disable this Plugin</label>
    </div>
    

    <div class="box tabular plugin_settings">
      

  <table style="width: 500px;" class="formtable">
    <tr>
      <td colspan="2">
        <p>This plugin integrates with Canvadocs (or any
        Box View compatible API) to provide an HTML5 document previewer.</p>
      </td>
    </tr>
    <tr>
      <td><label for="settings_api_key">API Key:</label></td>
      <td><input type="text" name="settings[api_key]" id="settings_api_key" /></td>
    </tr>
    <tr>
      <td><label for="settings_base_url">Base URL:</label></td>
      <td><input type="text" name="settings[base_url]" id="settings_base_url" /></td>
    </tr>
    <tr>
      <td><label for="settings_annotations_supported">Annotations Supported:</label></td>
      <td><input name="settings[annotations_supported]" type="hidden" value="0" autocomplete="off" /><input type="checkbox" value="1" name="settings[annotations_supported]" id="settings_annotations_supported" /></td>
    </tr>
  </table>

    </div>
    <div class='button-container'>
      <button type="submit" class="btn save_button">Apply</button>
      <a class="btn btn button-secondary" href="/plugins">Return to plugins list</a>
    </div>
</form></div>

<p></p>
"##
    );
    let mut page = ctx.page(Page {
        title: Some("Plugin Settings: Canvadocs".into()),
        js_bundles: vec!["plugins"],
        crumbs: vec![Crumb::link("Plugins", "/plugins"), Crumb::text("Canvadocs")],
        active_tab: Some("plugins"),
        js_env_from_view: true,
        content,
        ..Page::default()
    });
    // `set_site_admin_context` adds the crumb with `url_for(Account.site_admin)`
    for c in &mut page.crumbs {
        if c.url.as_deref() == Some("/accounts/site_admin") {
            c.url = Some(format!("{}/accounts/site_admin", req.base_url()));
        }
    }
    page::render(&req, &shell, page).await
}
