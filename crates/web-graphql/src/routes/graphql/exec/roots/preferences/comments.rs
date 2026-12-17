//! SpeedGrader deletes comments by relay or legacy ID, but publishes by
//! primary key. Both return the original comment object, even after destroy.
use super::super::super::super::ops_grading;
use super::*;
use crate::routes::submissions::files_and_comments::CommentAction;
use canvas_db::submissions_rows as sdb;

pub(super) fn supported(field: &Sel) -> bool {
    let mut keys = HashSet::new();
    field.sub
        && field.children.iter().all(|c| {
            if !c.args.is_empty() || !keys.insert(&c.key) {
                return false;
            }
            match c.name.as_str() {
                "author" => {
                    shape(c)
                        && c.children.iter().all(|k| {
                            matches!(
                                k.name.as_str(),
                                "__typename" | "id" | "_id" | "name" | "shortName"
                            )
                        })
                }
                "__typename" | "id" | "_id" | "comment" | "htmlComment" | "draft" | "read"
                | "attempt" | "createdAt" | "updatedAt" | "submissionId" | "mediaCommentId" => {
                    !c.sub
                }
                _ => false,
            }
        })
}

pub(super) async fn apply(
    req: &GqlRequest,
    field: &Sel,
    input: &Value,
    payload: &mut Value,
) -> Result<(), Outcome> {
    let pool = req.call.ctx.app.db.default_pool();
    let delete = field.name == "deleteSubmissionComment";
    let raw = helpers::id_text(&input["submissionCommentId"]);
    let denied = || {
        settings::failure(
            req,
            field,
            if delete {
                "Not authorized to delete SubmissionComment"
            } else {
                "Not authorized to update SubmissionComment"
            },
        )
    };
    let text = if delete {
        match helpers::prepare_relay_or_legacy_id(&raw, "SubmissionComment") {
            helpers::Prepared::Id(id) => id,
            helpers::Prepared::WrongType => return Err(denied()),
            helpers::Prepared::InvalidInput => {
                let quoted = crate::api::raised::ruby_inspect_str(&raw);
                return Err(settings::failure(
                    req,
                    field,
                    &format!("Invalid input: {quoted}"),
                ));
            }
        }
    } else {
        raw
    };
    let cid = crate::api::find::where_id(&text).unwrap_or(crate::api::find::NO_ROW);
    let Some(mut comment) = sdb::submission_comment_by_id(pool, cid)
        .await
        .map_err(|e| Err(db_err(e)))?
    else {
        return Err(if delete {
            denied()
        } else {
            Ok(req.call.error(crate::api::ApiError::NotFound))
        });
    };
    let Some(sub_id) = comment.submission_id else {
        if !delete && comment.author_id != Some(req.user_id) {
            return Err(denied());
        }
        let method = if comment.draft && comment.author_id == Some(req.user_id) && delete {
            "refresh_comment_read_state"
        } else {
            "assignment"
        };
        return Err(Err(Fallback::nil_method(method)));
    };
    let action = CommentAction::load(&req.call, &comment, sub_id)
        .await
        .map_err(Err)?;
    if !(if delete {
        action.can_delete
    } else {
        action.can_update
    }) {
        return Err(denied());
    }
    let author = ops_grading::comment_author(req, sub_id, &comment)
        .await
        .map_err(Err)?;
    let html =
        crate::user_content::sanitize(comment.comment.as_deref().unwrap_or("")).map_err(Err)?;
    if delete {
        action
            .destroy(&req.call, &comment, None)
            .await
            .map_err(Err)?;
    } else {
        comment = action
            .update(&req.call, comment, None, Some(false), None)
            .await
            .map_err(Err)?;
    }
    if let Some(root) = comment.root_account_id {
        super::super::audit::log(
            req,
            if delete {
                "DeleteSubmissionComment"
            } else {
                "PostDraftSubmissionComment"
            },
            &json!({"submissionCommentId":text}),
            &[(root, format!("submission_comment_{cid}"))],
        )
        .await
        .map_err(Err)?;
    }
    let read = ops_grading::comment_read(req, sub_id, cid)
        .await
        .map_err(|e| Err(Fallback::after_write(e)))?;
    payload["submissionComment"] = json!({
        "__typename":"SubmissionComment","id":helpers::encode_relay_id("SubmissionComment",cid),"_id":cid.to_string(),
        "comment":canvas_serializers::submissions_ext::html_to_text(comment.comment.as_deref().unwrap_or("")),
        "htmlComment":html, "draft":comment.draft, "read":read, "author":author,
        "submissionId":sub_id.to_string(), "attempt":comment.attempt.unwrap_or_default(),
        "mediaCommentId":comment.media_comment_id, "createdAt":comment.created_at.map(helpers::iso8601),
        "updatedAt":comment.updated_at.map(helpers::iso8601)
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::super::super::flatten_op;
    use super::*;

    #[test]
    fn speedgrader_comment_with_author_plans_before_writing() {
        for mutation in ["deleteSubmissionComment", "postDraftSubmissionComment"] {
            let query = format!(
                "mutation Change($submissionCommentId: ID!) {{
                __typename
                {mutation}(input: {{submissionCommentId: $submissionCommentId}}) {{
                    submissionComment {{ _id id comment read draft author {{ _id id name }} }}
                }}
            }}"
            );
            let doc = async_graphql_parser::parse_query(query).unwrap();
            let vars = Map::from_iter([("submissionCommentId".into(), json!("1"))]);
            let op = flatten_op(&doc, Some("Change"), &vars).unwrap();
            let input = prepare(&op, &vars, &op.root[1]).unwrap();
            assert_eq!(input["submissionCommentId"], "1");
        }
    }
}
