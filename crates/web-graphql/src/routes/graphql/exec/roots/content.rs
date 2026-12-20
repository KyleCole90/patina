//! Shared field resolution after the root loader or list scope has checked visibility.
mod module_items;
use super::super::super::{media, ops_discussions, ops_modules};
use super::{GqlRequest, Op, Sel, Value, applies, course, helpers, objects, settings};
use crate::api::{Fallback, raised::db_err};
use canvas_db::{
    graphql_discussions as discussions, graphql_modules_rows as rows, modules_rows as modules,
};
pub(super) use module_items::progression_node;
use serde_json::{Map, json};

pub(super) fn supported(kind: &str, f: &Sel) -> bool {
    let name = f.name.as_str();
    let simple = !f.sub && f.args.is_empty();
    let identity = f.sub
        && f.children
            .iter()
            .all(|c| matches!(c.name.as_str(), "__typename" | "id" | "_id"));
    let leaf = |c: &Sel| !c.sub && c.args.is_empty();
    let reference = |c: &Sel| {
        c.children
            .iter()
            .all(|v| leaf(v) && matches!(v.name.as_str(), "__typename" | "id" | "_id"))
    };
    let interface = matches!(kind, "Page" | "File" | "ExternalTool" | "Discussion");
    if interface
        && simple
        && matches!(
            name,
            "createdAt"
                | "updatedAt"
                | "title"
                | "type"
                | "published"
                | "graded"
                | "isLockedByMasterCourse"
                | "canDuplicate"
                | "pointsPossible"
                | "canUnpublish"
        )
    {
        return true;
    }
    if interface && name == "modules" {
        return f.args.is_empty()
            && f.sub
            && f.children.iter().all(|c| super::supported("Module", c));
    }
    match (kind, name) {
        ("ExternalTool", "settings") => {
            f.sub
                && f.children.iter().all(|c| {
                    if c.name == "homeworkSubmission" {
                        return c.args.is_empty()
                            && c.children.iter().all(|k| {
                                !k.sub
                                    && k.args.is_empty()
                                    && matches!(
                                        k.name.as_str(),
                                        "__typename"
                                            | "canvasIconClass"
                                            | "iconUrl"
                                            | "messageType"
                                            | "text"
                                            | "url"
                                    )
                            });
                    }
                    !c.sub
                        && matches!(
                            c.name.as_str(),
                            "__typename"
                                | "text"
                                | "iconUrl"
                                | "selectionHeight"
                                | "selectionWidth"
                        )
                })
        }
        ("ExternalTool", "placements") => {
            f.sub && f.children.iter().all(|c| c.children.iter().all(|k| !k.sub))
        }
        ("ExternalTool", "labelFor") => !f.sub && f.args.len() == 1 && f.args[0].0 == "placement",
        ("File", "usageRights") => f.sub && f.children.iter().all(|c| !c.sub),

        ("Folder", "files" | "subFolders") => {
            let child = if name == "files" { "File" } else { "Folder" };
            f.sub && f.args.is_empty() && f.children.iter().all(|c| super::supported(child, c))
        }
        (
            "DiscussionEntry",
            "author" | "editor" | "pinnedBy" | "anonymousAuthor" | "attachment" | "allRootEntries"
            | "lastReply",
        ) => identity && f.args.is_empty(),
        ("Discussion", "assignedToDates" | "checkpoints" | "submissionsConnection") => {
            identity && f.args.iter().all(|(k, _)| k == "first")
        }
        ("Discussion" | "Page" | "File" | "ExternalTool", "canManageAssignTo") => simple,
        ("ModuleItem", "masterCourseRestrictions") => f.sub && f.children.iter().all(|c| !c.sub),
        ("ModuleItem", "masteryPaths") | ("Module", "submissionStatistics") => {
            f.sub && f.children.iter().all(|c| !c.sub)
        }
        ("ModuleProgression", "contextModule" | "user") => identity,
        ("ModuleProgression", "requirementsMet" | "incompleteRequirements") => {
            f.sub && f.children.iter().all(|c| !c.sub)
        }
        ("ModuleProgression", "module" | "incompleteItemsConnection") => f.sub,
        ("ModuleProgression", _) => simple,

        ("Module", "moduleItemsConnection")
        | ("ModuleItem", "nextItemsConnection" | "previousItemsConnection") => {
            course::connection_supported("ModuleItem", f)
        }
        ("Module", "moduleItems") => {
            f.args.is_empty()
                && f.sub
                && f.children.iter().all(|c| super::supported("ModuleItem", c))
        }
        ("Module", "moduleItemsTotalCount" | "hasActiveOverrides" | "estimatedDuration") => simple,
        ("Module", "prerequisites" | "completionRequirements") => {
            f.sub && f.args.is_empty() && f.children.iter().all(|c| !c.sub)
        }
        ("Module", "progression") => {
            f.sub
                && f.children.iter().all(|c| {
                    !matches!(c.name.as_str(), "module" | "incompleteItemsConnection")
                        && supported("ModuleProgression", c)
                })
        }
        ("ModuleItem", "content") => {
            f.sub
                && f.children.iter().all(|c| {
                    matches!(c.name.as_str(), "__typename" | "id" | "_id")
                        || (matches!(
                            c.scope.as_str(),
                            "ExternalUrl" | "ModuleExternalTool" | "SubHeader"
                        ) && (!c.sub
                            || (c.name == "modules"
                                && c.children.iter().all(|m| super::supported("Module", m)))))
                })
        }
        ("ModuleItem", "estimatedDuration") => simple,
        (
            "Discussion",
            "author"
            | "editor"
            | "attachment"
            | "assignment"
            | "courseSections"
            | "childTopics"
            | "groupSet"
            | "rootTopic"
            | "pinnedEntries"
            | "mentionableUsersConnection"
            | "ungradedDiscussionOverrides",
        ) => identity,
        ("AllocationRule", "assessor" | "assessee") | ("Progress", "context") => identity,
        ("GradingPeriodGroup", "gradingPeriodsConnection") => {
            f.sub && f.children.iter().all(|c| c.name == "__typename")
        }
        (
            "GradingPeriodGroup"
            | "OutcomeFriendlyDescriptionType"
            | "AllocationRule"
            | "Progress"
            | "CustomGradeStatus"
            | "StandardGradeStatus"
            | "CommentBankItem",
            _,
        ) => simple,
        ("Discussion", "anonymousAuthor" | "entryCounts" | "permissions")
        | (
            "DiscussionEntry",
            "permissions" | "discussionEntryVersions" | "reportTypeCounts" | "entryParticipant",
        ) => f.sub && f.children.iter().all(leaf),
        ("Discussion", "participant") => {
            f.sub
                && f.children
                    .iter()
                    .all(|c| leaf(c) || c.name == "discussionTopic" && reference(c))
        }
        ("Discussion", "discussionEntriesConnection") => {
            f.sub
                && f.args.iter().all(|(k, _)| k == "first")
                && f.children.iter().all(|c| match c.name.as_str() {
                    "__typename" => true,
                    "nodes" => reference(c),
                    "pageInfo" => c.children.iter().all(leaf),
                    "edges" => c.children.iter().all(|e| {
                        matches!(e.name.as_str(), "cursor" | "__typename")
                            || e.name == "node" && reference(e)
                    }),
                    _ => false,
                })
        }
        (
            "Discussion",
            "availableForUser"
            | "canReplyAnonymously"
            | "initialPostRequiredForCurrentUser"
            | "lockInformation"
            | "subscribed"
            | "subscriptionDisabledForUser"
            | "userCount"
            | "sortOrder"
            | "searchEntryCount"
            | "isLockedByMasterCourse",
        ) => simple,
        ("Discussion", "entriesTotalPages" | "rootEntriesTotalPages") => {
            !f.sub && f.args.iter().all(|(k, _)| k == "perPage")
        }
        ("DiscussionEntry", "subentriesCount") => simple,
        ("DiscussionEntry", "rootEntryPageNumber") => {
            !f.sub && f.args.iter().all(|(k, _)| k == "perPage")
        }
        ("Page", "todoDate") => simple,
        ("ExternalTool", "description" | "domain" | "state" | "url") => simple,
        (
            "File",
            "displayName"
            | "contentType"
            | "mimeClass"
            | "fileState"
            | "locked"
            | "lockAt"
            | "unlockAt"
            | "size"
            | "sizeBytes"
            | "submissionPreviewUrl"
            | "thumbnailUrl"
            | "url"
            | "viewedAt"
            | "wordCount",
        ) => simple,
        ("File", "folder") | ("Folder", "parentFolder") => {
            f.sub && f.args.is_empty() && f.children.iter().all(|c| super::supported("Folder", c))
        }
        (
            "MediaObject",
            "thumbnailUrl" | "mediaType" | "title" | "canAddCaptions" | "mediaDownloadUrl",
        ) => simple,
        ("MediaObject", "mediaSources" | "mediaTracks") => {
            f.sub
                && f.args.is_empty()
                && f.children
                    .iter()
                    .all(|c| !c.sub || c.name == "mediaObject" && reference(c))
        }
        (
            "Discussion",
            "allowRating"
            | "anonymousState"
            | "canGroup"
            | "contextId"
            | "contextType"
            | "delayedPostAt"
            | "discussionType"
            | "editedAt"
            | "expanded"
            | "expandedLocked"
            | "isAnnouncement"
            | "isAnonymousAuthor"
            | "isSectionSpecific"
            | "lastReplyAt"
            | "lockAt"
            | "locked"
            | "onlyGradersCanRate"
            | "onlyVisibleToOverrides"
            | "podcastEnabled"
            | "podcastHasStudentPosts"
            | "position"
            | "postedAt"
            | "requireInitialPost"
            | "sortByRating"
            | "sortOrderLocked"
            | "todoDate"
            | "visibleToEveryone"
            | "message"
            | "replyToEntryRequiredCount"
            | "contextName",
        ) => simple,
        (
            "DiscussionEntry",
            "discussionTopicId" | "createdAt" | "updatedAt" | "editedAt" | "parentId"
            | "ratingCount" | "ratingSum" | "rootEntryId" | "deleted" | "depth" | "pinType"
            | "message" | "previewMessage",
        ) => simple,
        (
            "DiscussionEntry",
            "discussionTopic"
            | "rootEntry"
            | "quotedEntry"
            | "discussionSubentriesConnection"
            | "rootEntryParticipantCounts",
        ) => identity,
        _ => false,
    }
}

