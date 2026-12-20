//! Preferences and read-state mutations for inbox and grade summary clients.
pub(super) mod auto_grade;
mod comments;
mod completion;
mod create_draft;
mod create_module;
mod delete_topic;
mod feedback;
mod groups;
mod messages;
mod posting;
mod provisional;
mod score;
mod self_assessment;
mod thread;

use super::super::super::{GqlRequest, Outcome, helpers, variable_errors};
use super::{GValue, Map, Op, Sel, Value, settings};
use crate::api::{Fallback, raised::db_err};
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::graphql_rows::{self as rows, InboxPreferences};
use serde_json::json;
use std::collections::HashSet;

pub(super) fn inbox_fields(
    row: InboxPreferences,
    zone: &crate::routes::calendar::tz::CalTz,
) -> Value {
    json!({
        "__typename":"InboxSettings", "_id":row.id.to_string(), "userId":row.user_id,
        "useSignature":row.use_signature, "signature":row.signature, "useOutOfOffice":row.use_out_of_office,
        "outOfOfficeSubject":row.out_of_office_subject, "outOfOfficeMessage":row.out_of_office_message,
        "outOfOfficeFirstDate":row.out_of_office_first_date.map(|t|crate::time_parse::wide_oj_time(zone,t)),
        "outOfOfficeLastDate":row.out_of_office_last_date.map(|t|crate::time_parse::wide_oj_time(zone,t)),
        "createdAt":helpers::iso8601(row.created_at), "updatedAt":helpers::iso8601(row.updated_at),
    })
}

fn shape(field: &Sel) -> bool {
    let mut keys = HashSet::new();
    field.sub
        && field.children.iter().all(|c| {
            if !c.args.is_empty() || !keys.insert(&c.key) {
                return false;
            }
            match c.name.as_str() {
                "myInboxSettings" | "errors" | "speedGraderSettings" => shape(c),
                "outcomeCalculationMethod" | "outcomeProficiency" => {
                    super::outcomes::supported("Course", c)
                }
                "institutionalTag" | "institutionalTagCategory" | "institutionalTagAssociation" => {
                    super::tags::supported(c)
                }
                "learningOutcomeGroup" => {
                    c.sub && c.children.iter().all(super::outcome_groups::supported)
                }
                "allocationRules" | "allocationErrors" => shape(c),
                "assessor" | "assessee" => {
                    shape(c)
                        && c.children.iter().all(|s| {
                            matches!(s.name.as_str(), "__typename" | "_id" | "id" | "name")
                        })
                }
                "group" | "groupSet" => groups::supported(c),
                "provisionalGrade" => {
                    c.sub && c.children.iter().all(|k| {
                        k.args.is_empty() && !k.sub && matches!(
                            k.name.as_str(),
                            "__typename" | "_id" | "grade" | "score" | "final" | "selected" | "scorerAnonymousId"
                        )
                    })
                }
                "module" => {
                    c.sub && c.children.iter().all(|k| super::supported("Module", k))
                }
                "moduleItem" => {
                    c.sub && c.children.iter().all(|k| super::supported("ModuleItem", k))
                }
                "progress" => {
                    shape(c)
                        && c.children.iter().all(|k| {
                            matches!(
                                k.name.as_str(),
                                "__typename"
                                    | "id"
                                    | "_id"
                                    | "state"
                                    | "tag"
                                    | "completion"
                                    | "message"
                                    | "createdAt"
                                    | "updatedAt"
                            )
                        })
                }
                "sections" => {
                    shape(c)
                        && c.children.iter().all(|k| {
                            matches!(k.name.as_str(), "__typename" | "id" | "_id" | "name")
                        })
                }
                "assignment" => {
                    c.sub
                        && c.children
                            .iter()
                            .all(|k| !k.sub && super::supported("Assignment", k))
                }
                "submissionComment" => comments::supported(c),
                "standardGradeStatus" => shape(c),
                "postPolicy" => {
                    c.sub
                        && c.children.iter().all(|k| {
                            k.args.is_empty()
                                && match k.name.as_str() {
                                    "assignment" => k.sub,
                                    "course" => {
                                        shape(k)
                                            && k.children.iter().all(|x| {
                                                matches!(
                                                    x.name.as_str(),
                                                    "__typename" | "id" | "_id" | "name"
                                                )
                                            })
                                    }
                                    _ => !k.sub,
                                }
                        })
                }
                "submission" if field.name == "updateSubmissionGradeStatus" => {
                    shape(c)
                        && c.children.iter().all(|k| {
                            matches!(
                                k.name.as_str(),
                                "__typename"
                                    | "id"
                                    | "_id"
                                    | "userId"
                                    | "assignmentId"
                                    | "gradingStatus"
                                    | "customGradeStatus"
                                    | "latePolicyStatus"
                                    | "customGradeStatusId"
                                    | "excused"
                                    | "grade"
                                    | "score"
                                    | "attempt"
                                    | "gradeHidden"
                                    | "enteredGrade"
                                    | "state"
                                    | "sticker"
                                    | "submissionType"
                                    | "submissionStatus"
                                    | "submittedAt"
                                    | "deductedPoints"
                            )
                        })
                }
                "submission" if field.name == "updateSubmissionSticker" => {
                    shape(c)
                        && c.children.iter().all(|k| {
                            matches!(
                                k.name.as_str(),
                                "__typename" | "id" | "_id" | "sticker" | "anonymousId"
                            )
                        })
                }
                "submissionDraft" => create_draft::supported(c),
                "submission" | "discussionEntry" => c.sub,
                "submissions" => {
                    shape(c)
                        && c.children.iter().all(|s| {
                            matches!(
                                s.name.as_str(),
                                "__typename" | "id" | "_id" | "hasUnreadRubricAssessment"
                            )
                        })
                }
                "user" => {
                    shape(c)
                        && c.children.iter().all(|s| {
                            matches!(
                                s.name.as_str(),
                                "__typename"
                                    | "id"
                                    | "_id"
                                    | "name"
                                    | "shortName"
                                    | "avatarUrl"
                                    | "htmlUrl"
                                    | "courseRoles"
                                    | "pronouns"
                            )
                        })
                }
                _ => !c.sub,
            }
        })
}

