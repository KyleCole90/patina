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

async fn show_page(mut req: Req, id: String) -> Result<Response, Fallback> {
    req.ctx.localized = true;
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
    let l = shell.locale.as_str();
    let esc = crate::page::nav::esc;
    let heading = crate::i18n::join_title(
        l,
        &[&crate::i18n::t(l, "plugins.show.page_title", "Plugin Settings", &[]), "Canvadocs"],
    );
    let disable_label = esc(&crate::i18n::t(l, "plugins.show.labels.disabled", "Disable this Plugin", &[]));
    let desc = esc(&crate::i18n::t(
        l,
        "plugins.canvadocs_settings.description",
        "This plugin integrates with Canvadocs (or any\n        Box View compatible API) to provide an HTML5 document previewer.",
        &[],
    ));
    let api_key_label = esc(&crate::i18n::before_label(
        l,
        &crate::i18n::t(l, "plugins.canvadocs_settings.labels.api_key", "API Key", &[]),
    ));
    let base_url_label = esc(&crate::i18n::before_label(
        l,
        &crate::i18n::t(l, "plugins.canvadocs_settings.labels.base_url", "Base URL", &[]),
    ));
    let annot_label = esc(&crate::i18n::before_label(
        l,
        &crate::i18n::t(l, "plugins.canvadocs_settings.labels.annotations_supported", "Annotations Supported", &[]),
    ));
    let apply_btn = esc(&crate::i18n::t(l, "buttons.apply", "Apply", &[]));
    let back_link = esc(&crate::i18n::t(
        l,
        "plugins.show.back_to_list",
        "Return to plugins list",
        &[],
    ));
    let checked = if disabled == Some(true) { "checked=\"checked\" " } else { "" };
    let content = format!(
        r##"

<h2>{h_esc}</h2>



<div id="settings">
  <form class="edit_plugin_setting" id="edit_plugin_setting_{ps_id}" action="/plugins/canvadocs" accept-charset="UTF-8" method="post"><input name="utf8" type="hidden" value="&#x2713;" autocomplete="off" /><input type="hidden" name="_method" value="put" autocomplete="off" />
    <div style="margin-bottom: 15px; margin-top: -10px;">
      <input name="plugin_setting[disabled]" type="hidden" value="0" autocomplete="off" /><input class="disabled_checkbox" type="checkbox" value="1" {checked}name="plugin_setting[disabled]" id="plugin_setting_disabled" />
      <label for="plugin_setting_disabled">{disable_label}</label>
    </div>
    

    <div class="box tabular plugin_settings">
      

  <table style="width: 500px;" class="formtable">
    <tr>
      <td colspan="2">
        <p>{desc}</p>
      </td>
    </tr>
    <tr>
      <td><label for="settings_api_key">{api_key_label}</label></td>
      <td><input type="text" name="settings[api_key]" id="settings_api_key" /></td>
    </tr>
    <tr>
      <td><label for="settings_base_url">{base_url_label}</label></td>
      <td><input type="text" name="settings[base_url]" id="settings_base_url" /></td>
    </tr>
    <tr>
      <td><label for="settings_annotations_supported">{annot_label}</label></td>
      <td><input name="settings[annotations_supported]" type="hidden" value="0" autocomplete="off" /><input type="checkbox" value="1" name="settings[annotations_supported]" id="settings_annotations_supported" /></td>
    </tr>
  </table>

    </div>
    <div class='button-container'>
      <button type="submit" class="btn save_button">{apply_btn}</button>
      <a class="btn btn button-secondary" href="/plugins">{back_link}</a>
    </div>
</form></div>

<p></p>
"##,
        h_esc = esc(&heading),
    );
    let mut page = ctx.page(Page {
        title: Some(heading),
        js_bundles: vec!["plugins"],
        crumbs: vec![
            Crumb::link(crate::i18n::t(l, "crumbs.plugins", "Plugins", &[]), "/plugins"),
            Crumb::text("Canvadocs"),
        ],
        active_tab: Some("plugins"),
        js_env_from_view: true,
        content,
        ..Page::default()
    });
    // `set_site_admin_context` adds the crumb with `t("#crumbs.site_admin", "Site Admin"), url_for(Account.site_admin)`
    for c in &mut page.crumbs {
        if c.url.as_deref() == Some("/accounts/site_admin") {
            c.name = crate::i18n::t(l, "crumbs.site_admin", "Site Admin", &[]);
            c.url = Some(format!("{}/accounts/site_admin", req.base_url()));
        }
    }
    page::render(&req, &shell, page).await
}
