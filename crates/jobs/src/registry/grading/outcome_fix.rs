//! Repair legacy string points without triggering outcome-save callbacks.
use super::{Call, Env, JobError, R, numeric_id, yaml};

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let [R::Array(ids)] = call.args.as_slice() else {
        return Err(JobError::new("Expected learning outcome IDs"));
    };
    let mut ids = ids.iter().map(numeric_id).collect::<Result<Vec<_>, _>>()?;
    ids.sort_unstable();
    ids.dedup();
    for batch in ids.chunks(1000) {
        let outcomes: Vec<(i64, String)> = sqlx::query_as(
            "SELECT id,data FROM public.learning_outcomes WHERE id=ANY($1) ORDER BY id",
        )
        .bind(batch)
        .fetch_all(env.pool)
        .await?;
        for (id, raw) in outcomes {
            let mut data = yaml::decode_ruby(&raw).map_err(|e| JobError::new(e.to_string()))?;
            let R::Hash(entries) = &mut data else {
                return Err(JobError::new("Invalid learning outcome data"));
            };
            let Some(R::Hash(criterion)) = entries
                .iter_mut()
                .find_map(|(k, v)| matches!(k,R::Symbol(s) if s=="rubric_criterion").then_some(v))
            else {
                return Err(JobError::new("Missing outcome criterion"));
            };
            for (k, v) in criterion {
                if matches!(k,R::Symbol(s) if s=="mastery_points" || s=="points_possible") {
                    if let R::Str(value) = v {
                        *v = R::Float(points(value));
                    }
                }
            }
            sqlx::query("UPDATE public.learning_outcomes SET data=$1 WHERE id=$2")
                .bind(yaml::encode_ruby(&data))
                .bind(id)
                .execute(env.pool)
                .await?;
        }
    }
    Ok(())
}

// Ruby String#to_f takes the leading number, defaulting to zero.
fn points(value: &str) -> f64 {
    let text = value.trim_start();
    let mut number = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() || matches!(c, '+' | '-' | '.' | 'E' | 'e') {
            number.push(c);
        } else if c != '_'
            || !number.ends_with(|c: char| c.is_ascii_digit())
            || !chars.peek().is_some_and(char::is_ascii_digit)
        {
            break;
        }
    }
    while !number.is_empty() {
        if let Ok(n) = number.parse() {
            return n;
        }
        number.pop();
    }
    0.0
}