// ExternalTool.state exposes workflow_state through a privacy enum. The
// first visible tool fails coercion, so the Rails error path uses index 0
// for each enclosing list. Keep the response keys (including aliases).
fn tool_state_path(fields: &[Sel], state: &Sel) -> Option<String> {
    fields.iter().find_map(|field| {
        if std::ptr::eq(field, state) {
            return Some(field.key.clone());
        }
        let rest = tool_state_path(&field.children, state)?;
        let index = match field.name.as_str() {
            "allCourses" | "edges" | "nodes" => ".0",
            _ => "",
        };
        Some(format!("{}{index}.{rest}", field.key))
    })
}

async fn resolve(
    req: &GqlRequest,
    op: &Op,
    kind: &str,
    id: i64,
    sel: &Sel,
    mut attrs: Value,
) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let wants = |name: &str| {
        sel.children
            .iter()
            .any(|s| s.name == name && applies(s, kind))
    };
    if kind == "ExternalTool"
        && let Some(state) = sel
            .children
            .iter()
            .find(|f| f.name == "state" && applies(f, kind))
        && let Some(name) = attrs["state"].as_str()
        && !matches!(name, "anonymous" | "name_only" | "email_only" | "public")
    {
        let path = tool_state_path(&op.root, state).unwrap_or_else(|| state.key.clone());
        return Err(Fallback::raised(
            "Types::ExternalToolStateType::UnresolvedValueError",
            format!(
                "`ExternalTool.state` returned `{name:?}` at `{path}`, but this isn't a valid value for `ExternalToolState`. Update the field or resolver to return one of `ExternalToolState`'s values instead."
            ),
        ));
    }
    let mut out = Map::new();
    if kind == "Folder" && (wants("files") || wants("subFolders")) {
        let scope = canvas_policy::files_facts::FilesScope {
            folders: vec![id],
            ..Default::default()
        };
        let mut perm = crate::routes::files::FilePerm::load(&req.call, scope).await?;
        let can_read = perm
            .ask(|p| {
                p.facts.files.folders.get(&id).is_some_and(|folder| {
                    p.grants(
                        folder,
                        req.viewer_id().map(canvas_policy::ids::UserId),
                        "read_contents",
                    )
                })
            })
            .await?;
        if can_read {
            for field in sel
                .children
                .iter()
                .filter(|f| matches!(f.name.as_str(), "files" | "subFolders"))
            {
                let files = field.name == "files";
                let child = if files { "File" } else { "Folder" };
                let mut children = vec![];
                for cid in rows::folder_children(pool, id, files)
                    .await
                    .map_err(db_err)?
                {
                    children.push(Box::pin(project(req, op, child, cid, field)).await?);
                }
                out.insert(field.key.clone(), Value::Array(children));
            }
        }
    }
    if matches!(kind, "Module" | "ModuleItem") {
        let mut tags = vec![];
        if kind == "Module" {
            if wants("hasActiveOverrides") {
                attrs["hasActiveOverrides"] = json!(
                    modules::module_has_active_overrides(pool, id)
                        .await
                        .map_err(db_err)?
                );
            }
            if wants("moduleItems")
                || wants("completionRequirements")
                || wants("moduleItemsTotalCount")
                || wants("moduleItemsConnection")
                || wants("estimatedDuration")
            {
                if let Some((m, facts, admin)) = ops_modules::readable_module(req, id).await? {
                    tags =
                        ops_modules::visible_module_tags(req, &facts, m.context_id, &[id], admin)
                            .await?
                            .into_iter()
                            .map(|t| t.id)
                            .collect();
                }
                attrs["moduleItemsTotalCount"] = json!(tags.len());
            }
            if wants("prerequisites") || wants("completionRequirements") {
                if let Some(m) = modules::context_modules_by_ids(pool, &[id])
                    .await
                    .map_err(db_err)?
                    .pop()
                {
                    let prereqs =
                        modules::parse_prerequisites(m.prerequisites.as_deref()).map_err(db_err)?;
                    attrs["prerequisites"]=Value::Array(prereqs.iter().map(|p|json!({"__typename":"ModulePrerequisite","id":p.id.to_string(),"name":p.name,"type":p.kind})).collect());
                    let reqs = modules::parse_completion_requirements(
                        m.completion_requirements.as_deref(),
                    )
                    .map_err(db_err)?;
                    attrs["completionRequirements"]=Value::Array(reqs.iter().filter(|p|tags.contains(&p.id)).map(|p|json!({"__typename":"ModuleCompletionRequirement","id":p.id.to_string(),"minPercentage":p.min_percentage,"minScore":p.min_score,"type":p.kind})).collect());
                }
            }
            if wants("progression")
                && let Some(uid) = req.viewer_id()
                && let Some((m, facts, _)) = ops_modules::readable_module(req, id).await?
            {
                let observed = ops_modules::observed_module_student(req, m.context_id).await?;
                let target = observed.unwrap_or(uid);
                let mut p = modules::find_progression(pool, id, target)
                    .await
                    .map_err(db_err)?;
                if observed.is_none()
                    && ops_modules::course_has_any_right(
                        req,
                        &facts,
                        m.context_id,
                        &["participate_as_student"],
                    )
                    .await?
                    && let Some(cm) = modules::context_modules_by_ids(pool, &[id])
                        .await
                        .map_err(db_err)?
                        .pop()
                    && let Some(c) = modules::find_course(pool, m.context_id)
                        .await
                        .map_err(db_err)?
                {
                    let scope = canvas_policy::enrollment_facts::GroupScope {
                        users: vec![canvas_policy::ids::UserId(uid)],
                        courses: vec![canvas_policy::ids::CourseId(c.id)],
                        ..Default::default()
                    };
                    let mut perm =
                        crate::routes::modules::ModPerm::load(&req.call, scope, None, &[], &[])
                            .await?;
                    let now = req.call.ctx.clock.now_naive();
                    p = match p {
                        Some(existing) => Some(
                            crate::routes::modules::progression::evaluate_existing(
                                pool, &mut perm, &c, &cm, existing, now,
                            )
                            .await?,
                        ),
                        None => {
                            crate::routes::modules::progression::evaluate_for(
                                pool, &mut perm, &c, &cm, target, now,
                            )
                            .await?
                        }
                    };
                }
                if let Some(p) = p {
                    attrs["progression"] = module_items::progression(
                        &p,
                        sel.children
                            .iter()
                            .filter(|f| f.name == "progression")
                            .flat_map(|f| &f.children),
                    )?;
                }
            }
            if wants("submissionStatistics") {
                attrs["submissionStatistics"] = module_items::statistics(req, id).await?;
            }
        } else if wants("nextItemsConnection")
            || wants("previousItemsConnection")
            || wants("content")
            || wants("masterCourseRestrictions")
            || wants("masteryPaths")
        {
            if let Some(t) = modules::content_tags_by_ids(pool, &[id])
                .await
                .map_err(db_err)?
                .pop()
            {
                if wants("nextItemsConnection") || wants("previousItemsConnection") {
                    tags = objects::sequence(req, &t.context_type, t.context_id).await?;
                }
                if wants("masterCourseRestrictions")
                    && matches!(
                        t.content_type.as_deref(),
                        Some(
                            "Assignment"
                                | "Attachment"
                                | "DiscussionTopic"
                                | "Quizzes::Quiz"
                                | "WikiPage"
                        )
                    )
                {
                    let bp = rows::course_blueprint_state(pool, t.context_id)
                        .await
                        .map_err(db_err)?;
                    let raw = if bp.is_child_course {
                        rows::child_module_item_restrictions(pool, &[id])
                            .await
                            .map_err(db_err)?
                            .pop()
                            .map(|(_, raw)| raw)
                    } else if bp.is_master_course {
                        Some(
                            rows::master_module_item_restrictions(pool, &[id])
                                .await
                                .map_err(db_err)?
                                .pop()
                                .and_then(|(_, raw)| raw),
                        )
                    } else {
                        None
                    };
                    if let Some(raw) = raw {
                        let mut restrictions =
                            ops_modules::serialize_restrictions_json(raw.as_deref());
                        restrictions["__typename"] = json!("ModuleItemMasterCourseRestriction");
                        attrs["masterCourseRestrictions"] = restrictions;
                    }
                }
                if wants("masteryPaths")
                    && let Some(cid) = t.content_id
                    && let Some(aid) = modules::item_assignment_id(pool, t.content_type_str(), cid)
                        .await
                        .map_err(db_err)?
                    && !modules::conditional_release_rules_for_course(pool, t.context_id, Some(aid))
                        .await
                        .map_err(db_err)?
                        .is_empty()
                {
                    let scope = canvas_policy::enrollment_facts::GroupScope {
                        users: req
                            .viewer_id()
                            .map(canvas_policy::ids::UserId)
                            .into_iter()
                            .collect(),
                        courses: vec![canvas_policy::ids::CourseId(t.context_id)],
                        ..Default::default()
                    };
                    let mut perm =
                        crate::routes::modules::ModPerm::load(&req.call, scope, None, &[], &[])
                            .await?;
                    if let Some(course) = modules::find_course(pool, t.context_id)
                        .await
                        .map_err(db_err)?
                        && crate::routes::modules::course_conditional_release_enabled(
                            &mut perm, &course,
                        )
                        .await?
                    {
                        attrs["masteryPaths"] = module_items::mastery_paths(req, &t, aid).await?;
                    }
                }
                for field in sel.children.iter().filter(|f| f.name == "content") {
                    out.insert(
                        field.key.clone(),
                        Box::pin(module_items::content(req, op, &t, field)).await?,
                    );
                }
            }
        }
        if wants("estimatedDuration") {
            let ids = if kind == "Module" {
                tags.as_slice()
            } else {
                std::slice::from_ref(&id)
            };
            let durations = modules::estimated_durations_batch(pool, ids, &[], &[], &[], &[], &[])
                .await
                .map_err(db_err)?;
            let seconds: Vec<_> = durations.iter().filter_map(|d| d.duration_secs).collect();
            if seconds.is_empty() && kind == "Module" {
                return Err(Fallback::raised(
                    "NoMethodError",
                    "undefined method 'iso8601' for an instance of Integer".into(),
                ));
            }
            if !seconds.is_empty() {
                attrs["estimatedDuration"] =
                    json!(canvas_serializers::context_module::format_iso8601_duration(
                        seconds.iter().sum()
                    ));
            }
        }
        for f in &sel.children {
            let v = match f.name.as_str() {
                "moduleItems" => {
                    let mut items = Vec::new();
                    for tag in &tags {
                        items.push(Box::pin(project(req, op, "ModuleItem", *tag, f)).await?);
                    }
                    Value::Array(items)
                }
                "moduleItemsConnection" | "nextItemsConnection" | "previousItemsConnection" => {
                    let ids = if kind == "Module" {
                        tags.clone()
                    } else if let Some(i) = tags.iter().position(|v| *v == id) {
                        if f.name == "nextItemsConnection" {
                            tags[i + 1..].to_vec()
                        } else {
                            tags[..i].iter().rev().copied().collect()
                        }
                    } else {
                        out.insert(f.key.clone(), Value::Null);
                        continue;
                    };
                    Box::pin(course::connection(
                        req,
                        op,
                        "ModuleItem",
                        ids.into_iter().map(|i| (i, Value::Null)).collect(),
                        f,
                    ))
                    .await?
                }
                _ => continue,
            };
            out.insert(f.key.clone(), v);
        }
    }
    for f in &sel.children {
        if matches!(
            f.name.as_str(),
            "entriesTotalPages" | "rootEntriesTotalPages" | "rootEntryPageNumber"
        ) {
            let per = f
                .args
                .iter()
                .find(|(k, _)| k == "perPage")
                .and_then(|(_, arg)| super::argument(req, op, arg))
                .and_then(|v| v.as_u64())
                .unwrap_or(20)
                .max(1) as usize;
            let topic = attrs["discussionTopicId"]
                .as_str()
                .and_then(|s| s.parse().ok())
                .unwrap_or(id);
            let entries = discussions::all_entries_for_topic(pool, topic, false)
                .await
                .map_err(db_err)?;
            let roots = entries.iter().filter(|e| e.parent_id.is_none());
            let count = match f.name.as_str() {
                "entriesTotalPages" => entries.len().div_ceil(per),
                "rootEntriesTotalPages" => roots.count().div_ceil(per),
                _ => {
                    let root = attrs["rootEntryId"]
                        .as_str()
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(id);
                    roots.into_iter().position(|e| e.id == root).unwrap_or(0) / per
                }
            };
            out.insert(f.key.clone(), json!(count));
        }
    }
    if kind == "ExternalTool"
        && wants("labelFor")
        && let Some(t) = canvas_db::lti_rows::find_external_tool(pool, id)
            .await
            .map_err(db_err)?
    {
        let config = crate::routes::lti::settings::parse_settings(t.settings.as_deref())?;
        let lang =
            crate::api::locale::infer(&req.call.ctx, crate::api::locale::Context::None).await?;
        for f in sel.children.iter().filter(|f| f.name == "labelFor") {
            let placement = super::argument(req, op, &f.args[0].1);
            out.insert(
                f.key.clone(),
                json!(crate::routes::lti::settings::label_for(
                    &t,
                    &config,
                    placement.as_ref().and_then(Value::as_str),
                    &lang
                )),
            );
        }
    }
    let mut result = Map::new();
    for f in sel.children.iter().filter(|f| applies(f, kind)) {
        let v = match f.name.as_str() {
            "__typename" => json!(kind),
            "id" | "_id" if kind == "MediaObject" => attrs[&f.name].clone(),
            "id" => json!(helpers::encode_relay_id(kind, id)),
            "_id" => json!(id.to_string()),
            name => out
                .remove(&f.key)
                .unwrap_or_else(|| settings::select(f, &attrs[name])),
        };
        result.insert(f.key.clone(), v);
    }
    Ok(Value::Object(result))
}

