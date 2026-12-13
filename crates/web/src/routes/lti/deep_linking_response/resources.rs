//! Saves performed by Lti::IMS::DeepLinkingModules. Validate and plan
//! assignment callbacks before consuming the response nonce.

use super::*;
use crate::routes::assignments::{self, NewAssignmentSave};
use canvas_db::{
    assignment_versions as av, assignments_store as store, lti_gates_rows as links,
    modules_rows as modules,
};

pub(super) fn custom(item: &Value) -> Option<String> {
    let mut fields = match item.get("custom")? {
        Value::String(s) => serde_json::from_str::<Map<String, Value>>(s).ok()?,
        Value::Object(map) => map.clone(),
        _ => return None,
    };
    fields.retain(|_, v| !matches!(v, Value::Array(_) | Value::Object(_)));
    Some(Value::Object(fields).to_string())
}

fn dimensions(item: &Value) -> Option<String> {
    let frame = item.get("iframe").filter(|v| v.is_object())?;
    Some(json!({"selection_width":frame["width"], "selection_height":frame["height"]}).to_string())
}

fn new_tab(item: &Value) -> bool {
    item.pointer("/window/targetName").and_then(Value::as_str) == Some("_blank")
}

fn resource(item: &Value) -> bool {
    item.get("type").and_then(Value::as_str) == Some("ltiResourceLink")
}

pub(super) struct Plan {
    call: crate::api::Call,
    course: i64,
    root: i64,
    client: i64,
    save: Option<NewAssignmentSave>,
    allow_line_items: bool,
}

impl Plan {
    pub(super) async fn prepare(
        req: &Req,
        course: i64,
        root: i64,
        client: i64,
        allow_line_items: bool,
        items: &mut [Value],
    ) -> Result<Self, Fallback> {
        let call = crate::api::Call {
            ctx: req.ctx.clone(),
            params: req.params.clone(),
            enc: crate::api::Encoding::default(),
            origin: req.base_url(),
        };
        let mut save = None;
        if allow_line_items {
            for item in items
                .iter_mut()
                .filter(|i| resource(i) && i.get("lineItem").is_some())
            {
                if let Some(label) = item
                    .pointer("/lineItem/label")
                    .filter(|v| !matches!(v, Value::Null | Value::Bool(false)))
                {
                    item["title"] = label.clone();
                }
                if matches!(
                    item.pointer("/lineItem/scoreMaximum"),
                    None | Some(Value::Null | Value::Bool(false))
                ) {
                    item["errors"] = json!({"lineItem.scoreMaximum": "lineItem.scoreMaximum is a required field"});
                } else if save.is_none() {
                    save = Some(
                        NewAssignmentSave::plan(
                            &call,
                            course,
                            "deep linking assignment with inline late policy",
                        )
                        .await?,
                    );
                }
            }
        }
        Ok(Self {
            call,
            course,
            root,
            client,
            save,
            allow_line_items,
        })
    }

    async fn assignment(
        &self,
        tool: &db::ExternalToolRow,
        item: &Value,
        save: &NewAssignmentSave,
    ) -> Result<i64, Fallback> {
        let pool = self.call.ctx.app.db.default_pool();
        let now = self.call.ctx.clock.now_naive();
        let zone = crate::routes::calendar::tz::CalTz::utc();
        let date = |path| {
            item.pointer(path)
                .and_then(Value::as_str)
                .and_then(|v| crate::time_parse::zone_parse(&zone, v, now).ok().flatten())
        };
        let due = date("/submission/endDateTime");
        let group = store::ensure_default_assignment_group_named(
            pool,
            self.course,
            Some(self.root),
            now,
            "Assignments",
            "Assignment",
        )
        .await?
        .id;
        let position =
            canvas_db::assignments_submittable::acts_as_list_bottom(pool, group).await? + 1;
        let (all_day, all_day_date) = assignments::all_day_interpretation(due, None, false, None);
        let lti_context_id = assignments::random_uuid_v4()?;
        let line = &item["lineItem"];
        let score = line["scoreMaximum"]
            .as_f64()
            .or_else(|| line["scoreMaximum"].as_str()?.parse().ok());
        let mut tx = pool.begin().await?;
        let id = store::create_assignment_in(
            &mut tx,
            &store::NewAssignmentRow {
                course_id: self.course,
                root_account_id: Some(self.root),
                assignment_group_id: group,
                title: item["title"].as_str().unwrap_or_default(),
                description: item["text"].as_str(),
                position,
                points_possible: score,
                grading_type: "points",
                grading_standard_id: None,
                submission_types: "external_tool",
                workflow_state: "unpublished",
                due_at: due,
                unlock_at: date("/available/startDateTime"),
                lock_at: date("/available/endDateTime"),
                all_day,
                all_day_date,
                only_visible_to_overrides: false,
                omit_from_final_grade: false,
                hide_in_gradebook: false,
                post_to_sis: false,
                peer_reviews: false,
                automatic_peer_reviews: false,
                peer_review_count: 0,
                peer_reviews_due_at: None,
                intra_group_peer_reviews: false,
                anonymous_peer_reviews: false,
                group_category_id: None,
                grade_group_students_individually: false,
                allowed_attempts: None,
                allowed_extensions: None,
                important_dates: false,
                sis_source_id: None,
                integration_id: None,
                integration_data: None,
                lti_context_id: &lti_context_id,
                time_zone_edited: None,
                muted: true,
                now,
            },
        )
        .await?;
        let tag = store::insert_assignment_tool_tag_in(
            &mut tx,
            id,
            Some(tool.id),
            &tool.name,
            item["url"].as_str().unwrap_or_default(),
            Some(new_tab(item)),
            Some(self.root),
            now,
        )
        .await?;
        if let Some(dims) = dimensions(item) {
            modules::set_tag_link_settings_conn(&mut tx, tag, &dims).await?;
        }
        links::insert_coupled_item(
            &mut tx,
            id,
            tool.id,
            self.client,
            None,
            custom(item).as_deref(),
            line["resourceId"].as_str(),
            line["tag"].as_str(),
            now,
        )
        .await?;
        tx.commit().await?;
        let attrs = av::load_attrs(pool, id)
            .await
            .map_err(Fallback::after_write)?;
        av::insert_version_now(pool, id, &attrs.new_record_version_yaml(), now).await?;
        save.after_create(
            &self.call,
            self.course,
            self.root,
            id,
            self.call.ctx.login.as_ref().map(|l| l.user.id),
            "rust:lti/ims/deep_linking#deep_linking_response",
            now,
        )
        .await?;
        Ok(id)
    }