pub(super) fn prepare(op: &Op, vars: &Map<String, Value>, field: &Sel) -> Option<Value> {
    let (ty, args): (&str, &[(&str, &str)]) = match field.name.as_str() {
        "upsertStandardGradeStatus" => (
            "UpsertStandardGradeStatusInput!",
            &[("id", "ID"), ("color", "String!"), ("name", "String!")],
        ),
        "updateGradebookGroupFilter" => (
            "UpdateGradebookGroupFilterInput!",
            &[
                ("anonymousId", "ID"),
                ("assignmentId", "ID!"),
                ("courseId", "ID!"),
            ],
        ),
        "setCoursePostPolicy" => (
            "SetCoursePostPolicyInput!",
            &[("courseId", "ID!"), ("postManually", "Boolean!")],
        ),
        "updateSubmissionGradeStatus" => (
            "UpdateSubmissionsGradeStatusInput!",
            &[
                ("submissionId", "ID!"),
                ("customGradeStatusId", "ID"),
                ("checkpointTag", "String"),
                ("latePolicyStatus", "String"),
            ],
        ),
        "updateSubmissionSticker" => (
            "UpdateSubmissionStickerInput!",
            &[
                ("assignmentId", "ID!"),
                ("anonymousId", "ID!"),
                ("sticker", "Sticker"),
            ],
        ),
        "createAllocationRule" | "updateAllocationRule" => {
            let (ty, id) = if field.name == "createAllocationRule" {
                ("CreateAllocationRuleInput!", "assignmentId")
            } else {
                ("UpdateAllocationRuleInput!", "ruleId")
            };
            return prepare_input(
                op,
                vars,
                field,
                ty,
                &[
                    (id, "ID!"),
                    ("appliesToAssessor", "Boolean"),
                    ("assessorIds", "[ID!]!"),
                    ("assesseeIds", "[ID!]!"),
                    ("mustReview", "Boolean"),
                    ("reciprocal", "Boolean"),
                    ("reviewPermitted", "Boolean"),
                ],
            );
        }
        "deleteAllocationRule" => ("DeleteAllocationRuleInput!", &[("ruleId", "ID!")]),
        "createOutcomeProficiency" => (
            "CreateOutcomeProficiencyInput!",
            &[
                ("contextType", "String!"),
                ("contextId", "ID!"),
                ("proficiencyRatings", "[OutcomeProficiencyRatingCreate!]!"),
            ],
        ),
        "updateOutcomeProficiency" => (
            "UpdateOutcomeProficiencyInput!",
            &[
                ("id", "ID!"),
                ("proficiencyRatings", "[OutcomeProficiencyRatingCreate!]"),
            ],
        ),
        "deleteOutcomeProficiency" => ("DeleteOutcomeProficiencyInput!", &[("id", "ID!")]),
        "createOutcomeCalculationMethod" => (
            "CreateOutcomeCalculationMethodInput!",
            &[
                ("contextType", "String!"),
                ("contextId", "ID!"),
                ("calculationMethod", "String!"),
                ("calculationInt", "Int"),
            ],
        ),
        "updateOutcomeCalculationMethod" => (
            "UpdateOutcomeCalculationMethodInput!",
            &[
                ("id", "ID!"),
                ("calculationMethod", "String"),
                ("calculationInt", "Int"),
            ],
        ),
        "deleteOutcomeCalculationMethod" => {
            ("DeleteOutcomeCalculationMethodInput!", &[("id", "ID!")])
        }
        "updateLearningOutcomeGroup" => (
            "UpdateLearningOutcomeGroupInput!",
            &[
                ("id", "ID!"),
                ("description", "String"),
                ("parentOutcomeGroupId", "ID"),
                ("title", "String"),
                ("vendorGuid", "String"),
            ],
        ),
        "deleteSubmissionDraft" => ("DeleteSubmissionDraftInput!", &[("submissionId", "ID!")]),
        "updateSubmissionStudentEnteredScore" => (
            "UpdateSubmissionStudentEnteredScoreInput!",
            &[("submissionId", "ID!"), ("enteredScore", "Float!")],
        ),
        "createSubmissionDraft" => (
            "CreateSubmissionDraftInput!",
            &[
                ("activeSubmissionType","DraftableSubmissionType!"), ("attempt","Int"), ("body","String"),
                ("externalToolId","ID"), ("fileIds","[ID!]"), ("ltiLaunchUrl","String"), ("mediaId","ID"),
                ("resourceLinkLookupUuid","String"), ("submissionId","ID!"), ("url","String"),
            ],
        ),
        "deleteDiscussionTopic" => ("DeleteDiscussionTopicInput!", &[("id", "ID!")]),
        "autoGradeSubmission" => ("AutoGradeSubmissionInput!", &[("submissionId", "ID!")]),
        "submitAutoGradeFeedback" => (
            "SubmitAutoGradeFeedbackInput!",
            &[
                ("comment", "String"),
                ("feedbackType", "AiFeedbackTypeEnum!"),
                ("responseId", "String!"),
                ("courseId", "ID!"),
            ],
        ),
        "createGroupInSet" => (
            "CreateGroupInSetInput!",
            &[("groupSetId", "ID!"), ("name", "String!"), ("nonCollaborative", "Boolean")],
        ),
        "createGroupSet" => (
            "CreateGroupSetInput!",
            &[
                ("contextId", "ID!"),
                ("contextType", "GroupSetContextType!"),
                ("name", "String!"),
                ("assignAsync", "Boolean"),
                ("assignUnassignedMembers", "Boolean"),
                ("autoLeaderType", "AutoLeaderType"),
                ("createGroupCount", "Int"),
                ("createGroupMemberCount", "Int"),
                ("enableAutoLeader", "Boolean"),
                ("enableSelfSignup", "Boolean"),
                ("groupBySection", "Boolean"),
                ("groupLimit", "Int"),
                ("nonCollaborative", "Boolean"),
                ("restrictSelfSignup", "Boolean"),
                ("selfSignup", "Boolean"),
            ],
        ),
        "setRubricSelfAssessment" => (
            "SetRubricSelfAssessmentInput!",
            &[("assignmentId", "ID!"), ("rubricSelfAssessmentEnabled", "Boolean!")],
        ),
        "selectProvisionalGrade" => (
            "SelectProvisionalGradeInput!",
            &[("assignmentId", "ID!"), ("provisionalGradeId", "ID!")],
        ),
        "createModule" => (
            "CreateModuleInput!",
            &[("courseId", "ID!"), ("name", "String!")],
        ),
        "setModuleItemCompletion" => (
            "SetModuleItemCompletionInput!",
            &[("done", "Boolean!"), ("itemId", "ID!"), ("moduleId", "ID!")],
        ),
        "updateDiscussionThreadReadState" => (
            "UpdateDiscussionThreadReadStateInput!",
            &[("discussionEntryId", "ID!"), ("read", "Boolean!")],
        ),
        "updateRubricAssessmentReadState" => (
            "UpdateRubricAssessmentReadStateInput!",
            &[("submissionIds", "[ID!]!")],
        ),
        "updateMyInboxSettings" => (
            "UpdateMyInboxSettingsInput!",
            &[
                ("useSignature", "Boolean!"),
                ("useOutOfOffice", "Boolean!"),
                ("signature", "String"),
                ("outOfOfficeSubject", "String"),
                ("outOfOfficeMessage", "String"),
                ("outOfOfficeFirstDate", "String"),
                ("outOfOfficeLastDate", "String"),
            ],
        ),
        "updateSpeedGraderSettings" => (
            "UpdateSpeedGraderSettingsInput!",
            &[("gradeByQuestion", "Boolean!")],
        ),
        "postAssignmentGrades" => (
            "PostAssignmentGradesInput!",
            &[
                ("assignmentId", "ID!"),
                ("sectionIds", "[ID!]"),
                ("gradedOnly", "Boolean"),
                ("onlyStudentIds", "[ID!]"),
                ("skipStudentIds", "[ID!]"),
            ],
        ),
        "hideAssignmentGrades" => (
            "HideAssignmentGradesInput!",
            &[
                ("assignmentId", "ID!"),
                ("sectionIds", "[ID!]"),
                ("onlyStudentIds", "[ID!]"),
                ("skipStudentIds", "[ID!]"),
            ],
        ),
        "postAssignmentGradesForSections" => (
            "PostAssignmentGradesForSectionsInput!",
            &[
                ("assignmentId", "ID!"),
                ("sectionIds", "[ID!]!"),
                ("gradedOnly", "Boolean"),
            ],
        ),
        "hideAssignmentGradesForSections" => (
            "HideAssignmentGradesForSectionsInput!",
            &[("assignmentId", "ID!"), ("sectionIds", "[ID!]!")],
        ),
        "deleteSubmissionComment" => (
            "DeleteSubmissionCommentInput!",
            &[("submissionCommentId", "ID!")],
        ),
        "postDraftSubmissionComment" => (
            "PostDraftSubmissionCommentInput!",
            &[("submissionCommentId", "ID!")],
        ),
        "deleteConversationMessages" => ("DeleteConversationMessagesInput!", &[("ids", "[ID!]!")]),
        "dismissAccountNotification" => (
            "DismissAccountNotificationInput!",
            &[("notificationId", "ID!")],
        ),
        "updateSplitScreenViewDeeplyNestedAlert" => (
            "UpdateSplitScreenViewDeeplyNestedAlertInput!",
            &[("splitScreenViewDeeplyNestedAlert", "Boolean!")],
        ),
        _ => super::tags::arguments(&field.name)?,
    };
    prepare_input(op, vars, field, ty, args)
}

