//! People fields shared between node loaders and visible course lists.
use super::super::super::{ops_people, ops_w31_gradebook};
use super::{GqlRequest, Op, Sel, Value, argument, helpers, ops_reads, unported};
use crate::api::Fallback;
use crate::routes::{accounts::Perm, dashboard};
use canvas_db::{graphql_people as db, graphql_w31_gradebook as roster};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use helpers::{iso8601, opt_iso8601};
use serde_json::json;

mod work;

fn simple(sel: &Sel, fields: &[&str]) -> bool {
    sel.sub
        && sel.children.iter().all(|c| {
            !c.sub
                && c.args.is_empty()
                && (matches!(c.name.as_str(), "__typename" | "id" | "_id")
                    || fields.contains(&c.name.as_str()))
        })
}

fn connection(sel: &Sel, fields: &[&str]) -> bool {
    sel.args
        .iter()
        .all(|(k, _)| matches!(k.as_str(), "first" | "after" | "last" | "before"))
        && connection_fields(sel, |node| simple(node, fields))
}

fn connection_fields(sel: &Sel, valid: impl Fn(&Sel) -> bool) -> bool {
    sel.children.iter().all(|c| match c.name.as_str() {
        "nodes" => valid(c),
        "edges" => c.children.iter().all(|e| {
            matches!(e.name.as_str(), "cursor" | "__typename") || e.name == "node" && valid(e)
        }),
        "pageInfo" | "__typename" => true,
        _ => false,
    })
}

pub(super) fn supported(kind: &str, f: &Sel) -> bool {
    let n = f.name.as_str();
    let typename = f.sub && f.children.iter().all(|c| c.name == "__typename");
    match (kind, n) {
        ("User", "institutionalTagsConnection") => {
            return typename;
        }
        ("User", "enrollments") => return f.args.is_empty() && simple(f, &["type", "state"]),
        ("User", "enrollmentsConnection") => return connection(f, &["type", "state"]),
        ("User", "groupMemberships") => {
            return f.args.is_empty()
                && f.children.iter().all(|c| match c.name.as_str() {
                    "user" | "group" => simple(c, &[]),
                    "state" | "_id" | "__typename" | "createdAt" | "updatedAt" => !c.sub,
                    _ => false,
                });
        }
        ("User", "differentiationTagsConnection") => {
            return connection_fields(f, |n| simple(n, &["state"]));
        }
        ("User", "recipientsObservers") => return connection_fields(f, |n| simple(n, &["name"])),
        ("User", "commentBankItemsConnection") => return connection(f, &["comment", "userId", "courseId", "assignmentId", "createdAt", "updatedAt"]),
        ("User", "discussionParticipantsConnection") => return connection(f, &["workflowState", "read", "posted", "summaryEnabled", "hasUnreadPinnedEntry", "showPinnedEntries"]),
        ("User", "courseWorkSubmissionsConnection" | "viewableSubmissionsConnection") => return connection(f, &["assignmentId", "userId", "state"]),
        ("User", "conversationsConnection") => {
            return typename
                || f.args
                    .iter()
                    .all(|(k, _)| matches!(k.as_str(), "first" | "last" | "before" | "after"))
                    && connection_fields(f, |n| {
                        n.children.iter().all(|c| match c.name.as_str() {
                            "user" | "conversation" => simple(c, &[]),
                            "messages" => c.children.iter().all(|m| m.name == "__typename"),
                            "label" | "subscribed" | "updatedAt" | "workflowState" | "userId"
                            | "id" | "_id" | "__typename" => !c.sub,
                            _ => false,
                        })
                    });
        }
        ("User", "recipients") => {
            return typename
                || f.args.is_empty()
                    && f.children.iter().all(|c| match c.name.as_str() {
                        "contextsConnection" | "usersConnection" => connection(c, &["name"]),
                        "sendMessagesAll" | "__typename" => !c.sub,
                        _ => false,
                    });
        }
        // These depend on a surrounding course or assignment. The stock
        // CourseStudentAnalyticsLoader also resolves every user to nil.
        ("User", "courseProgression" | "peerReviewStatus" | "summaryAnalytics") => return f.sub,
        ("User", "groups") => return f.args.is_empty() && simple(f, &["name"]),
        ("User", "courseRoles" | "inboxLabels" | "totalRecipients") => {
            return !f.sub && f.args.is_empty();
        }
        ("User", "notificationPreferencesEnabled") => {
            return f.args.len() == 1 && f.args[0].0 == "contextType";
        }
        ("User", "notificationPreferences") => {
            return f.args.is_empty() && notification_supported(f);
        }
        ("User", "favoriteGroupsConnection") => return typename,
        ("User", "favoriteCoursesConnection") => return connection(f, &["name"]),
        ("User" | "Group", "activityStream") => {
            return f.args.is_empty()
                && f.children.iter().all(|c| {
                    c.name == "__typename"
                        || c.name == "summary"
                            && simple(c, &["count", "unreadCount", "type", "notificationCategory"])
                });
        }
        ("Term", "coursesConnection") => return connection(f, &["name"]),
        ("Group", "member") => {
            return simple(f, &["state"]) && f.args.len() == 1 && f.args[0].0 == "userId";
        }
        ("Section", "gradesPosted") if f.args.is_empty() => return !f.sub,
        ("Section", "gradesPresent" | "gradesPosted") => {
            return f.args.len() == 1 && f.args[0].0 == "assignmentId";
        }
        ("Conversation", "conversationMessagesConnection") => return message_connection(f),
        ("Conversation", "conversationParticipantsConnection") => {
            return connection(
                f,
                &[
                    "workflowState",
                    "subscribed",
                    "label",
                    "userId",
                    "updatedAt",
                ],
            );
        }
        (
            "Conversation",
            "canReply"
            | "contextId"
            | "contextType"
            | "subject"
            | "updatedAt"
            | "isPrivate"
            | "conversationMessagesCount"
            | "contextName"
            | "contextAssetString",
        ) => return !f.sub && f.args.is_empty(),
        ("Section", "students" | "allStudents") | ("GroupSet", "groupsConnection") => {
            return connection(f, &["name"]);
        }
        ("Group", "membersConnection") => return connection(f, &["state"]),
        _ => {}
    }
    if !f.args.is_empty() {
        return false;
    }
    if f.sub {
        return match (kind, n) {
            ("Enrollment", "user" | "associatedUser" | "course" | "section" | "role")
            | ("Group", "groupCategory")
            | ("GroupSet", "groups" | "currentGroup") => simple(f, &["name"]),
            _ => false,
        };
    }
    match kind {
        "User" => matches!(
            n,
            "firstName"
                | "lastName"
                | "name"
                | "shortName"
                | "sortableName"
                | "pronouns"
                | "uuid"
                | "createdAt"
                | "updatedAt"
                | "email"
                | "sisId"
                | "integrationId"
                | "loginId"
                | "htmlUrl"
                | "avatarUrl"
                | "discussionsSplitscreenView"
                | "widgetDashboardConfig"
        ),
        "Enrollment" => matches!(
            n,
            "userId"
                | "courseSectionId"
                | "state"
                | "enrollmentState"
                | "type"
                | "limitPrivilegesToCourseSection"
                | "endAt"
                | "startAt"
                | "sisImportId"
                | "sisSectionId"
                | "roleLabel"
                | "lastActivityAt"
                | "totalActivityTime"
                | "sisRole"
                | "uuid"
                | "htmlUrl"
                | "canBeRemoved"
                | "concluded"
                | "assetString"
                | "createdAt"
                | "updatedAt"
        ),
        "Section" => matches!(
            n,
            "name" | "userCount" | "sisId" | "createdAt" | "updatedAt"
        ),
        "Group" => matches!(
            n,
            "name"
                | "membersCount"
                | "nonCollaborative"
                | "state"
                | "canMessage"
                | "sisId"
                | "assetString"
                | "createdAt"
                | "updatedAt"
        ),
        "GroupSet" => matches!(
            n,
            "name"
                | "memberLimit"
                | "selfSignup"
                | "autoLeader"
                | "nonCollaborative"
                | "sisId"
                | "singleTag"
        ),
        _ => false,
    }
}

