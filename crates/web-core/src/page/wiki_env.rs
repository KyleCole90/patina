//! Wiki JavaScript environment helpers shared by `WikiPagesController` and
//! `CoursesController` (front-page course home):
//! - `ApplicationController#set_js_wiki_data` ([`insert_js_wiki_data`])
//! - `WikiPagesController#wiki_pages_js_env` ([`insert_wiki_pages_js_env`])

use canvas_db::PgPool;
use canvas_db::page_env_store::{AccountSettingRow, CourseEnvRow, SectionRow};
use serde_json::{Map, Value, json};

use super::env_helpers::{account_inherited_bool, course_date_range_json, section_list_json};
use super::rce::{ToolContext, external_tools_display_hashes};
use crate::api::Fallback;

/// Serialized page data for [`insert_js_wiki_data`] when `@page` is set.
pub struct WikiPageData<'a> {
    /// Pre-built `wiki_page_json(..., include_body: true)` value.
    pub page_json: Value,
    /// Canonical URL slug (already resolved for `permanent_page_links`).
    pub effective_url: &'a str,
    /// `@page.versions.maximum(:number)`.
    pub latest_revision: Option<i32>,
}

/// Inputs for `ApplicationController#set_js_wiki_data` (`app/controllers/application_controller.rb:3330`).
pub struct WikiDataInputs<'a> {
    pub course_id: i64,
    pub course_name: &'a str,
    pub default_wiki_editing_roles: Option<&'a str>,
    pub can_read_course: bool,
    /// `opts[:course_home]` (used by `CoursesController#show` when home is front page).
    pub course_home: bool,
    pub page: Option<WikiPageData<'a>>,
}

/// `ApplicationController#set_js_wiki_data(opts = {})`.
///
/// Emits keys in Rails' exact insertion order:
/// `DEFAULT_EDITING_ROLES`, `WIKI_PAGES_PATH`, optional `COURSE_HOME`/`COURSE_TITLE`,
/// optional `WIKI_PAGE`/`WIKI_PAGE_REVISION`/`WIKI_PAGE_SHOW_PATH`/`WIKI_PAGE_EDIT_PATH`/`WIKI_PAGE_HISTORY_PATH`,
/// and (when `can_read_course`) `COURSE_ID`/`MODULES_PATH`.
pub fn insert_js_wiki_data(env: &mut Map<String, Value>, i: &WikiDataInputs<'_>) {
    env.insert(
        "DEFAULT_EDITING_ROLES".into(),
        i.default_wiki_editing_roles
            .map_or(Value::Null, |s| Value::String(s.to_string())),
    );
    env.insert(
        "WIKI_PAGES_PATH".into(),
        Value::String(format!("/courses/{}/pages", i.course_id)),
    );
    if i.course_home {
        env.insert("COURSE_HOME".into(), json!(true));
        env.insert("COURSE_TITLE".into(), Value::String(i.course_name.to_string()));
    }
    if let Some(pg) = &i.page {
        let escaped = escape_url_segment(pg.effective_url);
        env.insert("WIKI_PAGE".into(), pg.page_json.clone());
        env.insert(
            "WIKI_PAGE_REVISION".into(),
            pg.latest_revision
                .map_or(Value::Null, |n| Value::String(n.to_string())),
        );
        env.insert(
            "WIKI_PAGE_SHOW_PATH".into(),
            Value::String(format!("/courses/{}/pages/{escaped}", i.course_id)),
        );
        env.insert(
            "WIKI_PAGE_EDIT_PATH".into(),
            Value::String(format!("/courses/{}/pages/{escaped}/edit", i.course_id)),
        );
        env.insert(
            "WIKI_PAGE_HISTORY_PATH".into(),
            Value::String(format!("/courses/{}/pages/{escaped}/revisions", i.course_id)),
        );
    }
    if i.can_read_course {
        env.insert("COURSE_ID".into(), Value::String(i.course_id.to_string()));
        env.insert(
            "MODULES_PATH".into(),
            Value::String(format!("/courses/{}/modules", i.course_id)),
        );
    }
}

/// `WikiPagesController#determine_editor_feature(context)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorFeature {
    None,
    BlockEditor,
    BlockContentEditor,
}