fn prepare_input(
    op: &Op,
    vars: &Map<String, Value>,
    field: &Sel,
    ty: &str,
    args: &[(&str, &str)],
) -> Option<Value> {
    let [(key, input)] = field.args.as_slice() else {
        return None;
    };
    if key != "input" || !shape(field) {
        return None;
    }
    let GValue::Object(obj) = input else {
        return settings::input_value(op, vars, input, ty);
    };
    if obj
        .keys()
        .any(|key| !args.iter().any(|(name, _)| *name == key.as_str()))
    {
        return None;
    }
    let mut fields = Map::new();
    for &(key, ty) in args {
        if let Some(v) = obj.get(key) {
            let val = if !ty.ends_with('!')
                && let GValue::Variable(name) = v
                && op.vars.get(name.as_str())?.0 == format!("{ty}!")
            {
                settings::input_value(op, vars, v, &format!("{ty}!"))?
            } else {
                settings::input_value(op, vars, v, ty)?
            };
            // A missing nullable variable leaves its input member absent.
            // Explicit null, including a null default, is a supplied value.
            if !ty.ends_with('!')
                && let GValue::Variable(name) = v
                && !vars.contains_key(name.as_str())
                && op.vars.get(name.as_str())?.1.is_none()
            {
                continue;
            }
            fields.insert(key.into(), val);
        } else if ty.ends_with('!') {
            return None;
        }
    }
    Some(Value::Object(fields))
}