fn named(kind: &str, id: i64, name: Option<&str>) -> Value {
    json!({"__typename":kind,"id":helpers::encode_relay_id(kind,id),"_id":id.to_string(),"name":name})
}

pub(super) fn page_info<T>(
    kind: &str,
    count: usize,
    first: Option<&Value>,
    page: &helpers::ConnectionSlice<'_, T>,
) -> Value {
    let info_type = match kind {
        "User" | "Enrollment" | "Submission" | "SubmissionComment" | "CommentBankItem" | "DiscussionParticipant" | "InstitutionalTag" | "InstitutionalTagCategory" => {
            "TotalCountPageInfo"
        }
        _ => "PageInfo",
    };
    let size = first
        .and_then(Value::as_i64)
        .unwrap_or(helpers::DEFAULT_PAGE_SIZE as i64)
        .clamp(0, helpers::DEFAULT_MAX_PAGE_SIZE as i64) as usize;
    json!({"__typename":info_type,"totalCount":count,"totalNrOfPages":(size>0).then(||count.div_ceil(size)),
        "startCursor":page.start_cursor,"endCursor":page.end_cursor,
        "hasNextPage":page.has_next_page,"hasPreviousPage":page.has_previous_page})
}

pub(super) fn page(req: &GqlRequest, op: &Op, kind: &str, items: &[Value], f: &Sel) -> Value {
    let arg = |name: &str| {
        f.args
            .iter()
            .find(|(k, _)| k == name)
            .and_then(|(_, v)| argument(req, op, v))
    };
    let page = helpers::paginate_connection(
        items,
        arg("first").as_ref().and_then(Value::as_i64),
        arg("after").as_ref().and_then(Value::as_str),
        arg("last").as_ref().and_then(Value::as_i64),
        arg("before").as_ref().and_then(Value::as_str),
        helpers::DEFAULT_MAX_PAGE_SIZE,
    );
    let edges:Vec<_>=page.edges.iter().map(|(i,node)|json!({"__typename":format!("{kind}Edge"),"cursor":helpers::encode_cursor(*i),"node":node})).collect();
    json!({"__typename":format!("{kind}Connection"),"edges":edges,
        "nodes":page.edges.iter().map(|(_,node)|node).collect::<Vec<_>>(),
        "pageInfo":page_info(kind,items.len(),arg("first").as_ref(),&page)})
}

