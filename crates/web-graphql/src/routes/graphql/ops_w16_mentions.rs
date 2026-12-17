//! Wave 16/21: `GetMentionableUsers`
//! (`ui/shared/rce/plugins/canvas_mentions/.../graphql/Queries.js`).
//!
//! `MentionableUserLoader` runs `MessageableUser::Calculator#search_in_context_scope`
//! on the discussion topic, which narrows the scope via `address_book_context_for`,
//! filters by `discussion.visible_for?(u)`, and reads `MessageableUser.where(id: visible_ids)`
//! with no ORDER BY, `LIMIT 20 OFFSET <after>`.
use super::raised::db_err;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use canvas_db::graphql_discussions as ddb;
use canvas_db::graphql_reads as rdb;
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::{CourseId, UserId};
use serde_json::{Map, Value, json};

use super::doc::doc_hash;
use super::helpers::{
    data_response, encode_cursor, encode_relay_id, field_path_pos, invalid_input_message,
    relay_id_invalid_input, var_id, var_str,
};
use super::ops_discussions::discussion_node;
use super::variables::{invalid, required_variable};
use super::{GqlRequest, Outcome, flag_env};
use crate::api::Fallback;
use crate::policy_flags::PolicyFlags;
use crate::routes::inbox::address_book::AddressBook;

const DOC: &str = include_str!("docs/get_mentionable_users.graphql");

/// Registers this module's documents with `doc::doc_hash`.
pub(super) fn warm() {
    hash();
}

fn hash() -> &'static str {
    static H: OnceLock<String> = OnceLock::new();
    H.get_or_init(|| doc_hash(DOC))
}

pub(super) fn lookup(req: super::Operation) -> Option<super::Resolver> {
    if req.op_name != "GetMentionableUsers" || req.doc_hash != hash() {
        return None;
    }
    Some(resolver!(mentionable))
}

/// Ruby `Base64.urlsafe_decode64(s).to_i`, clamped to `>= 0`.
fn decode_cursor_offset(raw: &str) -> usize {
    let mut s: String = raw
        .chars()
        .map(|c| match c {
            '-' => '+',
            '_' => '/',
            c => c,
        })
        .collect();
    while s.len() % 4 != 0 {
        s.push('=');
    }
    let Ok(bytes) = STANDARD.decode(&s) else {
        return 0;
    };
    let text = String::from_utf8_lossy(&bytes);
    let trimmed = text.trim_start();
    let (neg, rest) = if let Some(r) = trimmed.strip_prefix('-') {
        (true, r)
    } else if let Some(r) = trimmed.strip_prefix('+') {
        (false, r)
    } else {
        (false, trimmed)
    };
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if neg || digits.is_empty() {
        return 0;
    }
    digits.parse::<usize>().unwrap_or(0)
}