pub(super) async fn execute(req: &GqlRequest, op: &Op) -> Option<Outcome> {
    let mut field = None;
    let mut keys = HashSet::new();
    for root in &op.root {
        if !keys.insert(&root.key) {
            return None;
        }
        if root.name == "__typename" && !root.sub && root.args.is_empty() {
            continue;
        }
        if field.replace(root).is_some() {
            return None;
        }
    }
    let field = field?;
    let input = prepare(op, &req.variables, field)?;
    if field.name == "updateDiscussionThreadReadState" {
        return thread::execute(req, op, field, input).await;
    }
    if field.name == "updateSubmissionStudentEnteredScore" {
        return score::execute(req, op, field, input).await;
    }
    Some(apply(req, op, field, input).await)
}

pub(super) async fn localized(req: &GqlRequest, field: &Sel, message: &str) -> Outcome {
    let locale =
        crate::api::locale::infer(&req.call.ctx, crate::api::locale::Context::None).await?;
    settings::failure(req, field, &crate::i18n::t_inferred(&locale, message, &[]))
}

async fn apply(req: &GqlRequest, op: &Op, field: &Sel, input: Value) -> Outcome {
    if let Some(error) = variable_errors(&req.call, &req.raw_query, &req.variables).await? {
        return Ok(error);
    }
    let ctx = &req.call.ctx;
    let pool = ctx.app.db.default_pool();
    let now = ctx.clock.now_naive();
    let uid = req.user_id;
    let mut payload =
        json!({"__typename":super::super::field_type("Mutation",&field.name),"errors":null});
    let mut saved_scale = None;
    match field.name.as_str() {
        "postAssignmentGrades"
        | "hideAssignmentGrades"
        | "postAssignmentGradesForSections"
        | "hideAssignmentGradesForSections" => {
            if let Err(response) = posting::apply(req, field, input, &mut payload).await {
                return response;
            }
        }
        "deleteSubmissionComment" | "postDraftSubmissionComment" => {
            if let Err(response) = comments::apply(req, field, &input, &mut payload).await {
                return response;
            }
        }
        "createSubmissionDraft" => {
            if let Err(response) = create_draft::apply(req, op, field, input, &mut payload).await {
                return response;
            }
        }
        "deleteDiscussionTopic" => {
            if let Err(response) = delete_topic::apply(req, field, &input, &mut payload).await {
                return response;
            }
        }
        "autoGradeSubmission" => return auto_grade::apply(req, field, &input).await,
        "submitAutoGradeFeedback" => return feedback::submit(req, field, &input).await,
        "createGroupInSet" => {
            if let Err(response) = groups::create_group(req, field, input, &mut payload).await {
                return response;
            }
        }
        "createGroupSet" => {
            if let Err(response) = groups::create_set(req, field, input, &mut payload).await {
                return response;
            }
        }
        "setRubricSelfAssessment" => {
            if let Err(response) = self_assessment::apply(req, field, &input).await {
                return response;
            }
        }
        "selectProvisionalGrade" => {
            if let Err(response) = provisional::select(req, field, &input, &mut payload).await {
                return response;
            }
        }
        "createModule" => {
            if let Err(response) = create_module::apply(req, field, &input, &mut payload).await {
                return response;
            }
        }
        "setModuleItemCompletion" => {
            if let Err(response) = completion::apply(req, field, &input, &mut payload).await {
                return response;
            }
        }
        "deleteConversationMessages" => {
            if let Err(response) = messages::delete(req, field, &input, &mut payload).await {
                return response;
            }
        }
        "upsertStandardGradeStatus" => {
            if let Err(response) =
                super::grading_settings::standard(req, field, &input, &mut payload).await
            {
                return response;
            }
        }
        "updateGradebookGroupFilter" => {
            if let Err(response) =
                super::grading_settings::group_filter(req, field, &input, &mut payload).await
            {
                return response;
            }
        }
        "setCoursePostPolicy" => {
            if let Err(response) =
                super::grading_settings::policy(req, field, &input, &mut payload).await
            {
                return response;
            }
        }
        "updateSubmissionGradeStatus" => {
            if let Err(response) =
                super::grading_settings::status(req, field, &input, &mut payload).await
            {
                return response;
            }
        }
        "updateSubmissionSticker" => {
            if let Err(response) =
                super::grading_settings::sticker(req, field, &input, &mut payload).await
            {
                return response;
            }
        }
        "updateLearningOutcomeGroup" => {
            return super::outcome_groups::update(req, op, field, &input, payload).await;
        }
        "createAllocationRule" | "updateAllocationRule" | "deleteAllocationRule" => {
            let action = field.name.trim_end_matches("AllocationRule");
            return super::super::super::ops_w12_writes::allocation_rule(
                req,
                &field.key,
                action,
                &input,
                |mut value| {
                    value["__typename"] = payload["__typename"].clone();
                    let mut data = Map::new();
                    for f in &op.root {
                        data.insert(
                            f.key.clone(),
                            if f.name == "__typename" {
                                json!("Mutation")
                            } else {
                                settings::select(f, &value)
                            },
                        );
                    }
                    Ok(req.call.json(json!({"data":data})))
                },
            )
            .await;
        }
        "createOutcomeProficiency" | "updateOutcomeProficiency" | "deleteOutcomeProficiency" => {
            saved_scale =
                match super::outcomes::scale::apply(req, field, &input, &mut payload).await {
                    Ok(value) => value,
                    Err(response) => return response,
                };
        }
        "createOutcomeCalculationMethod"
        | "updateOutcomeCalculationMethod"
        | "deleteOutcomeCalculationMethod" => {
            if let Err(response) =
                super::outcomes::method::apply(req, field, &input, &mut payload).await
            {
                return response;
            }
        }
        "deleteSubmissionDraft" => {
            // write-safety-reset: this branch runs only for draft deletion.
            use super::super::super::ops_reads;
            use canvas_db::graphql_reads as reads;
            let raw = helpers::id_text(&input["submissionId"]);
            let id = match helpers::prepared_find_id(req, &raw, "Submission", &field.key) {
                Ok(id) => id,
                Err(response) => return response,
            };
            let Some(row) = reads::student_submission(pool, id)
                .await
                .map_err(db_err)?
                .filter(|row| row.workflow_state != "deleted")
            else {
                return settings::failure(req, field, "not found");
            };
            let Some(a) = reads::student_assignment(pool, row.assignment_id)
                .await
                .map_err(db_err)?
            else {
                return settings::failure(req, field, "not found");
            };
            if !ops_reads::submission_permission(req, a.context_id, a.id, &row, "submit")
                .await?
                .0
            {
                return settings::failure(req, field, "not found");
            }
            let ids = rows::delete_submission_drafts(pool, id)
                .await
                .map_err(db_err)?;
            if ids.is_empty() {
                return settings::failure(req, field, "no drafts found");
            }
            payload["submissionDraftIds"] =
                json!(ids.iter().map(i64::to_string).collect::<Vec<_>>());
        }
        "updateRubricAssessmentReadState" => {
            // write-safety-reset: draft deletion and read state are separate operations.
            use super::super::super::ops_w12_writes::{ReadItem, submission_state_payload};
            payload = match submission_state_payload(
                req,
                &field.key,
                input.get("submissionIds"),
                ReadItem::Rubric,
            )
            .await
            {
                Ok(body) => body,
                Err(response) => return response,
            };
        }
        "updateMyInboxSettings" => {
            // write-safety-reset: no other match arm ran before the inbox update.
            if !crate::routes::quizzes::common::site_admin_feature_enabled(
                &req.call,
                "inbox_settings",
            )
            .await?
            {
                return localized(req, field, "inbox settings feature is disabled").await;
            }
            let zone = crate::time_parse::request_zone(ctx).await?;
            let date = |key: &str| {
                input[key]
                    .as_str()
                    .and_then(|s| crate::time_parse::zone_parse(&zone, s, now).ok().flatten())
            };
            let change = rows::InboxChange {
                use_signature: input["useSignature"] == true,
                signature: input["signature"].as_str(),
                use_out_of_office: input["useOutOfOffice"] == true,
                first: date("outOfOfficeFirstDate"),
                last: date("outOfOfficeLastDate"),
                subject: input["outOfOfficeSubject"].as_str(),
                message: input["outOfOfficeMessage"].as_str(),
            };
            let row = rows::save_inbox_preferences(
                pool,
                ctx.domain_root_account.id,
                &uid.to_string(),
                change,
                now,
            )
            .await
            .map_err(db_err)?;
            payload["myInboxSettings"] = inbox_fields(row, &zone);
        }
        "dismissAccountNotification" => {
            // write-safety-reset: this arm cannot follow an inbox write.
            use crate::routes::accounts::notifications;
            let value = &input["notificationId"];
            let raw = value
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| value.to_string());
            let id = match helpers::prepare_relay_or_legacy_id(&raw, "AccountNotification") {
                helpers::Prepared::Id(key) => crate::api::find::where_id(&key),
                helpers::Prepared::WrongType => None,
                helpers::Prepared::InvalidInput => {
                    return settings::failure(
                        req,
                        field,
                        &format!(
                            "Invalid input: {}",
                            crate::api::raised::ruby_inspect_str(&raw)
                        ),
                    );
                }
            };
            let Some(id) = id else {
                return localized(req, field, "Notification not found").await;
            };
            if !rows::cast_id_exists(pool, "AccountNotification", id)
                .await
                .map_err(db_err)?
            {
                return localized(req, field, "Notification not found").await;
            }
            let mut ids = notifications::load_closed_notification_ids(pool, uid).await?;
            if !ids.contains(&id) {
                ids.push(id);
            }
            notifications::save_closed_notification_ids(pool, uid, &ids, now).await?;
        }
        "updateSpeedGraderSettings" => {
            // write-safety-reset: this arm runs only for the current user setting.
            // UserPolicy grants this right to the current user on themselves.
            let on = input["gradeByQuestion"] == true;
            save_user(
                req,
                "enable_speedgrader_grade_by_question",
                Yaml::Bool(on),
                false,
            )
            .await?;
            payload["speedGraderSettings"] =
                json!({"__typename":"SpeedGraderSettings","gradeByQuestion":on});
        }
        "updateSplitScreenViewDeeplyNestedAlert" => {
            // write-safety-reset: no other mutation ran before this match arm.
            if let Some(user) = field.children.iter().find(|s| s.name == "user") {
                let profile = canvas_db::users::profile(pool, uid)
                    .await
                    .map_err(db_err)?
                    .ok_or(Fallback::NOT_FOUND)?;
                let avatar = if user.children.iter().any(|s| s.name == "avatarUrl") {
                    let info = canvas_db::users::avatar_info(pool, uid)
                        .await
                        .map_err(db_err)?;
                    helpers::resolve_avatar_url(
                        req,
                        uid,
                        profile.avatar_image_url.as_deref(),
                        info.as_ref().and_then(|u| u.avatar_image_source.as_deref()),
                        info.as_ref().and_then(|u| u.avatar_state.as_deref()),
                        false,
                    )
                    .await?
                } else {
                    None
                };
                payload["user"] = json!({"__typename":"User","_id":uid.to_string(),"id":helpers::encode_relay_id("User",uid),
                    "name":profile.name,"shortName":profile.short_name(),"pronouns":profile.pronouns,
                    "avatarUrl":avatar,"htmlUrl":null,"courseRoles":null});
            }
            let value = Yaml::Str(input["splitScreenViewDeeplyNestedAlert"].to_string());
            save_user(req, "split_screen_view_deeply_nested_alert", value, true).await?;
        }
        _ => {
            // write-safety-reset: institutional tag operations have their own preflight.
            if let Err(response) = super::tags::apply(req, field, &input, &mut payload).await {
                return response;
            }
        }
    }
    let data: Map<String, Value> = op
        .root
        .iter()
        .map(|f| {
            let response = if f.name == "__typename" {
                json!("Mutation")
            } else {
                let mut value = settings::select(f, &payload);
                if !payload["submissionDraft"].is_null() {
                    for draft in f.children.iter().filter(|c| c.name=="submissionDraft") {
                        create_draft::project_body(req, op, draft, &payload["submissionDraft"], &mut value[&draft.key]);
                    }
                }
                if let Some(scale) = &saved_scale {
                    for item in f
                        .children
                        .iter()
                        .filter(|item| item.name == "outcomeProficiency")
                    {
                        value[&item.key] = super::outcomes::scale::selected(req, op, item, scale);
                    }
                }
                value
            };
            (f.key.clone(), response)
        })
        .collect();
    Ok(req.call.json(json!({"data":data})))
}

async fn save_user(
    req: &GqlRequest,
    key: &str,
    mut value: Yaml,
    external: bool,
) -> Result<(), Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let uid = req.user_id;
    let user = canvas_db::users::profile(pool, uid)
        .await
        .map_err(db_err)?
        .ok_or(Fallback::NOT_FOUND)?;
    let mut pairs = crate::routes::dashboard::decode_prefs_hash(user.preferences.as_deref())?;
    if external {
        canvas_db::accounts_ext_rows::upsert_user_preference_value(
            pool,
            uid,
            key,
            &yaml::encode(&value),
        )
        .await
        .map_err(Fallback::after_write)?;
        value = Yaml::Symbol("external".into());
    }
    if let Some((_, previous)) = pairs
        .iter_mut()
        .find(|(k, _)| matches!(k,Yaml::Symbol(s) if s==key))
    {
        if *previous == value {
            return Ok(());
        }
        *previous = value;
    } else {
        pairs.push((Yaml::Symbol(key.into()), value));
    }
    crate::routes::users::user_save::set_preferences(
        pool,
        uid,
        &yaml::encode(&Yaml::Hash(pairs)),
        req.call.ctx.clock.now_naive(),
    )
    .await
    .map_err(Fallback::after_write)
}