    pub(super) async fn execute(
        &self,
        tool: &db::ExternalToolRow,
        items: &mut [Value],
        placement: Option<&str>,
        new_module: Option<&str>,
        existing: Option<&Value>,
    ) -> Result<bool, Fallback> {
        let pool = self.call.ctx.app.db.default_pool();
        let now = self.call.ctx.clock.now_naive();
        if let Some(save) = &self.save {
            for item in items
                .iter_mut()
                .filter(|i| resource(i) && i.get("lineItem").is_some() && i.get("errors").is_none())
            {
                let id = self
                    .assignment(tool, item, save)
                    .await
                    .map_err(Fallback::after_write)?;
                item["assignment_id"] = json!(id);
            }
        }
        let resources = items.iter().filter(|i| resource(i));
        if resources.clone().all(|i| i.get("errors").is_some())
            || (placement == Some("course_assignments_menu")
                && resources.clone().all(|i| i.get("lineItem").is_some()))
        {
            return Ok(false);
        }
        let modules = modules::not_deleted_module_names_positions(pool, self.course).await?;
        let module_id = if let Some(name) = new_module {
            let pos = modules.iter().filter_map(|m| m.2).max().unwrap_or(0) + 1;
            modules::insert_context_module(
                pool,
                self.course,
                self.root,
                Some(name),
                pos,
                None,
                None,
                Some("--- []\n"),
                Some("--- []\n"),
                None,
                None,
                now,
            )
            .await?
            .id
        } else {
            let id = existing.and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()));
            modules
                .iter()
                .find(|m| Some(m.0) == id)
                .map(|m| m.0)
                .ok_or(Fallback::NOT_FOUND)?
        };
        for item in resources {
            let assignment = self.allow_line_items && item.get("lineItem").is_some();
            if assignment && item.get("errors").is_some() {
                continue;
            }
            let mut tx = pool.begin().await?;
            let (content_id, content_type, url, pos) = if assignment {
                let id = item["assignment_id"].as_i64().ok_or(Fallback::NOT_FOUND)?;
                (
                    id,
                    "Assignment",
                    None,
                    modules::max_tag_position_conn(&mut tx, module_id).await? + 1,
                )
            } else {
                (tool.id, "ContextExternalTool", item["url"].as_str(), 1)
            };
            let tag = modules::insert_module_tag_conn(
                &mut tx,
                &modules::NewModuleTag {
                    course_id: self.course,
                    root_account_id: self.root,
                    module_id,
                    content_id: Some(content_id),
                    content_type: Some(content_type),
                    resource_link_id: None,
                    title: item["title"].as_str().unwrap_or(&tool.name),
                    url,
                    new_tab: (!assignment).then(|| new_tab(item)),
                    position: pos,
                    indent: Some(0),
                    workflow_state: "unpublished",
                },
                now,
            )
            .await?;
            if assignment {
                modules::mark_could_be_locked_conn(&mut tx, "assignments", &[content_id]).await?;
            } else {
                links::link_deep_item(&mut tx, tag, custom(item).as_deref(), now).await?;
                if let Some(dims) = dimensions(item) {
                    modules::set_tag_link_settings_conn(&mut tx, tag, &dims).await?;
                }
            }
            modules::touch_context_modules_conn(&mut tx, &[module_id], now).await?;
            if new_module.is_some() || assignment {
                modules::touch_course_conn(&mut tx, self.course, now).await?;
            }
            tx.commit().await?;
        }
        Ok(new_module.is_some())
    }
}