pub(super) async fn attributes(
    req: &GqlRequest,
    op: &Op,
    kind: &str,
    id: i64,
    sel: &Sel,
    course: Option<i64>,
) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let viewer = req.viewer_id().map(UserId);
    let me = UserId(req.user_id);
    let mut scope = GroupScope {
        users: vec![me],
        ..Default::default()
    };
    match kind {
        "User" => Box::pin(user(req, op, id, sel, course)).await,
        "Conversation" => Box::pin(conversation(req, op, id, sel)).await,
        "Term" => {
            let mut out = super::objects::attributes(req, kind, id, sel).await?;
            if let Some(root) = canvas_db::graphql_rows::node_context(pool, kind, id)
                .await?
                .and_then(|r| r.id)
            {
                scope.accounts.push(AccountId(root));
                let mut perm = Perm::load(&req.call, &scope).await?;
                if perm
                    .ask(|p| p.grants(p.account(AccountId(root)), viewer, "read_course_list"))
                    .await?
                {
                    let rows = db::term_courses(pool, id)
                        .await?
                        .into_iter()
                        .map(|(cid, name)| named("Course", cid, name.as_deref()))
                        .collect::<Vec<_>>();
                    for f in sel
                        .children
                        .iter()
                        .filter(|f| f.name == "coursesConnection")
                    {
                        out[&f.name] = page(req, op, "Course", &rows, f);
                    }
                }
            }
            Ok(out)
        }
        "Enrollment" => Box::pin(enrollment(req, id, course)).await,
        "Section" => {
            let Some(s) = db::section_node(pool, id).await? else {
                return Ok(Value::Null);
            };
            let (read, manage) =
                ops_reads::course_rights_pair(req, s.course_id, "read_sis", "manage_sis").await?;
            let mut out = json!({"name":s.name,"userCount":s.user_count,"sisId":s.sis_source_id.filter(|_|read||manage),"createdAt":iso8601(s.created_at),"updatedAt":iso8601(s.updated_at)});
            for f in &sel.children {
                // SectionType declares assignmentId optional, but its Ruby
                // resolver requires the keyword. Only a visible section fails.
                if f.name == "gradesPosted" && f.args.is_empty() {
                    return Err(Fallback::raised(
                        "GraphQL::Schema::Field::FieldImplementationFailed",
                        "Failed to call `:grades_posted` on Types::SectionType because the Ruby method params were incompatible with the GraphQL arguments:\n\n- `assignment_id:` is required by Ruby, but not by GraphQL. Consider `assignment_id: nil` instead, or making this argument required in GraphQL.\n caused by missing keyword: :assignment_id".into(),
                    ));
                }
                if matches!(f.name.as_str(), "gradesPosted" | "gradesPresent") {
                    let aid = id_arg(req, op, f, "assignmentId", "Assignment")?;
                    let (present, posted) = db::section_grades(pool, id, aid)
                        .await?
                        .ok_or(Fallback::NOT_FOUND)?;
                    out[&f.name] = json!(if f.name == "gradesPosted" {
                        posted
                    } else {
                        present
                    });
                }
                if matches!(f.name.as_str(), "students" | "allStudents") {
                    let users = db::section_students(pool, id, f.name == "allStudents")
                        .await?
                        .into_iter()
                        .map(|(uid, name)| named("User", uid, name.as_deref()))
                        .collect::<Vec<_>>();
                    out[&f.name] = page(req, op, "User", &users, f);
                }
            }
            Ok(out)
        }
        "Group" => {
            let Some(g) = db::group_node(pool, id).await? else {
                return Ok(Value::Null);
            };
            scope.groups.push(id);
            scope.accounts.push(AccountId(g.root_account_id));
            let mut perm = Perm::load(&req.call, &scope).await?;
            let (sis, message, roster) = perm
                .ask(|p| {
                    let has = |r| {
                        p.facts
                            .group_facts
                            .groups
                            .get(&id)
                            .is_some_and(|g| p.grants(g, viewer, r))
                    };
                    (
                        p.facts
                            .accounts
                            .get(&AccountId(g.root_account_id))
                            .is_some_and(|a| {
                                p.grants(a, viewer, "read_sis") || p.grants(a, viewer, "manage_sis")
                            }),
                        has("send_messages"),
                        has("read_roster"),
                    )
                })
                .await?;
            let mut out = json!({"name":g.name,"membersCount":g.members_count,"nonCollaborative":g.non_collaborative,"state":g.workflow_state,"canMessage":message,"sisId":g.sis_source_id.filter(|_|sis),"assetString":format!("group_{id}"),"createdAt":iso8601(g.created_at),"updatedAt":iso8601(g.updated_at)});
            for f in &sel.children {
                if f.name == "activityStream" {
                    out[&f.name] = stream(req, Some(("Group", id)), f).await?;
                }
                if f.name == "member" && roster {
                    let uid = id_arg(req, op, f, "userId", "User")?;
                    if let Some((mid, _, state)) = db::group_members(pool, id)
                        .await?
                        .into_iter()
                        .find(|m| m.1 == uid)
                    {
                        out[&f.name] = json!({"__typename":"GroupMembership","_id":mid.to_string(),"state":state});
                    }
                }
                if f.name == "membersConnection" && roster {
                    let members=db::group_members(pool,id).await?.into_iter().map(|(mid,_,state)|json!({"__typename":"GroupMembership","_id":mid.to_string(),"state":state})).collect::<Vec<_>>();
                    out[&f.name] = page(req, op, "GroupMembership", &members, f);
                }
                if f.name == "groupCategory"
                    && let Some(cid) = g.group_category_id
                    && super::super::super::node_context::visible(req, "GroupSet", cid).await?
                {
                    out[&f.name] = named("GroupSet", cid, g.category_name.as_deref());
                }
            }
            Ok(out)
        }
        "GroupSet" => {
            let Some(g) = db::group_set_node(pool, id).await? else {
                return Ok(Value::Null);
            };
            scope.accounts.push(AccountId(g.root_account_id));
            if g.context_type == "Course" {
                scope.courses.push(CourseId(g.context_id))
            } else {
                scope.accounts.push(AccountId(g.context_id))
            }
            let mut perm = Perm::load(&req.call, &scope).await?;
            let (sis, manage) = perm
                .ask(|p| {
                    let manage = [
                        "manage_groups_add",
                        "manage_groups_manage",
                        "manage_groups_delete",
                    ]
                    .iter()
                    .any(|r| match g.context_type.as_str() {
                        "Course" => p
                            .facts
                            .courses
                            .get(&CourseId(g.context_id))
                            .is_some_and(|c| p.grants(c, viewer, r)),
                        "Account" => p
                            .facts
                            .accounts
                            .get(&AccountId(g.context_id))
                            .is_some_and(|a| p.grants(a, viewer, r)),
                        _ => false,
                    });
                    (
                        p.facts
                            .accounts
                            .get(&AccountId(g.root_account_id))
                            .is_some_and(|a| {
                                p.grants(a, viewer, "read_sis") || p.grants(a, viewer, "manage_sis")
                            }),
                        manage,
                    )
                })
                .await?;
            let mut out = json!({"name":g.name,"memberLimit":g.group_limit,"selfSignup":g.self_signup.as_deref().unwrap_or("disabled"),"autoLeader":g.auto_leader,"nonCollaborative":g.non_collaborative,"sisId":g.sis_source_id.filter(|_|sis),"singleTag":g.single_tag});
            if sel.children.iter().any(|f| f.sub) {
                let rows = db::set_groups(pool, id, req.user_id).await?;
                let groups: Vec<_> = rows
                    .iter()
                    .map(|(gid, name, _)| named("Group", *gid, name.as_deref()))
                    .collect();
                out["currentGroup"] = rows
                    .iter()
                    .position(|r| r.2)
                    .map_or(Value::Null, |i| groups[i].clone());
                if manage {
                    if let Some(f) = sel.children.iter().find(|f| f.name == "groupsConnection") {
                        out[&f.name] = page(req, op, "Group", &groups, f);
                    }
                    out["groups"] = Value::Array(groups);
                }
            }
            Ok(out)
        }
        _ => Err(unported(sel)),
    }
}