/// `String#inspect` fallback for non-ASCII strings so `Invalid input` never falls back.
fn ruby_inspect_any(s: &str) -> String {
    if let Some(asc) = super::helpers::ruby_inspect(s) {
        return asc;
    }
    let mut out = String::from("\"");
    let chars: Vec<char> = s.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '#' if matches!(chars.get(i + 1), Some('{' | '$' | '@')) => out.push_str("\\#"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\u{:04X}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn after_invalid_input(req: &GqlRequest, topic_id: i64, raw: &str) -> Outcome {
    let msg = invalid_input_message(raw).unwrap_or_else(|| format!("Invalid input: {}", ruby_inspect_any(raw)));
    let doc = req.incoming_query.as_deref().unwrap_or(&req.raw_query);
    let paths: &[&[&str]] = &[
        &["legacyNode", "mentionableUsersConnection", "nodes"],
        &["legacyNode", "mentionableUsersConnection", "pageInfo", "endCursor"],
        &["legacyNode", "mentionableUsersConnection", "pageInfo", "hasNextPage"],
    ];
    let mut errors = Vec::new();
    for path in paths {
        if let Some((line, column)) = field_path_pos(doc, path) {
            errors.push(json!({
                "message": msg,
                "locations": [{"line": line, "column": column}],
                "path": path,
            }));
        }
    }
    let mut node = Map::new();
    node.insert("id".into(), json!(encode_relay_id("Discussion", topic_id)));
    node.insert("mentionableUsersConnection".into(), Value::Null);
    node.insert("__typename".into(), json!("Discussion"));
    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(node));
    Ok(req.call.json(json!({ "errors": errors, "data": data })))
}

enum SectionVis {
    All,
    Sections(Vec<i64>),
}

/// `Course#course_section_visibility(user)` from preloaded enrollment rows + policy rights.
fn course_section_visibility(
    enrs: &[(i64, String, bool)],
    has_read_roster: bool,
    has_admin: bool,
) -> SectionVis {
    let limited = !enrs.is_empty() && enrs.iter().all(|(_, _, lim)| *lim);
    let is_restricted = !(has_read_roster || has_admin);
    let is_sections = !is_restricted && limited && has_admin;
    let all_student_obs = !enrs.is_empty()
        && enrs.iter().all(|(_, ty, _)| {
            matches!(
                ty.as_str(),
                "StudentEnrollment" | "StudentViewEnrollment" | "ObserverEnrollment"
            )
        });
    if is_restricted || is_sections || all_student_obs {
        let mut sids: Vec<i64> = enrs.iter().map(|(sid, _, _)| *sid).collect();
        sids.sort_unstable();
        SectionVis::Sections(sids)
    } else {
        SectionVis::All
    }
}

async fn mentionable_user_ids(
    req: &GqlRequest,
    topic: &ddb::DiscussionTopicFullRow,
) -> Result<Vec<i64>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let me = req.user_id;
    let now = req.call.ctx.clock.now_naive();

    // Load topic/assignment overrides, module overrides, and section visibilities.
    let (course_id_opt, group_id_opt) = match topic.context_type.as_str() {
        "Course" => (Some(topic.context_id), None),
        "Group" => {
            let g = ddb::find_group_context(pool, topic.context_id)
                .await
                .map_err(db_err)?;
            let cid = g
                .as_ref()
                .filter(|g| g.context_type == "Course")
                .map(|g| g.context_id);
            (cid, Some(topic.context_id))
        }
        _ => (None, None),
    };

    let assignment = match topic.assignment_id {
        Some(aid) => ddb::find_assignment_for_discussion(pool, aid)
            .await
            .map_err(db_err)?,
        None => None,
    };
    let raw_ovs = if let Some(ref a) = assignment {
        ddb::active_overrides_for_assignments(pool, &[a.id])
            .await
            .map_err(db_err)?
    } else {
        ddb::active_overrides_for_topic(pool, topic.id)
            .await
            .map_err(db_err)?
    };
    let (mod_ids, mods_without_ov, _) = if let Some(ref a) = assignment {
        ddb::assignment_module_ids_without_overrides(pool, a.id, topic.id)
            .await
            .map_err(db_err)?
    } else {
        ddb::topic_module_ids_without_overrides(pool, topic.id)
            .await
            .map_err(db_err)?
    };
    let mod_ovs = if !mod_ids.is_empty() && !mods_without_ov {
        ddb::active_overrides_for_modules(pool, &mod_ids)
            .await
            .map_err(db_err)?
    } else {
        Vec::new()
    };
    let mut all_ovs = raw_ovs.clone();
    all_ovs.extend(mod_ovs.iter().cloned());

    let sec_vis_ids = if topic.is_section_specific {
        rdb::topic_section_visibility_ids(pool, topic.id)
            .await
            .map_err(db_err)?
    } else {
        Vec::new()
    };

    // 1. Narrow candidates via `DiscussionTopic#address_book_context_for(me)` +
    //    `MessageableUser::Calculator#messageable_users_in_discussion_scope`.
    let mut candidate_ids: Vec<i64> = Vec::new();
    match (course_id_opt, group_id_opt) {
        (Some(cid), None) => {
            let mut ab = AddressBook::load(&req.call, me, &[cid], &[]).await?;
            // `DiscussionTopic#address_book_context_for`: checks `self.only_visible_to_overrides`
            // (not `assignment.only_visible_to_overrides`).
            let only_ov = topic.only_visible_to_overrides;
            let all_section_ovs = !all_ovs.is_empty()
                && all_ovs.iter().all(|o| o.set_type == "CourseSection");

            let target_sections: Option<Vec<i64>> = if only_ov && all_section_ovs {
                let ov_sids: Vec<i64> = all_ovs.iter().filter_map(|o| o.set_id).collect();
                Some(ov_sids)
            } else if topic.is_section_specific {
                Some(sec_vis_ids.clone())
            } else {
                None
            };

            if let Some(want_sids) = target_sections {
                // Compute `course_section_visibility(me)`
                let me_enrs = rdb::user_active_section_ids(pool, cid, &[me])
                    .await
                    .map_err(db_err)?;
                let me_rows: Vec<(i64, String, bool)> = me_enrs
                    .into_iter()
                    .map(|(_, sid, ty, lim)| (sid, ty, lim))
                    .collect();
                let scope = GroupScope {
                    users: vec![UserId(me)],
                    courses: vec![CourseId(cid)],
                    ..Default::default()
                };
                let facts = load_groups(pool, &scope).await.map_err(db_err)?;
                let env = flag_env(&req.call).await?;
                let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
                let (has_rr, has_adm) = flags
                    .settle(&env, |f| {
                        let p = Policy::new(&facts, f, now);
                        let c = &facts.courses[&CourseId(cid)];
                        let u = Some(UserId(me));
                        let rr = p.grants(c, u, "read_roster");
                        let adm = [
                            "read_as_admin",
                            "view_all_grades",
                            "manage_grades",
                            "manage_students",
                            "allow_course_admin_actions",
                        ]
                        .iter()
                        .any(|r| p.grants(c, u, r));
                        (rr, adm)
                    })
                    .await
                    .map_err(db_err)?;
                let sids: Vec<i64> = match course_section_visibility(&me_rows, has_rr, has_adm) {
                    SectionVis::All => want_sids,
                    SectionVis::Sections(vis) => want_sids
                        .into_iter()
                        .filter(|s| vis.contains(s))
                        .collect(),
                };
                for sid in sids {
                    for e in ab
                        .users_in_context(pool, &format!("section_{sid}"), false, true, true, false)
                        .await?
                    {
                        candidate_ids.push(e.user.id);
                    }
                }
            } else {
                for e in ab
                    .users_in_context(pool, &format!("course_{cid}"), false, true, true, false)
                    .await?
                {
                    candidate_ids.push(e.user.id);
                }
            }
        }
        (cid_opt, Some(gid)) => {
            let cids: Vec<i64> = cid_opt.into_iter().collect();
            let mut ab = AddressBook::load(&req.call, me, &cids, &[gid]).await?;
            for e in ab
                .users_in_context(pool, &format!("group_{gid}"), false, true, true, false)
                .await?
            {
                candidate_ids.push(e.user.id);
            }
            // `show_teachers: true` in `messageable_users_in_group_scope`: add course teachers/TAs
            // when the viewer can see the group in its course.
            if let Some(cid) = cid_opt {
                if !candidate_ids.is_empty()
                    || ab
                        .users_in_context(pool, &format!("course_{cid}"), false, true, true, false)
                        .await
                        .is_ok_and(|v| !v.is_empty())
                {
                    let staff = rdb::course_teacher_ta_user_ids(pool, cid)
                        .await
                        .map_err(db_err)?;
                    candidate_ids.extend(staff);
                }
            }
        }
        (None, None) => return Ok(Vec::new()),
    }

    candidate_ids.sort_unstable();
    candidate_ids.dedup();
    if candidate_ids.is_empty() {
        return Ok(Vec::new());
    }

    // 2. Filter by `discussion.visible_for?(u)` for every candidate user.
    let scope = GroupScope {
        users: candidate_ids.iter().copied().map(UserId).collect(),
        courses: course_id_opt.into_iter().map(CourseId).collect(),
        groups: group_id_opt.into_iter().collect(),
        ..Default::default()
    };
    let facts = load_groups(pool, &scope).await.map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);

    let enrs_by_user: HashMap<i64, Vec<(i64, String, bool)>> = if let Some(cid) = course_id_opt {
        let rows = rdb::user_active_section_ids(pool, cid, &candidate_ids)
            .await
            .map_err(db_err)?;
        let mut map: HashMap<i64, Vec<(i64, String, bool)>> = HashMap::new();
        for (uid, sid, ty, lim) in rows {
            map.entry(uid).or_default().push((sid, ty, lim));
        }
        map
    } else {
        HashMap::new()
    };

    let groups_by_user: HashMap<i64, HashSet<i64>> = {
        let needs_groups = all_ovs
            .iter()
            .any(|o| matches!(o.set_type.as_str(), "Group" | "Noop"));
        if needs_groups {
            let rows = rdb::user_active_group_ids(pool, &candidate_ids)
                .await
                .map_err(db_err)?;
            let mut map: HashMap<i64, HashSet<i64>> = HashMap::new();
            for (uid, gid) in rows {
                map.entry(uid).or_default().insert(gid);
            }
            map
        } else {
            HashMap::new()
        }
    };

    let adhoc_ov_ids: Vec<i64> = all_ovs
        .iter()
        .filter(|o| o.set_type == "ADHOC")
        .map(|o| o.id)
        .collect();
    let adhoc_students: HashMap<i64, Vec<i64>> = if adhoc_ov_ids.is_empty() {
        HashMap::new()
    } else {
        ddb::override_student_ids(pool, &adhoc_ov_ids)
            .await
            .map_err(db_err)?
    };

    let is_ann = topic.is_announcement();
    let published = topic.workflow_state != "unpublished"
        && !(topic.workflow_state == "post_delayed" && is_ann);
    let only_ov = if let Some(ref a) = assignment {
        a.only_visible_to_overrides
    } else {
        topic.only_visible_to_overrides
    };
    let has_course_ov = raw_ovs.iter().any(|o| o.set_type == "Course");
    let visible_to_everyone = has_course_ov
        || (!only_ov && (mod_ids.is_empty() || mods_without_ov));
    let topic_section_ovs: Vec<i64> = raw_ovs
        .iter()
        .filter(|o| o.set_type == "CourseSection")
        .filter_map(|o| o.set_id)
        .collect();

    let user_matches_ov = |uid: i64, ov: &ddb::AssignmentOverrideFullRow| -> bool {
        if ov.unassign_item {
            return false;
        }
        match ov.set_type.as_str() {
            "Course" => true,
            "CourseSection" => ov.set_id.is_some_and(|sid| {
                enrs_by_user
                    .get(&uid)
                    .is_some_and(|es| es.iter().any(|(s, _, _)| *s == sid))
            }),
            "Group" | "Noop" => ov.set_id.is_some_and(|gid| {
                groups_by_user
                    .get(&uid)
                    .is_some_and(|gs| gs.contains(&gid))
            }),
            "ADHOC" => adhoc_students
                .get(&ov.id)
                .is_some_and(|us| us.contains(&uid)),
            _ => false,
        }
    };

    let visible: Vec<i64> = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let mut out = Vec::new();
            for &uid in &candidate_ids {
                // `next true if user && user.id == user_id`
                if topic.user_id == Some(uid) {
                    out.push(uid);
                    continue;
                }
                let u = Some(UserId(uid));
                let read_right = if is_ann { "read_announcements" } else { "read_forum" };
                let (can_read, is_admin) = if let Some(gid) = group_id_opt {
                    let Some(g) = facts.group_facts.groups.get(&gid) else {
                        continue;
                    };
                    (
                        p.grants(g, u, read_right),
                        p.grants(g, u, "manage") || p.grants(g, u, "read_as_admin"),
                    )
                } else if let Some(cid) = course_id_opt {
                    let Some(c) = facts.courses.get(&CourseId(cid)) else {
                        continue;
                    };
                    (
                        p.grants(c, u, read_right),
                        p.grants(c, u, "manage") || p.grants(c, u, "read_as_admin"),
                    )
                } else {
                    continue;
                };
                if !can_read {
                    continue;
                }

                if let Some(cid) = course_id_opt.filter(|_| group_id_opt.is_none()) {
                    let c = &facts.courses[&CourseId(cid)];
                    let u_enrs = enrs_by_user.get(&uid).map(Vec::as_slice).unwrap_or(&[]);
                    let has_rr = p.grants(c, u, "read_roster");
                    let has_adm = [
                        "read_as_admin",
                        "view_all_grades",
                        "manage_grades",
                        "manage_students",
                        "allow_course_admin_actions",
                    ]
                    .iter()
                    .any(|r| p.grants(c, u, r));
                    let sec_vis = course_section_visibility(u_enrs, has_rr, has_adm);

                    if topic.is_section_specific {
                        if let SectionVis::Sections(ref vis) = sec_vis {
                            if !vis.iter().any(|s| sec_vis_ids.contains(s)) {
                                continue;
                            }
                        }
                    }
                    let is_instructor = u_enrs.iter().any(|(_, ty, _)| {
                        matches!(ty.as_str(), "TeacherEnrollment" | "TaEnrollment")
                    });
                    if !visible_to_everyone && is_instructor && !topic_section_ovs.is_empty() {
                        if let SectionVis::Sections(ref vis) = sec_vis {
                            if !vis.iter().any(|s| topic_section_ovs.contains(s)) {
                                continue;
                            }
                        }
                    }
                }

                if is_admin {
                    out.push(uid);
                    continue;
                }

                if assignment.is_some() || !is_ann {
                    if !visible_to_everyone && !all_ovs.iter().any(|o| user_matches_ov(uid, o)) {
                        continue;
                    }
                }
                if !published {
                    continue;
                }
                if is_ann {
                    if topic.lock_at.is_some_and(|la| now > la) {
                        continue;
                    }
                    if topic.unlock_at.is_some_and(|ua| ua > now) {
                        continue;
                    }
                }
                out.push(uid);
            }
            out
        })
        .await
        .map_err(db_err)?;

    Ok(visible)
}