fn reference(kind: &str, id: i64) -> Value {
    json!({"id":helpers::encode_relay_id(kind,id),"_id":id.to_string(),"__typename":kind})
}

pub(super) async fn project(
    req: &GqlRequest,
    op: &Op,
    kind: &str,
    id: i64,
    sel: &Sel,
) -> Result<Value, Fallback> {
    // Recursive module and folder selections must keep both futures off
    // the request stack, especially the discussion serializer.
    let attrs = Box::pin(attributes(req, op, kind, id, sel)).await?;
    Box::pin(resolve(req, op, kind, id, sel, attrs)).await
}

async fn attributes(
    req: &GqlRequest,
    op: &Op,
    kind: &str,
    id: i64,
    sel: &Sel,
) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let wants = |name: &str| {
        sel.children
            .iter()
            .any(|s| s.name == name && applies(s, kind))
    };
    let mut a = match kind {
        "GradingPeriodGroup" => {
            let Some(g) = canvas_db::graphql_rows::grading_group_node(pool, id)
                .await
                .map_err(db_err)?
            else {
                return Ok(Value::Null);
            };
            let mut value = json!({"title":g.title,"weighted":g.weighted,"displayTotals":g.display_totals_for_all_grading_periods,
                "createdAt":helpers::iso8601(g.created_at),"updatedAt":helpers::iso8601(g.updated_at),
                "gradingPeriodsConnection":{"__typename":"GradingPeriodConnection"}});
            if wants("enrollmentTermIds") {
                value["enrollmentTermIds"] = json!(
                    canvas_db::graphql_grading::enrollment_term_ids_for_group(pool, id)
                        .await
                        .map_err(db_err)?
                        .iter()
                        .map(i64::to_string)
                        .collect::<Vec<_>>()
                );
            }
            value
        }
        "OutcomeFriendlyDescriptionType" => {
            let Some(d) = canvas_db::graphql_rows::friendly_description_node(pool, id)
                .await
                .map_err(db_err)?
            else {
                return Ok(Value::Null);
            };
            json!({"contextId":d.context_id.to_string(),"contextType":d.context_type,"learningOutcomeId":d.learning_outcome_id.to_string(),"description":d.description,
                "workflowState":d.workflow_state,"createdAt":helpers::iso8601(d.created_at),"updatedAt":helpers::iso8601(d.updated_at)})
        }
        "CustomGradeStatus" => {
            let Some(r) = canvas_db::graphql_wave6::find_active_custom_grade_status(pool, id)
                .await
                .map_err(db_err)?
            else {
                return Ok(Value::Null);
            };
            json!({"name":r.name,"color":r.color,"icon":r.icon})
        }
        "StandardGradeStatus" => {
            let Some((name, color)) = canvas_db::graphql_rows::standard_status_node(pool, id)
                .await
                .map_err(db_err)?
            else {
                return Ok(Value::Null);
            };
            json!({"name":name,"color":color})
        }
        "CommentBankItem" => {
            let Some(r) = canvas_db::graphql_rows::bank_node(pool, id, req.user_id)
                .await
                .map_err(db_err)?
            else {
                return Ok(Value::Null);
            };
            bank_comment(req.user_id, r)
        }
        "AllocationRule" => {
            let Some(r) = canvas_db::graphql_rows::allocation_node(pool, id)
                .await
                .map_err(db_err)?
            else {
                return Ok(Value::Null);
            };
            let mut value = json!({"assignmentId":r.assignment_id.to_string(),"courseId":r.course_id.to_string(),"mustReview":r.must_review,"reviewPermitted":r.review_permitted,
                "appliesToAssessor":r.applies_to_assessor,"workflowState":r.workflow_state,"createdAt":helpers::iso8601(r.created_at),"updatedAt":helpers::iso8601(r.updated_at)});
            if (wants("assessor") || wants("assessee"))
                && let Some(a) = canvas_db::graphql_reads::student_assignment(pool, r.assignment_id)
                    .await
                    .map_err(db_err)?
                && super::super::super::ops_reads::assignment_permission(req, &a, "grade")
                    .await?
                    .0
            {
                value["assessor"] = reference("User", r.assessor_id);
                value["assessee"] = reference("User", r.assessee_id);
            }
            value
        }
        "Progress" => {
            let Some(r) = canvas_db::gradebook_rows::find_progress(pool, id)
                .await
                .map_err(db_err)?
            else {
                return Ok(Value::Null);
            };
            let context = match r.context_type.as_str() {
                "Assignment" | "Course" | "User" => reference(&r.context_type, r.context_id),
                "Attachment" => reference("File", r.context_id),
                "GroupCategory" => reference("GroupSet", r.context_id),
                _ => Value::Null,
            };
            json!({"tag":r.tag,"completion":r.completion.map(|v|v as i64),"context":context,"state":r.workflow_state,"message":r.message,
                "createdAt":helpers::iso8601(r.created_at),"updatedAt":helpers::iso8601(r.updated_at)})
        }
        "Page" => {
            let Some(p) = rows::page_node(pool, id).await.map_err(db_err)? else {
                return Ok(Value::Null);
            };
            json!({"title":p.title,"published":p.workflow_state=="active","type":"WikiPage","todoDate":helpers::opt_iso8601(p.todo_date),
                "createdAt":helpers::iso8601(p.created_at),"updatedAt":helpers::iso8601(p.updated_at),"graded":false,"canDuplicate":true,"canUnpublish":!p.front_page})
        }
        "File" => {
            let Some(f) = canvas_db::files_store::attachment_by_id(pool, id)
                .await
                .map_err(db_err)?
            else {
                return Ok(Value::Null);
            };
            let mut v = json!({"title":f.display_name,"displayName":f.display_name,"type":"Attachment","contentType":f.content_type,
                "mimeClass":canvas_serializers::attachment::mime_class(f.content_type.as_deref()),"fileState":f.file_state,
                "size":f.size.map(ops_modules::number_to_human_size),"sizeBytes":f.size,"locked":f.locked,"published":!f.locked.unwrap_or(false),
                "lockAt":helpers::opt_iso8601(f.lock_at),"unlockAt":helpers::opt_iso8601(f.unlock_at),
                "createdAt":helpers::opt_iso8601(f.created_at),"updatedAt":helpers::opt_iso8601(f.updated_at),
                "graded":false,"canDuplicate":false,"canUnpublish":true});
            // A standalone file has neither a parent submission nor an
            // explicit submissionId. Submission resolvers handle previews
            // in their own authorization context.
            v["submissionPreviewUrl"] = Value::Null;
            if wants("url") || wants("thumbnailUrl") {
                let files = rows::module_item_files(pool, &[id])
                    .await
                    .map_err(db_err)?
                    .into_iter()
                    .map(|f| (f.id, f))
                    .collect();
                if let Some(data) = ops_modules::module_file_content(req, &files)
                    .await?
                    .remove(&id)
                {
                    v["url"] = data["url"].clone();
                    v["thumbnailUrl"] = data["thumbnailUrl"].clone();
                }
            }
            if wants("usageRights")
                && let Some(uid) = f.usage_rights_id
                && let Some(r) = canvas_db::files_store::usage_rights_by_ids(pool, &[uid])
                    .await
                    .map_err(db_err)?
                    .remove(&uid)
            {
                v["usageRights"] = json!({"__typename":"UsageRights","id":helpers::encode_relay_id("UsageRights",uid),"_id":uid.to_string(),
                    "license":r.license,"legalCopyright":r.legal_copyright,"useJustification":r.use_justification});
            }
            if wants("wordCount") || wants("viewedAt") {
                let (words, viewed) = rows::file_metadata(pool, id).await.map_err(db_err)?;
                v["wordCount"] = json!(words);
                v["viewedAt"] = helpers::opt_iso8601(viewed);
            }
            if wants("folder")
                && let Some(fid) = f.folder_id
            {
                v["folder"] = folder(req, fid).await?;
            }
            v
        }
        "ExternalTool" => {
            let Some(t) = canvas_db::lti_rows::find_external_tool(pool, id)
                .await
                .map_err(db_err)?
            else {
                return Ok(Value::Null);
            };
            if wants("title") {
                return Err(Fallback::raised(
                    "NoMethodError",
                    "undefined method 'title' for an instance of ContextExternalTool".into(),
                ));
            }
            use crate::routes::lti::settings as ls;
            let config = ls::parse_settings(t.settings.as_deref())?;
            let mut url = config
                .get("url")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| t.url.clone());
            if wants("url")
                && t.lti_version == "1.3"
                && let Some(key) = t.developer_key_id
                && let Some(login) = canvas_db::lti_rows::find_developer_key(pool, key)
                    .await
                    .map_err(db_err)?
                    .and_then(|k| k.oidc_initiation_url)
            {
                url = Some(login);
            }
            let mut v = json!({"name":t.name,"type":"ContextExternalTool","url":url,"description":t.description,
                "domain":t.domain,"state":t.workflow_state,"published":t.workflow_state=="active",
                "createdAt":helpers::iso8601(t.created_at),"updatedAt":helpers::iso8601(t.updated_at),
                "graded":false,"canDuplicate":false,"canUnpublish":true,
                "settings":{"__typename":"ExternalToolSettings","text":config.get("text"),"iconUrl":config.get("icon_url"),
                    "selectionWidth":config.get("selection_width"),"selectionHeight":config.get("selection_height")}});
            if let Some(homework) = config.get("homework_submission").filter(|v| v.is_object()) {
                v["settings"]["homeworkSubmission"] = json!({
                    "__typename":"ExternalToolPlacements", "canvasIconClass":homework.get("canvas_icon_class"),
                    "iconUrl":homework.get("icon_url"), "messageType":homework.get("message_type"),
                    "text":homework.get("text"), "url":homework.get("url")
                });
            }
            if wants("placements") {
                let lang =
                    crate::api::locale::infer(&req.call.ctx, crate::api::locale::Context::None)
                        .await?;
                let mut placements = json!({"__typename":"Placements"});
                for (_, ty) in canvas_db::lti_rows::placements_for_tools(pool, &[id])
                    .await
                    .map_err(db_err)?
                {
                    let mut upper = false;
                    let key: String = ty
                        .chars()
                        .filter_map(|c| {
                            if c == '_' {
                                upper = true;
                                None
                            } else if upper {
                                upper = false;
                                Some(c.to_ascii_uppercase())
                            } else {
                                Some(c)
                            }
                        })
                        .collect();
                    let mut u = ls::extension_setting_prop(&t, &config, &ty, "url");
                    if u.is_null() {
                        u = ls::extension_default_value(&t, &ty, "url");
                    }
                    if u.is_null() {
                        u = ls::extension_default_value(&t, &ty, "target_link_uri");
                    }
                    placements[key] = json!({"__typename":"Placement","title":ls::label_for(&t,&config,Some(&ty),&lang),"url":u});
                }
                v["placements"] = placements;
            }
            v
        }
        "MediaObject" => {
            let Some(m) = canvas_db::media_objects_rows::find_media_object_by_id(pool, id)
                .await
                .map_err(db_err)?
            else {
                return Ok(Value::Null);
            };
            let mut v = json!({"_id":m.media_id,"id":helpers::encode_relay_id(kind,&m.media_id),"title":m.title,
                "mediaType":m.media_type.as_deref().filter(|t|matches!(*t,"audio"|"video")),
                "mediaDownloadUrl":m.attachment_id.map(|aid|format!("{}/files/{aid}/download?download=1&download_frd=1",req.call.origin))});
            if wants("thumbnailUrl")
                && let Some(cfg) = crate::routes::files::kaltura_config(pool).await?
            {
                v["thumbnailUrl"] = json!(cfg.thumbnail_url(&m.media_id, 140, 100, "000000", 2)?);
            }
            if wants("canAddCaptions") {
                v["canAddCaptions"] = json!(
                    crate::routes::files::media_object_grants_captions(
                        &req.call,
                        &m,
                        "add_captions"
                    )
                    .await?
                );
            }
            if wants("mediaSources") {
                if let Some(attrs) = media::load(
                    req,
                    std::slice::from_ref(&m.media_id),
                    media::Fragment::Inbox,
                    true,
                )
                .await?
                .remove(&m.media_id)
                {
                    v["mediaSources"] = attrs["mediaSources"].clone();
                }
            }
            if wants("mediaTracks") {
                let tracks = canvas_db::graphql_grading::media_tracks_for_objects(pool, &[id])
                    .await
                    .map_err(db_err)?;
                v["mediaTracks"]=Value::Array(tracks.iter().filter(|t|t.attachment_id.is_none()||t.attachment_id==m.attachment_id)
                    .map(|t|json!({"__typename":"MediaTrack","mediaObject":{"__typename":"MediaObject","id":v["id"],"_id":m.media_id},"_id":t.id.to_string(),"content":t.content,"kind":t.kind,"locale":t.locale})).collect());
            }
            v
        }
        "Discussion" => {
            let Some(t) = discussions::find_topic(pool, id).await.map_err(db_err)? else {
                return Ok(Value::Null);
            };
            let mut v = json!({"type":t.kind.as_deref().unwrap_or("DiscussionTopic"),"contextId":t.context_id.to_string(),"contextType":t.context_type,"title":t.title,
                "published":t.published(),"graded":t.assignment_id.is_some(),"canDuplicate":true,"discussionType":t.discussion_type,
                "allowRating":t.allow_rating,"anonymousState":t.anonymous_state,"isAnonymousAuthor":t.is_anonymous_author,
                "expanded":t.expanded,"expandedLocked":t.expanded_locked,"isAnnouncement":t.is_announcement(),
                "isSectionSpecific":t.is_section_specific,"locked":t.locked,"onlyGradersCanRate":t.only_graders_can_rate,
                "onlyVisibleToOverrides":t.only_visible_to_overrides,"podcastEnabled":t.podcast_enabled,
                "podcastHasStudentPosts":t.podcast_has_student_posts,"requireInitialPost":t.require_initial_post,"sortByRating":t.sort_by_rating,
                "sortOrderLocked":t.sort_order_locked,"replyToEntryRequiredCount":t.reply_to_entry_required_count,
                "createdAt":helpers::iso8601(t.created_at),"updatedAt":helpers::iso8601(t.updated_at),
                "postedAt":helpers::opt_iso8601(t.posted_at),"editedAt":helpers::opt_iso8601(t.edited_at),
                "lastReplyAt":helpers::opt_iso8601(t.last_reply_at),"delayedPostAt":helpers::opt_iso8601(t.effective_delayed_post_at()),
                "lockAt":helpers::opt_iso8601(t.lock_at),"todoDate":helpers::opt_iso8601(t.todo_date)});
            if (wants("assignedToDates") || wants("submissionsConnection") || wants("checkpoints"))
                && t.assignment_id.is_some()
            {
                return Err(super::unported(sel));
            }
            if wants("canManageAssignTo") {
                let (_, _, admin) =
                    ops_discussions::topic_grants(req, &t, "manage_assign_to").await?;
                v["canManageAssignTo"] =
                    json!(admin && (t.assignment_id.is_some() || t.group_category_id.is_none()));
            }
            v["sortOrder"] = json!(t.sort_order);
            if wants("mentionableUsersConnection") {
                v["mentionableUsersConnection"] = json!({"__typename":"MessageableUserConnection"});
            }
            if wants("ungradedDiscussionOverrides") {
                v["ungradedDiscussionOverrides"] =
                    json!({"__typename":"AssignmentOverrideConnection"});
            }
            if sel.children.iter().any(|f| {
                matches!(
                    f.name.as_str(),
                    "author"
                        | "anonymousAuthor"
                        | "editor"
                        | "entryCounts"
                        | "attachment"
                        | "assignment"
                        | "permissions"
                        | "courseSections"
                        | "childTopics"
                        | "groupSet"
                        | "rootTopic"
                        | "participant"
                        | "pinnedEntries"
                        | "availableForUser"
                        | "canReplyAnonymously"
                        | "initialPostRequiredForCurrentUser"
                        | "lockInformation"
                        | "subscribed"
                        | "subscriptionDisabledForUser"
                        | "userCount"
                        | "searchEntryCount"
                        | "discussionEntriesConnection"
                )
            }) {
                if let Some(fields) = Box::pin(ops_discussions::discussion_fields(
                    req,
                    &Map::new(),
                    &id.to_string(),
                    sel.children
                        .iter()
                        .find(|f| f.name == "discussionEntriesConnection")
                        .and_then(|f| f.args.iter().find(|(k, _)| k == "first"))
                        .and_then(|(_, v)| super::argument(req, op, v))
                        .and_then(|v| v.as_i64())
                        .unwrap_or(20),
                    true,
                    wants("pinnedEntries"),
                    wants("participant"),
                    true,
                ))
                .await?
                {
                    for (key, value) in fields {
                        if wants(&key) {
                            v[key] = value;
                        }
                    }
                }
            }
            if wants("message") {
                v["message"] = ops_discussions::topic_message(
                    req,
                    id,
                    t.message.as_deref(),
                    &t.context_type,
                    t.context_id,
                )
                .await?;
            }
            if wants("position") {
                v["position"] = json!(rows::topic_position(pool, id).await.map_err(db_err)?);
            }
            if wants("visibleToEveryone") {
                v["visibleToEveryone"] =
                    json!(!t.is_section_specific && !t.only_visible_to_overrides);
            }
            if wants("pointsPossible")
                && let Some(aid) = t.assignment_id
            {
                v["pointsPossible"] = json!(
                    discussions::find_assignment_for_discussion(pool, aid)
                        .await
                        .map_err(db_err)?
                        .and_then(|a| a.points_possible)
                );
            }
            if wants("canGroup") || wants("canUnpublish") || wants("contextName") {
                let ctx = ops_discussions::resolve_topic_context(pool, &t).await?;
                v["contextName"] = json!(
                    ctx.group
                        .as_ref()
                        .and_then(|g| g.name.as_ref())
                        .or_else(|| ctx.course.as_ref().and_then(|c| c.name.as_ref()))
                );
                let can = if let Some(aid) = t.assignment_id {
                    !discussions::assignment_has_any_submissions(pool, aid)
                        .await
                        .map_err(db_err)?
                } else {
                    !discussions::topic_has_student_entries(
                        pool,
                        &[id],
                        ctx.course.as_ref().map(|c| c.id),
                        ctx.group.as_ref().map(|g| g.id),
                    )
                    .await
                    .map_err(db_err)?
                };
                v["canGroup"] = json!(can);
                v["canUnpublish"] = json!(can);
            }
            v
        }
        "DiscussionEntry" => {
            let Some(e) = discussions::find_entry(pool, id).await.map_err(db_err)? else {
                return Ok(Value::Null);
            };
            let mut v = json!({"discussionTopicId":e.discussion_topic_id.map(|n|n.to_string()),"parentId":e.parent_id.map(|n|n.to_string()),
                "rootEntryId":e.root_entry_id.map(|n|n.to_string()),"deleted":e.deleted(),"depth":e.depth,"pinType":e.pin_type,
                "ratingCount":e.rating_count,"ratingSum":e.rating_sum,"createdAt":helpers::iso8601(e.created_at),
                "updatedAt":helpers::iso8601(e.updated_at),"editedAt":helpers::opt_iso8601(e.edited_at),
                "discussionTopic":e.discussion_topic_id.map(|i|reference("Discussion",i)),
                "rootEntry":e.root_entry_id.map(|i|reference(kind,i)),"quotedEntry":e.quoted_entry_id.filter(|_|!e.deleted()).map(|i|reference(kind,i)),
                "discussionSubentriesConnection":{"__typename":"DiscussionEntryConnection"},"entryParticipant":{"__typename":"EntryParticipant"},
                "permissions":{"__typename":"DiscussionEntryPermissions"},
                "rootEntryParticipantCounts":{"__typename":"DiscussionEntryCounts"}});
            if wants("attachment") {
                v["attachment"] = json!(e.attachment_id.map(|id| reference("File", id)));
            }
            if wants("pinnedBy") {
                v["pinnedBy"] = json!(e.pinned_by_id.map(|id| reference("User", id)));
            }
            if wants("allRootEntries") || wants("lastReply") {
                let children = if e.root_entry_id.is_none() {
                    discussions::flattened_subentries_for_root(pool, id)
                        .await
                        .map_err(db_err)?
                } else {
                    vec![]
                };
                v["lastReply"] = json!(
                    children
                        .iter()
                        .max_by_key(|c| c.created_at)
                        .map(|c| reference(kind, c.id))
                );
                v["allRootEntries"] =
                    Value::Array(children.iter().map(|c| reference(kind, c.id)).collect());
            }
            if (wants("author") || wants("editor") || wants("anonymousAuthor"))
                && let Some(tid) = e.discussion_topic_id
                && let Some(topic) = discussions::find_topic(pool, tid).await.map_err(db_err)?
            {
                let ctx = ops_discussions::resolve_topic_context(pool, &topic).await?;
                let users: Vec<_> = e.user_id.into_iter().chain(e.editor_id).collect();
                let roles = if topic.anonymous()
                    && let Some(c) = ctx.course.as_ref()
                {
                    discussions::course_roles_for_users(pool, c.id, &users, false)
                        .await
                        .map_err(db_err)?
                } else {
                    Default::default()
                };
                for (name, user) in [("author", e.user_id), ("editor", e.editor_id)] {
                    let visible = user.filter(|u| {
                        !topic.anonymous()
                            || ((name != "author" || !e.is_anonymous_author)
                                && (name != "editor" || ctx.course.is_some())
                                && (ops_discussions::is_instructor_role(roles.get(u))
                                    || (topic.anonymous_state.as_deref()
                                        == Some("partial_anonymity")
                                        && !e.is_anonymous_author)))
                    });
                    v[name] = json!(visible.map(|u| reference("User", u)));
                }
                if wants("anonymousAuthor")
                    && let Some(uid) = e.user_id
                    && (topic.anonymous_state.as_deref() == Some("full_anonymity")
                        || (topic.anonymous_state.as_deref() == Some("partial_anonymity")
                            && e.is_anonymous_author))
                {
                    let p = discussions::find_topic_participant(pool, tid, uid)
                        .await
                        .map_err(db_err)?;
                    v["anonymousAuthor"] = ops_discussions::serialize_anonymous_author(
                        p.map(|p| p.id),
                        Some(uid),
                        req.user_id,
                        true,
                    );
                }
            }
            if wants("subentriesCount") {
                v["subentriesCount"] = json!(
                    discussions::subentries_counts_by_parent(pool, &[id])
                        .await
                        .map_err(db_err)?
                        .get(&id)
                );
            }
            if wants("entryParticipant") {
                let rows = discussions::entry_participants_for_user(pool, &[id], req.user_id)
                    .await
                    .map_err(db_err)?;
                v["entryParticipant"] = ops_discussions::entry_participant(rows.get(&id), true);
            }
            if wants("permissions") {
                v["permissions"] =
                    super::super::super::node_context::entry_permissions(req, &e).await?;
            }
            // The author can inspect versions. Reports require an instructor
            // or context administrator. Deleted entries expose neither.
            let mut staff = false;
            if !e.deleted()
                && (wants("discussionEntryVersions") || wants("reportTypeCounts"))
                && let Some(tid) = e.discussion_topic_id
                && let Some(topic) = discussions::find_topic(pool, tid).await.map_err(db_err)?
            {
                let (ctx, _, admin) = ops_discussions::topic_node_rights(req, &topic).await?;
                staff = admin;
                if !staff && let Some(course) = ctx.course {
                    let roles =
                        discussions::course_roles_for_users(pool, course.id, &[req.user_id], false)
                            .await
                            .map_err(db_err)?;
                    staff = ops_discussions::is_instructor_role(roles.get(&req.user_id));
                }
            }
            if staff && wants("reportTypeCounts") {
                let (inappropriate, offensive, other) =
                    discussions::entry_report_type_counts(pool, &[id])
                        .await
                        .map_err(db_err)?
                        .get(&id)
                        .copied()
                        .unwrap_or_default();
                v["reportTypeCounts"] = json!({"__typename":"DiscussionEntryReportTypeCounts","inappropriateCount":inappropriate,
                    "offensiveCount":offensive,"otherCount":other,"total":inappropriate+offensive+other});
            }
            if wants("discussionEntryVersions")
                && !e.deleted()
                && (staff || e.user_id == Some(req.user_id))
            {
                let versions = discussions::entry_versions_for_entries(pool, &[id])
                    .await
                    .map_err(db_err)?;
                v["discussionEntryVersions"] = Value::Array(
                    versions
                        .get(&id)
                        .into_iter()
                        .flatten()
                        .rev()
                        .map(|r| {
                            let mut row = reference("DiscussionEntryVersion", r.id);
                            let message = r.message.as_deref().unwrap_or_default();
                            row["message"] = json!(message);
                            row["messageIntro"] = json!(
                                crate::routes::discussions::llm_summary::strip_tags(message)
                                    .chars()
                                    .take(301)
                                    .collect::<String>()
                            );
                            row["createdAt"] = json!(helpers::iso8601(r.created_at));
                            row["updatedAt"] = json!(helpers::iso8601(r.updated_at));
                            row["version"] = json!(r.version.unwrap_or_default());
                            row
                        })
                        .collect(),
                );
            }
            if wants("message")
                && let Some(tid) = e.discussion_topic_id
                && let Some(t) = discussions::find_topic(pool, tid).await.map_err(db_err)?
            {
                v["message"] = json!(
                    ops_discussions::resolve_entry_message(req, &e, &t, &Default::default())
                        .await?
                );
            }
            if wants("previewMessage") && !e.deleted() {
                v["previewMessage"] = json!(
                    e.message
                        .as_deref()
                        .map(crate::routes::discussions::llm_summary::strip_tags)
                );
            }
            v
        }
        _ => objects::attributes(req, kind, id, sel).await?,
    };
    if wants("isLockedByMasterCourse")
        && let Some(ty) = a["type"].as_str()
    {
        let mut locked = false;
        if let Some((course, migration)) =
            rows::blueprint_item(pool, ty, id).await.map_err(db_err)?
        {
            let bp = rows::course_blueprint_state(pool, course)
                .await
                .map_err(db_err)?;
            if let Some(template) = bp.full_master_template_id {
                locked = rows::master_content_tag_restrictions_by_template(pool, template)
                    .await
                    .map_err(db_err)?
                    .iter()
                    .any(|(t, i, r)| {
                        t == ty && *i == id && ops_modules::restrictions_has_any_lock(r.as_deref())
                    });
            } else if let (Some(template), Some(key)) = (
                bp.child_master_template_id,
                migration.filter(|s| !s.is_empty()),
            ) {
                locked = rows::master_content_tag_restrictions_by_migration(pool, template, &[key])
                    .await
                    .map_err(db_err)?
                    .iter()
                    .any(|(_, r)| ops_modules::restrictions_has_any_lock(r.as_deref()));
            }
        }
        a["isLockedByMasterCourse"] = json!(locked);
    }
    if wants("canManageAssignTo") && kind != "Discussion" {
        a["canManageAssignTo"] = json!(
            kind == "Page"
                && super::super::super::node_context::page_grants(req, id, "manage_assign_to")
                    .await?
        );
    }
    if kind == "Folder"
        && wants("parentFolder")
        && let Some(fid) = a["parentFolderId"].as_str().and_then(|s| s.parse().ok())
    {
        a["parentFolder"] = folder(req, fid).await?;
    }
    if wants("modules")
        && let Some(ty) = a["type"].as_str()
    {
        let ids = rows::content_module_ids(pool, ty, id)
            .await
            .map_err(db_err)?;
        let mut ms = modules::context_modules_by_ids(pool, &ids)
            .await
            .map_err(db_err)?;
        ms.sort_by_key(|m| m.position);
        a["modules"] = Value::Array(ms.iter().map(objects::module_fields).collect());
    }
    Ok(a)
}

async fn folder(req: &GqlRequest, id: i64) -> Result<Value, Fallback> {
    let mut attrs = objects::folder(req, id).await?;
    if let Some(m) = attrs.as_object_mut() {
        m.extend(reference("Folder", id).as_object().unwrap().clone());
    }
    Ok(attrs)
}

pub(super) fn bank_comment(user: i64, row: canvas_db::graphql_people::BankComment) -> Value {
    json!({
        "__typename":"CommentBankItem","id":helpers::encode_relay_id("CommentBankItem",row.id),
        "_id":row.id.to_string(),"comment":row.comment,"courseId":row.course_id.to_string(),
        "userId":user.to_string(),"assignmentId":row.assignment_id.map(|i|i.to_string()),
        "createdAt":helpers::iso8601(row.created_at),"updatedAt":helpers::iso8601(row.updated_at)
    })
}