async fn user(
    req: &GqlRequest,
    op: &Op,
    id: i64,
    sel: &Sel,
    course: Option<i64>,
) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let Some(u) = roster::roster_users(pool, &[id]).await?.pop() else {
        return Ok(Value::Null);
    };
    let Some(profile) = canvas_db::users::profile(pool, id).await? else {
        return Ok(Value::Null);
    };
    let root = req.call.ctx.domain_root_account.id;
    let viewer = req.viewer_id().map(UserId);
    let wants = |name: &str| sel.children.iter().any(|c| c.name == name);
    let mut perm = Perm::load(
        &req.call,
        &GroupScope {
            users: vec![UserId(req.user_id), UserId(id)],
            courses: course.map(CourseId).into_iter().collect(),
            ..Default::default()
        },
    )
    .await?;
    let (email, sis, login) = perm
        .ask(|p| {
            let in_course = |r| {
                course
                    .and_then(|cid| p.facts.courses.get(&CourseId(cid)))
                    .is_some_and(|c| p.grants(c, viewer, r))
            };
            let can = |r| {
                p.facts
                    .accounts
                    .get(&AccountId(root))
                    .is_some_and(|a| p.grants(a, viewer, r))
                    || if course.is_some() {
                        in_course(r)
                    } else {
                        p.facts
                            .users
                            .get(&UserId(id))
                            .is_some_and(|u| p.grants(u, viewer, r))
                    }
            };
            (
                can("read_email_addresses"),
                can("read_sis") || can("manage_sis"),
                in_course("view_user_logins"),
            )
        })
        .await?;
    let ps = if sis || login {
        roster::implicit_pseudonyms(pool, root, &[id]).await?.pop()
    } else {
        None
    };
    let email = if email && wants("email") {
        db::primary_emails_for_users(pool, &[id]).await?.remove(&id)
    } else {
        None
    };
    let avatar = if wants("avatarUrl") {
        ops_w31_gradebook::people::avatar_urls(req, &[&u])
            .await?
            .remove(&id)
            .flatten()
    } else {
        None
    };
    let (first, last, _) = canvas_serializers::user::name_parts(u.sortable_name.as_deref(), true);
    let prefs = dashboard::decode_prefs_hash(profile.preferences.as_deref())?;
    let split = dashboard::pref_hash_get(&prefs, "discussions_splitscreen_view").is_some_and(|v| {
        !matches!(
            v,
            canvas_core::yaml::Value::Nil | canvas_core::yaml::Value::Bool(false)
        )
    });
    let config = if wants("widgetDashboardConfig")
        && dashboard::pref_hash_get(&prefs, "widget_dashboard_config").is_some()
    {
        Some(
            Value::Object(
                dashboard::read_pref_map(pool, id, &prefs, "widget_dashboard_config").await?,
            )
            .to_string(),
        )
    } else {
        None
    };
    let mut out = json!({"firstName":first.unwrap_or_default(),"lastName":last.unwrap_or_default(),"name":u.name,"shortName":profile.short_name(),
        "sortableName":u.sortable_name,"pronouns":profile.pronouns,"uuid":profile.uuid,"createdAt":iso8601(u.created_at),"updatedAt":iso8601(db::user_updated_at(pool,id).await?),
        "email":email,"sisId":ps.as_ref().filter(|_|sis).and_then(|p|p.sis_user_id.as_ref()),"integrationId":ps.as_ref().filter(|_|sis).and_then(|p|p.integration_id.as_ref()),
        "loginId":ps.as_ref().filter(|_|login).map(|p|&p.unique_id),"htmlUrl":null,"avatarUrl":avatar,"discussionsSplitscreenView":split,"widgetDashboardConfig":config});
    let own = req.viewer_id() == Some(id);
    if own && wants("inboxLabels") {
        out["inboxLabels"] = dashboard::pref_hash_get(&prefs, "inbox_labels")
            .map(crate::api::raised::yaml_as_json)
            .transpose()?
            .unwrap_or(json!([]));
    }
    for f in &sel.children {
        let key = f.name.as_str();
        out[key] = match key {
            "institutionalTagsConnection" | "differentiationTagsConnection" => {
                user_tags(req, op, id, f).await?
            }
            "totalRecipients" if own => json!(0),
            "activityStream" if own => stream(req, None, f).await?,
            "notificationPreferences" => notification(req, id, f).await?,
            "groupMemberships" => {
                let mut groups = vec![];
                for (mid, gid, state, created, updated) in db::user_memberships(pool, id).await? {
                    if helpers::membership_visible(req, "Group", gid).await? {
                        groups.push(json!({"__typename":"GroupMembership","_id":mid.to_string(),"state":state,
                          "createdAt":iso8601(created),"updatedAt":iso8601(updated),
                          "group":named("Group",gid,None),"user":named("User",id,None)}));
                    }
                }
                Value::Array(groups)
            }
            "groups" if own => Value::Array(
                canvas_db::courses_rows::user_visible_groups(pool, id)
                    .await?
                    .into_iter()
                    .map(|(gid, name, _, _)| named("Group", gid, name.as_deref()))
                    .collect(),
            ),
            "enrollments" | "enrollmentsConnection" => user_enrollments(req, op, id, f).await?,
            "favoriteCoursesConnection" if own => {
                let (rows, _) =
                    dashboard::cards::menu_courses(&req.call.ctx, id, None, None).await?;
                let courses = rows
                    .iter()
                    .map(|r| named("Course", r.id, r.name.as_deref()))
                    .collect::<Vec<_>>();
                page(req, op, "Course", &courses, f)
            }
            "courseWorkSubmissionsConnection" => work::submissions(req, op, id, f).await?,
            "viewableSubmissionsConnection" if own => work::submissions(req, op, id, f).await?,
            "commentBankItemsConnection" if own => work::comments(req, op, id, f).await?,
            "conversationsConnection" if own => {
                conversations(req,op,f).await?
            }
            "discussionParticipantsConnection" if own => work::discussions(req, op, id, f).await?,
            "favoriteGroupsConnection" if own => json!({"__typename":"GroupConnection"}),
            "recipients" if own => recipients(req, op, f).await?,
            "recipientsObservers" if own => observers(req, op, f).await?,
            "courseProgression" if course.is_some() => return Err(unported(f)),
            _ => continue,
        };
    }
    Ok(out)
}