async fn mentionable(req: &GqlRequest) -> Outcome {
    let pool = req.call.ctx.app.db.default_pool();
    let Some(raw) = var_id(&req.variables, "discussionTopicId") else {
        return required_variable(req, "discussionTopicId");
    };
    let Some(search_term) = var_str(&req.variables, "searchTerm") else {
        return required_variable(req, "searchTerm");
    };
    let after_raw: Option<&str> = match req.variables.get("after") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.as_str()),
        Some(_) => return invalid(req),
    };
    // `GraphQLNodeLoader` for a Discussion: the readable topic, as
    // `GetDiscussionQuery` loads it
    let Some(_) = discussion_node(req, &Map::new(), &raw, 1, true, false).await? else {
        let mut data = Map::new();
        data.insert("legacyNode".into(), Value::Null);
        return Ok(req.call.json(data_response(data)));
    };
    let topic_id = super::helpers::node_row_id(req, &raw, "Discussion", super::helpers::missing_discussion).await?;
    let topic = ddb::find_topic(pool, topic_id).await.map_err(db_err)?.ok_or(Fallback::NOT_FOUND)?;
    let connection = if topic.anonymous_state.is_some() {
        // `return nil if object.anonymous?`
        Value::Null
    } else {
        if let Some(a) = after_raw {
            if relay_id_invalid_input(a) {
                return after_invalid_input(req, topic_id, a);
            }
        }
        let offset = after_raw.map(decode_cursor_offset).unwrap_or(0);
        let ids = mentionable_user_ids(req, &topic).await?;
        let parts: Vec<&str> = search_term.trim().split_whitespace().collect();
        let (page, total) = rdb::messageable_users_page(pool, &ids, &parts, offset)
            .await
            .map_err(db_err)?;
        let has_next = total > offset + 20;
        let nodes: Vec<Value> = page
            .iter()
            .map(|u| {
                json!({
                    "id": encode_relay_id("MessageableUser", u.id),
                    "_id": u.id.to_string(),
                    "name": u.name,
                    "shortName": u.short_name.clone().or_else(|| u.name.clone()),
                    "__typename": "MessageableUser",
                })
            })
            .collect();
        let end = if page.is_empty() {
            Value::Null
        } else {
            json!(encode_cursor(offset + page.len()))
        };
        json!({
            "nodes": nodes,
            "pageInfo": {"endCursor": end, "hasNextPage": has_next, "__typename": "PageInfo"},
            "__typename": "MessageableUserConnection",
        })
    };
    let mut node = Map::new();
    node.insert("id".into(), json!(encode_relay_id("Discussion", topic_id)));
    node.insert("mentionableUsersConnection".into(), connection);
    node.insert("__typename".into(), json!("Discussion"));
    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(node));
    Ok(req.call.json(data_response(data)))
}