impl EditorFeature {
    pub fn to_json(self) -> Value {
        match self {
            Self::None => Value::Null,
            Self::BlockEditor => Value::String("block_editor".into()),
            Self::BlockContentEditor => Value::String("block_content_editor".into()),
        }
    }
}

/// Inputs for `WikiPagesController#wiki_pages_js_env` (`app/controllers/wiki_pages_controller.rb:221`).
pub struct WikiPagesEnvInputs<'a> {
    pub pool: &'a PgPool,
    pub base_url: &'a str,
    pub course: &'a CourseEnvRow,
    pub account_chain: &'a [AccountSettingRow],
    pub sections: &'a [SectionRow],
    pub pages_tab_enabled: bool,
    pub can_set_todo_date: bool,
    pub can_manage_differentiation_tags: bool,
    pub editor_feature: EditorFeature,
    /// `current_user.get_preference(:text_editor_preference)` when `editor_feature == BlockEditor`.
    pub text_editor_preference: Option<Value>,
    pub permanent_page_links: bool,
    /// `block_content_editor_ai_alt_text` && `block_content_editor_enabled?` && `CedarClient.enabled?`.
    pub ai_alt_text_enabled: bool,
}

/// `WikiPagesController#wiki_pages_js_env(context)` +
/// `set_block_content_editor_ai_alt_text_js_env`.
///
/// Emits all wiki page JS ENV keys in Rails' exact insertion order.
pub async fn insert_wiki_pages_js_env(
    env: &mut Map<String, Value>,
    i: &WikiPagesEnvInputs<'_>,
    can_right: impl Fn(&str) -> Option<bool>,
) -> Result<(), Fallback> {
    let account_ids: Vec<i64> = i.account_chain.iter().map(|a| a.id).collect();
    let ctx = ToolContext::Course(i.course.id);
    let page_menu_tools = external_tools_display_hashes(
        i.pool,
        i.base_url,
        "wiki_page_menu",
        ctx,
        &account_ids,
        &[],
        &can_right,
    )
    .await?;
    let index_menu_tools = external_tools_display_hashes(
        i.pool,
        i.base_url,
        "wiki_index_menu",
        ctx,
        &account_ids,
        &[],
        &can_right,
    )
    .await?;

    let assign_to_tags =
        account_inherited_bool(i.account_chain, "allow_assign_to_differentiation_tags", false);

    env.insert("wiki_page_menu_tools".into(), Value::Array(page_menu_tools));
    env.insert("wiki_index_menu_tools".into(), Value::Array(index_menu_tools));
    env.insert("DISPLAY_SHOW_ALL_LINK".into(), json!(i.pages_tab_enabled));
    env.insert("CAN_SET_TODO_DATE".into(), json!(i.can_set_todo_date));
    env.insert("ALLOW_ASSIGN_TO_DIFFERENTIATION_TAGS".into(), json!(assign_to_tags));
    env.insert(
        "CAN_MANAGE_DIFFERENTIATION_TAGS".into(),
        json!(i.can_manage_differentiation_tags),
    );
    env.insert("EDITOR_FEATURE".into(), i.editor_feature.to_json());
    if i.editor_feature == EditorFeature::BlockEditor {
        env.insert(
            "text_editor_preference".into(),
            i.text_editor_preference.clone().unwrap_or(Value::Null),
        );
    }
    env.insert("VALID_DATE_RANGE".into(), course_date_range_json(i.course));
    env.insert("SECTION_LIST".into(), section_list_json(i.sections, true));
    if i.permanent_page_links {
        env.insert(
            "TITLE_AVAILABILITY_PATH".into(),
            Value::String(format!(
                "/api/v1/courses/{}/page_title_availability",
                i.course.id
            )),
        );
    }
    let ai_url = if i.ai_alt_text_enabled {
        Value::String(format!("/api/v1/courses/{}/pages_ai/alt_text", i.course.id))
    } else {
        Value::Null
    };
    env.insert("ai_alt_text_generation_url".into(), ai_url);
    Ok(())
}

fn escape_url_segment(seg: &str) -> String {
    let mut out = String::with_capacity(seg.len());
    for b in seg.bytes() {
        let safe = b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'-' | b'.'
                    | b'_'
                    | b'~'
                    | b'!'
                    | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
                    | b':'
                    | b'@'
            );
        if safe {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