async fn conversations(req: &GqlRequest, op: &Op, f: &Sel) -> Result<Value, Fallback> {
    use canvas_db::{
        graphql_inbox_outcomes as gio,
        inbox_store::{self, ConversationScope, FilterMode},
    };
    let pool = req.call.ctx.app.db.default_pool();
    let rows = inbox_store::list_conversation_participants(
        pool,
        req.user_id,
        ConversationScope::Inbox,
        &[],
        FilterMode::And,
        false,
        None,
    )
    .await?;
    let hidden = gio::horizon_student_course_ids(pool, req.user_id).await?;
    let mut items = vec![];
    for p in rows {
        if p.tags
            .as_ref()
            .is_some_and(|tag| hidden.iter().any(|id| tag == &format!("course_{id}")))
        {
            continue;
        }
        let mut node = named("ConversationParticipant", p.id, None);
        node["workflowState"] = json!(p.workflow_state);
        node["userId"] = json!(p.user_id.to_string());
        node["label"] = json!(p.label);
        node["subscribed"] = json!(p.subscribed);
        node["updatedAt"] = opt_iso8601(p.updated_at);

        node["user"] = named("User", p.user_id, None);
        node["conversation"] = named("Conversation", p.conversation_id, None);
        node["messages"] = json!({"__typename":"ConversationMessageConnection"});
        items.push(node);
    }
    Ok(page(req, op, "ConversationParticipant", &items, f))
}

async fn observers(req: &GqlRequest, op: &Op, f: &Sel) -> Result<Value, Fallback> {
    let arg = |name: &str| {
        f.args
            .iter()
            .find(|(k, _)| k == name)
            .and_then(|(_, v)| argument(req, op, v))
    };
    let context = arg("contextCode");
    let Some(code) = context.as_ref().and_then(Value::as_str) else {
        return Ok(Value::Null);
    };
    let recipients = helpers::list_items(arg("recipientIds").as_ref())
        .iter()
        .map(|id| {
            id.as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| id.to_string())
        })
        .collect::<Vec<_>>();
    let Some(rows) = ops_reads::observer_recipients(req, code, &recipients).await? else {
        return Ok(Value::Null);
    };
    let items = rows
        .iter()
        .map(|u| named("MessageableUser", u.id, u.name.as_deref()))
        .collect::<Vec<_>>();
    Ok(page(req, op, "MessageableUser", &items, f))
}

