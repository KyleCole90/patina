//! Compile Grade Summary's selection against the same Submission fragment
//! as GetAssignments. Resolve and project it before any save callbacks.
use super::super::super::super::ops_reads;
use super::super::super::{Group, compile, flatten_op, parsed, project_value};
use super::*;
use canvas_db::{graphql_reads as reads, submissions_grading as grading};

fn selection(field: &Sel) -> Option<Vec<Group>> {
    let doc = parsed(include_str!("../../../ops_reads/get_assignments.graphql"))?;
    let op = flatten_op(&doc, None, &Map::new())?;
    let mut fields = op.root.as_slice();
    for name in [
        "legacyNode",
        "assignmentsConnection",
        "nodes",
        "submissionsConnection",
        "nodes",
    ] {
        fields = &fields.iter().find(|s| s.name == name)?.children;
    }
    let mut known = fields.to_vec();
    let mut id = fields.iter().find(|s| s.name == "_id")?.clone();
    id.key = "id".into();
    id.name = "id".into();
    known.push(id);
    compile(&field.children, &known, &mut Default::default(), None)
}

pub(super) async fn execute(
    req: &GqlRequest,
    op: &Op,
    field: &Sel,
    input: Value,
) -> Option<Outcome> {
    let mut projections = Vec::new();
    for f in &field.children {
        if f.name == "submission" {
            projections.push((f.key.clone(), selection(f)?));
        }
    }
    if let Some(error) = match variable_errors(&req.call, &req.raw_query, &req.variables).await {
        Ok(error) => error,
        Err(error) => return Some(Err(error)),
    } {
        return Some(Ok(error));
    }
    let score = input["enteredScore"].as_f64()?;
    let id = crate::api::find::where_id(&helpers::id_text(&input["submissionId"]));
    let pool = req.call.ctx.app.db.default_pool();
    let mut payload = json!({"__typename":"UpdateSubmissionStudentEnteredScorePayload","errors":null,"submission":null});
    let course = req
        .variables
        .get("courseID")
        .and_then(|v| crate::api::find::where_id(&helpers::id_text(v)));
    let update = match prepare_score(req, id, score, course, &mut payload).await {
        Ok(update) => update,
        Err(error) => return Some(Err(error)),
    };
    let result = payload["submission"].take();
    let mut body = settings::select(field, &payload);
    for (key, groups) in projections {
        body[&key] = project_value(&groups, &result).ok()?;
    }
    let mut data = Map::new();
    for root in &op.root {
        data.insert(
            root.key.clone(),
            if root.name == "__typename" {
                json!("Mutation")
            } else {
                body.clone()
            },
        );
    }
    if let Some((id, manual, checkpoints)) = update {
        if let Err(err) = grading::save_student_entered_score(
            pool,
            id,
            score,
            manual,
            checkpoints,
            req.call.ctx.clock.now_naive(),
        )
        .await
        {
            use grading::GradeError::*;
            return Some(Err(match err {
                Db(e) => db_err(e),
                NotFound => Fallback::NOT_FOUND,
                NilMethod(method) => Fallback::after_write(crate::after_write::RubyError {
                    class: "NoMethodError",
                    message: format!("undefined method '{method}' for nil"),
                }),
                Forbidden(message) | BadRequest(message) => {
                    Fallback::after_write(crate::after_write::RubyError {
                        class: "Assignment::GradeError",
                        message,
                    })
                }
            }));
        }
    }
    Some(Ok(req.call.json(json!({"data":data}))))
}

async fn prepare_score(
    req: &GqlRequest,
    id: Option<i64>,
    score: f64,
    course: Option<i64>,
    payload: &mut Value,
) -> Result<Option<(i64, bool, bool)>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let (attr, msg) = if let Some(id) = id
        && let Some(row) = reads::student_submission(pool, id).await.map_err(db_err)?
    {
        if let Some(a) = reads::student_assignment(pool, row.assignment_id)
            .await
            .map_err(db_err)?
            && ops_reads::submission_rights(req, a.context_id, a.id, &row)
                .await?
                .0
        {
            let (object, manual, checkpoints) =
                ops_reads::what_if::preview(req, &a, &row, score, course).await?;
            payload["submission"] = object;
            return Ok(Some((id, manual, checkpoints)));
        }
        (id.to_string(), "Not authorized to read Submission")
    } else {
        ("message".to_owned(), "Submission not found")
    };
    let locale =
        crate::api::locale::infer(&req.call.ctx, crate::api::locale::Context::None).await?;
    payload["errors"] = json!([{
        "__typename":"ValidationError", "attribute":attr,
        "message":crate::i18n::t_inferred(&locale, msg, &[]),
    }]);
    Ok(None)
}