async fn recipients(req: &GqlRequest, op: &Op, f: &Sel) -> Result<Value, Fallback> {
    let Some(mut result) =
        crate::routes::inbox::address_book::search_for_graphql(&req.call, req.user_id, None, None)
            .await?
    else {
        return Ok(Value::Null);
    };
    let mut out = json!({"__typename":"Recipients","sendMessagesAll":result.send_messages_all});
    for field in &f.children {
        match field.name.as_str() {
            "contextsConnection" => {
                for ctx in &mut result.contexts {
                    ctx["__typename"] = json!("MessageableContext");
                }
                out[&field.name] = page(req, op, "MessageableContext", &result.contexts, field);
            }
            "usersConnection" => {
                let items = result
                    .users
                    .iter()
                    .map(|u| named("MessageableUser", u.user.id, u.user.name.as_deref()))
                    .collect::<Vec<_>>();
                out[&field.name] = page(req, op, "MessageableUser", &items, field);
            }
            _ => {}
        }
    }
    Ok(out)
}

// Address book contexts use a bookmark collection with no per-edge cursor.
// GraphQL bubbles each missing non-null cursor to the nullable edge.
pub(super) fn context_errors(root: &Sel, field: &Sel, value: &mut Value, errors: &mut Vec<Value>) {
    for conn in field
        .children
        .iter()
        .filter(|c| c.name == "contextsConnection")
    {
        for edges in conn.children.iter().filter(|c| c.name == "edges") {
            let Some(cursor) = edges.children.iter().find(|c| c.name == "cursor") else {
                continue;
            };
            let Some(items) = value
                .get_mut(&conn.key)
                .and_then(|v| v.get_mut(&edges.key))
                .and_then(Value::as_array_mut)
            else {
                continue;
            };
            for (index, edge) in items.iter_mut().enumerate() {
                *edge = Value::Null;
                errors.push(json!({"message":"Cannot return null for non-nullable field MessageableContextEdge.cursor",
                    "locations":[{"line":cursor.pos.line,"column":cursor.pos.column}],
                    "path":[root.key,field.key,conn.key,edges.key,index,cursor.key]}));
            }
        }
    }
}

async fn enrollment(req: &GqlRequest, id: i64, course: Option<i64>) -> Result<Value, Fallback> {
    let Some(e) = db::enrollment_node(req.call.ctx.app.db.default_pool(), id).await? else {
        return Ok(Value::Null);
    };
    let me = req.viewer_id().map(UserId);
    let own = req.viewer_id() == Some(e.user_id);
    let mut perm = Perm::load(
        &req.call,
        &GroupScope {
            users: vec![UserId(req.user_id)],
            courses: vec![CourseId(e.course_id)],
            accounts: vec![AccountId(e.account_id), AccountId(e.root_account_id)],
            ..Default::default()
        },
    )
    .await?;
    let (sis, reports, remove) = perm
        .ask(|p| {
            let has = |r| {
                p.facts
                    .courses
                    .get(&CourseId(e.course_id))
                    .is_some_and(|c| p.grants(c, me, r))
            };
            let account = |a, r| {
                p.facts
                    .accounts
                    .get(&AccountId(a))
                    .is_some_and(|a| p.grants(a, me, r))
            };
            let sis = account(e.root_account_id, "manage_sis");
            let remove = if e.kind == "StudentViewEnrollment" {
                has("use_student_view")
            } else {
                let right = match e.kind.as_str() {
                    "TeacherEnrollment" => "remove_teacher_from_course",
                    "TaEnrollment" => "remove_ta_from_course",
                    "DesignerEnrollment" => "remove_designer_from_course",
                    "ObserverEnrollment" => "remove_observer_from_course",
                    _ => "remove_student_from_course",
                };
                has(right) && (!own || account(e.account_id, "allow_course_admin_actions"))
            };
            (
                sis,
                own || has("read_reports"),
                remove
                    && (e.sis_batch_id.is_none()
                        || sis
                        || account(e.root_account_id, "manage_account_settings")),
            )
        })
        .await?;
    let role = e.role_name.as_deref();
    let sis_role = role
        .filter(|r| !r.is_empty() && !e.built_in)
        .unwrap_or_else(|| ops_people::sis_type_for(&e.kind));
    let concluded = own.then(|| {
        e.restricted_end
            .map_or(e.workflow_state != "active", |end| {
                end < req.call.ctx.clock.now_naive()
            })
    });
    let locale =
        crate::api::locale::select(&req.call.ctx, crate::api::locale::Context::None).await?;
    Ok(
        json!({"userId":e.user_id.to_string(),"courseSectionId":e.course_section_id.to_string(),
        "user":named("User",e.user_id,e.user_name.as_deref()),"course":named("Course",e.course_id,e.course.as_deref()),
        "section":named("Section",e.course_section_id,e.section.as_deref()),"associatedUser":e.associated_user_id.map(|uid|named("User",uid,e.associated_name.as_deref())),
        "state":e.workflow_state,"enrollmentState":if e.deleted_context{"deleted"}else{&e.workflow_state},"type":e.kind,
        "limitPrivilegesToCourseSection":e.limit_privileges_to_course_section,"startAt":opt_iso8601(e.start_at),"endAt":opt_iso8601(e.end_at),
        "sisImportId":e.sis_batch_id.filter(|_|sis).map(|i|i.to_string()),"sisSectionId":null,
        "role":named("EnrollmentRole",e.role_id,role),"roleLabel":dashboard::role_label_in(locale,role),
        "lastActivityAt":opt_iso8601(e.last_activity_at.filter(|_|reports)),"totalActivityTime":reports.then_some(e.total_activity_time.unwrap_or(0)),
        "sisRole":sis_role,"uuid":e.uuid,"htmlUrl":course.map(|cid|format!("{}/courses/{cid}/users/{}",req.call.origin,e.user_id)),
        "canBeRemoved":course.map(|_|remove),"concluded":concluded,"assetString":format!("enrollment_{id}"),"createdAt":iso8601(e.created_at),"updatedAt":iso8601(e.updated_at)}),
    )
}

fn id_arg(req: &GqlRequest, op: &Op, f: &Sel, key: &str, kind: &str) -> Result<i64, Fallback> {
    let value = f
        .args
        .iter()
        .find(|(k, _)| k == key)
        .and_then(|(_, v)| argument(req, op, v))
        .ok_or_else(|| unported(f))?;
    let raw = value.to_string();
    helpers::parse_relay_or_legacy_id(value.as_str().unwrap_or(&raw), kind).map_err(|_| unported(f))
}

async fn stream(
    req: &GqlRequest,
    context: Option<(&str, i64)>,
    f: &Sel,
) -> Result<Value, Fallback> {
    let mut stream = json!({"__typename":"ActivityStream"});
    if f.children.iter().any(|c| c.name == "summary") {
        stream["summary"] = Value::Array(
            ops_w31_gradebook::dashboard::stream_summary_for(
                req.call.ctx.app.db.default_pool(),
                req.user_id,
                context,
            )
            .await?,
        );
    }
    Ok(stream)
}

async fn user_enrollments(req: &GqlRequest, op: &Op, id: i64, f: &Sel) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let root = req.call.ctx.domain_root_account.id;
    let conn = f.name == "enrollmentsConnection";
    let rows = db::user_enrollment_ids(pool, id, conn).await?;
    let viewer = UserId(req.user_id);
    let mut perm = Perm::load(
        &req.call,
        &GroupScope {
            users: vec![viewer, UserId(id)],
            enrollments: rows.iter().map(|e| e.0).collect(),
            ..Default::default()
        },
    )
    .await?;
    let permitted = if conn && req.user_id != id {
        roster::permitted_course_ids(pool, req.user_id, id).await?
    } else {
        vec![]
    };
    let ids = perm
        .ask(|p| {
            let manage = p.grants(p.account(AccountId(root)), Some(viewer), "manage_students");
            rows.iter()
                .filter(|(eid, cid, aid)| {
                    if id == req.user_id {
                        return true;
                    }
                    if conn {
                        return if manage {
                            *aid == root
                        } else {
                            permitted.contains(cid)
                        };
                    }
                    p.facts
                        .group_facts
                        .enrollments
                        .get(eid)
                        .is_some_and(|e| p.grants(e, Some(viewer), "read"))
                })
                .map(|e| e.0)
                .collect::<Vec<_>>()
        })
        .await?;
    let mut nodes = vec![];
    for eid in ids {
        let mut node = named("Enrollment", eid, None);
        let attrs = Box::pin(enrollment(req, eid, None)).await?;
        node["type"] = attrs["type"].clone();
        node["state"] = attrs["state"].clone();
        nodes.push(node);
    }
    Ok(if conn {
        page(req, op, "Enrollment", &nodes, f)
    } else {
        Value::Array(nodes)
    })
}

fn message_connection(f: &Sel) -> bool {
    let fields = ["body", "conversationId", "createdAt"];
    let valid = |s: &Sel| {
        s.children.iter().all(|c| match c.name.as_str() {
            "author" | "recipients" => simple(c, &["name", "shortName", "pronouns"]),
            "attachments" => simple(c, &["displayName"]),
            "attachmentsConnection" => connection(c, &["displayName"]),
            "mediaComment" => simple(c, &[]),
            n => !c.sub && (fields.contains(&n) || matches!(n, "_id" | "id" | "__typename")),
        })
    };
    f.args
        .iter()
        .all(|(k, _)| matches!(k.as_str(), "first" | "last" | "before" | "after"))
        && f.children.iter().all(|c| match c.name.as_str() {
            "nodes" => valid(c),
            "edges" => c.children.iter().all(|e| e.name != "node" || valid(e)),
            "pageInfo" | "__typename" => true,
            _ => false,
        })
}

async fn conversation(req: &GqlRequest, op: &Op, id: i64, sel: &Sel) -> Result<Value, Fallback> {
    use super::super::super::ops_inbox_outcomes as inbox;
    use canvas_db::{graphql_inbox_outcomes as gio, inbox_store};
    let pool = req.call.ctx.app.db.default_pool();
    let Some(c) = inbox_store::find_conversation(pool, id).await? else {
        return Ok(Value::Null);
    };
    let (name, asset) = inbox::resolve_conversation_context(pool, &c).await?;
    let parts = gio::conversation_participants_by_conversation_ids(pool, &[id]).await?;
    let ids: Vec<_> = parts.iter().map(|p| p.user_id).collect();
    let audience: Vec<_> = ids.iter().copied().filter(|u| *u != req.user_id).collect();
    let locked =
        inbox::replies_locked_for(&req.call, pool, &c, req.user_id, &audience, &ids).await?;
    let messages = gio::visible_messages_for_conversation(pool, req.user_id, id).await?;
    let mut out = json!({"contextId":c.context_id.map(|i|i.to_string()),"contextType":c.context_type,
        "contextName":name,"contextAssetString":asset,"subject":c.subject,"canReply":!locked,
        "isPrivate":c.private_hash.as_deref().is_some_and(|s|!s.is_empty()),"updatedAt":opt_iso8601(c.updated_at),
        "conversationMessagesCount":messages.len()});
    for f in &sel.children {
        if f.name == "conversationParticipantsConnection" {
            let items = parts
                .iter()
                .map(|p| {
                    let mut node = named("ConversationParticipant", p.id, None);
                    node["workflowState"] = json!(p.workflow_state);
                    node["userId"] = json!(p.user_id.to_string());
                    node["label"] = json!(p.label);
                    node["subscribed"] = json!(p.subscribed);
                    node["updatedAt"] = opt_iso8601(p.updated_at);
                    node
                })
                .collect::<Vec<_>>();
            out[&f.name] = page(req, op, "ConversationParticipant", &items, f);
        }
        if f.name == "conversationMessagesConnection" {
            let root = inbox_store::find_account(pool, req.call.ctx.domain_root_account.id)
                .await?
                .ok_or(Fallback::NOT_FOUND)?;
            let pronouns = canvas_policy::facts::Settings::parse(root.settings.as_deref())
                .truthy("can_add_pronouns");
            let mut items = inbox::build_message_nodes(
                req,
                pool,
                &messages.iter().collect::<Vec<_>>(),
                &root,
                pronouns,
                true,
            )
            .await?;
            for node in &mut items {
                node["conversationId"] = json!(id.to_string());
                for field in &f.children {
                    for child in field.children.iter().flat_map(|s| {
                        if s.name == "node" {
                            s.children.iter().collect()
                        } else {
                            vec![s]
                        }
                    }) {
                        if child.name == "attachmentsConnection" {
                            node["attachmentsConnection"] = page(
                                req,
                                op,
                                "File",
                                node["attachments"]
                                    .as_array()
                                    .map(Vec::as_slice)
                                    .unwrap_or_default(),
                                child,
                            );
                        }
                    }
                }
            }
            out[&f.name] = page(req, op, "ConversationMessage", &items, f);
        }
    }
    Ok(out)
}

fn notification_supported(f: &Sel) -> bool {
    f.children.iter().all(|c| {
        c.args.is_empty()
            && match c.name.as_str() {
                "__typename"
                | "sendObservedNamesInNotifications"
                | "readPrivacyNoticeDate"
                | "sendScoresInEmails" => !c.sub,
                "channels" => c.children.iter().all(|cc| {
                    cc.args.is_empty()
                        && match cc.name.as_str() {
                            "__typename" | "id" | "_id" | "path" | "pathType" | "createdAt"
                            | "updatedAt" => !cc.sub,
                            "notificationPolicies" => {
                                cc.children.iter().all(|p| match p.name.as_str() {
                                    "__typename"
                                    | "id"
                                    | "_id"
                                    | "frequency"
                                    | "communicationChannelId"
                                    | "createdAt"
                                    | "updatedAt" => !p.sub,
                                    "notification" => simple(p, &["name", "category"]),
                                    _ => false,
                                })
                            }
                            _ => false,
                        }
                }),
                _ => false,
            }
    })
}

async fn notification(req: &GqlRequest, id: i64, f: &Sel) -> Result<Value, Fallback> {
    let channels = f.children.iter().find(|c| c.name == "channels");
    let policies = channels.is_some_and(|c| {
        c.children
            .iter()
            .any(|cc| cc.name == "notificationPolicies")
    });
    super::super::super::ops_w16_notif::node_preferences(req, id, channels.is_some(), policies)
        .await
}

async fn user_tags(req: &GqlRequest, op: &Op, user: i64, field: &Sel) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let me = UserId(req.user_id);
    let mut scope = GroupScope {
        users: vec![me],
        ..Default::default()
    };
    if field.name == "institutionalTagsConnection" {
        let id = id_arg(req, op, field, "accountId", "Account")?;
        let Some(account) = canvas_db::accounts_rows::find_account(pool, id).await? else {
            return Ok(Value::Null);
        };
        if account.root_account_id != 0 {
            return Ok(Value::Null);
        }
        scope.accounts.push(AccountId(id));
        let mut perm = Perm::load(&req.call, &scope).await?;
        if !perm
            .feature_enabled_account(id, "institutional_tags")
            .await?
            || !perm
                .ask(|p| {
                    p.grants(
                        p.account(AccountId(id)),
                        Some(me),
                        "manage_institutional_tags_view",
                    )
                })
                .await?
        {
            return Ok(Value::Null);
        }
        return Ok(json!({"__typename":"InstitutionalTagConnection"}));
    }
    let id = id_arg(req, op, field, "courseId", "Course")?;
    scope.courses.push(CourseId(id));
    let mut perm = Perm::load(&req.call, &scope).await?;
    let visible = perm
        .ask(|p| {
            p.facts.courses.get(&CourseId(id)).is_some_and(|c| {
                p.inherited_setting(c.account, "allow_assign_to_differentiation_tags", false)
                    .0
                    && [
                        "manage_tags_add",
                        "manage_tags_manage",
                        "manage_tags_delete",
                    ]
                    .iter()
                    .any(|r| p.grants(c, Some(me), r))
            })
        })
        .await?;
    if !visible {
        return Ok(Value::Null);
    }
    let rows = db::user_differentiation_tags(pool, user, id).await?;
    if rows.is_empty() {
        return Ok(Value::Null);
    }
    let items = rows.iter().map(|(id,state)|json!({"__typename":"GroupMembership","_id":id.to_string(),"state":state})).collect::<Vec<_>>();
    Ok(page(req, op, "GroupMembership", &items, field))
}
