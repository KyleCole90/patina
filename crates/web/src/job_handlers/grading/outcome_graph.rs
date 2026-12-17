//! Mutations::ImportOutcomes preserves the common source hierarchy when a
//! later import expands a previously imported subtree.
use super::{Call, Env, JobError, R};
use canvas_db::{outcomes_rubrics_rows as db, outcomes_rubrics_writes as write};
use canvas_jobs::progress::{self, Event};
use std::collections::{HashMap, HashSet};

async fn ancestors(env: &Env<'_>, id: i64) -> Result<Vec<i64>, JobError> {
    Ok(sqlx::query_scalar("WITH RECURSIVE chain AS (
 SELECT id,learning_outcome_group_id,ARRAY[id] AS path FROM learning_outcome_groups WHERE id=$1
 UNION ALL SELECT g.id,g.learning_outcome_group_id,c.path||g.id FROM learning_outcome_groups g JOIN chain c ON g.id=c.learning_outcome_group_id WHERE NOT g.id=ANY(c.path))
 SELECT id FROM chain WHERE learning_outcome_group_id IS NOT NULL ORDER BY cardinality(path) DESC")
 .bind(id).fetch_all(env.pool).await?)
}
struct Target<'a> {
    id: i64,
    kind: &'a str,
    context: i64,
    root: i64,
}
impl Target<'_> {
    async fn copy(
        &self,
        env: &Env<'_>,
        parent: i64,
        source: i64,
        reparent: bool,
    ) -> Result<i64, JobError> {
        let pool = env.pool;
        let existing:Option<(i64,i64,String)>=sqlx::query_as("SELECT id,learning_outcome_group_id,workflow_state FROM learning_outcome_groups WHERE source_outcome_group_id=$1 AND learning_outcome_group_id IN ($2,$3) ORDER BY learning_outcome_group_id=$3 DESC LIMIT 1")
 .bind(source).bind(parent).bind(if reparent{self.id}else{parent}).fetch_optional(pool).await?;
        if let Some((id, prior, state)) = existing {
            if prior != parent || state != "active" {
                sqlx::query("UPDATE learning_outcome_groups SET workflow_state='active',learning_outcome_group_id=$2,root_account_id=$3,updated_at=$4 WHERE id=$1")
 .bind(id).bind(parent).bind(self.root).bind(env.now()).execute(pool).await?;
            }
            return Ok(id);
        }
        let src = db::find_active_outcome_group_any(pool, source)
            .await?
            .ok_or_else(|| JobError::not_found("LearningOutcomeGroup"))?;
        let g = write::create_outcome_group(
            pool,
            Some((self.kind, self.context)),
            Some(parent),
            &src.title,
            src.description.as_deref(),
            src.vendor_guid.as_deref(),
            self.root,
            env.now(),
        )
        .await?;
        sqlx::query("UPDATE learning_outcome_groups SET source_outcome_group_id=$2 WHERE id=$1")
            .bind(g.id)
            .bind(source)
            .execute(pool)
            .await?;
        Ok(g.id)
    }
    async fn link(&self, env: &Env<'_>, group: i64, outcome: i64) -> Result<(), JobError> {
        let pool = env.pool;
        let exists:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM content_tags WHERE tag_type='learning_outcome_association' AND associated_asset_id=$1 AND content_id=$2 AND workflow_state='active')").bind(group).bind(outcome).fetch_one(pool).await?;
        if !exists {
            let title: String =
                sqlx::query_scalar("SELECT short_description FROM learning_outcomes WHERE id=$1")
                    .bind(outcome)
                    .fetch_one(pool)
                    .await?;
            let code = format!("{}_{}", self.kind.to_lowercase(), self.context);
            write::create_outcome_link(
                pool,
                group,
                outcome,
                &title,
                self.kind,
                self.context,
                &code,
                self.root,
                env.now(),
            )
            .await?;
            sqlx::query(
                "UPDATE learning_outcomes \
                 SET root_account_ids = array_append(root_account_ids, $2), updated_at = $3 \
                 WHERE id = $1 AND root_account_ids IS NOT NULL AND NOT ($2 = ANY(root_account_ids))",
            )
            .bind(outcome)
            .bind(self.root)
            .bind(env.now())
            .execute(pool)
            .await?;
        }
        Ok(())
    }
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let invalid = || JobError::new("Invalid outcome import records");
    let [
        R::ActiveRecord { id: pid, .. },
        source,
        group,
        oid,
        R::ActiveRecord { id: target, .. },
    ] = call.args.as_slice()
    else {
        return Err(invalid());
    };
    let pool = env.pool;
    let dest = db::find_active_outcome_group_any(pool, *target)
        .await?
        .ok_or_else(|| JobError::not_found("LearningOutcomeGroup"))?;
    let dst = Target {
        id: *target,
        kind: dest.context_type.as_deref().ok_or_else(invalid)?,
        context: dest.context_id.ok_or_else(invalid)?,
        root: dest.root_account_id.ok_or_else(invalid)?,
    };
    let outcome = match oid {
        R::Nil => None,
        R::Int(i) => Some(*i),
        R::Str(s) => Some(s.parse().map_err(|_| invalid())?),
        _ => return Err(invalid()),
    };
    let src = if let Some(oid) = outcome {
        let (kind, id) = match source {
            R::Nil => ("LearningOutcomeGroup", None),
            R::ActiveRecord { id, class } => (class.as_str(), Some(*id)),
            _ => return Err(invalid()),
        };
        let gid:Option<i64>=sqlx::query_scalar("SELECT associated_asset_id FROM content_tags WHERE tag_type='learning_outcome_association' AND content_id=$1 AND workflow_state='active' AND context_type=$2 AND ($3::bigint IS NULL OR context_id=$3) LIMIT 1")
 .bind(oid).bind(kind).bind(id).fetch_optional(pool).await?;
        let Some(gid) = gid else {
            let mut conn = pool.acquire().await?;
            progress::set_message(
                &mut conn,
                *pid,
                &format!(
                    "Could not import Learning Outcome {oid} because it doesn't belong to any group"
                ),
                env.now(),
            )
            .await?;
            progress::fire(&mut conn, *pid, Event::Fail, env.now()).await?;
            return Ok(());
        };
        gid
    } else if let R::ActiveRecord { id, .. } = group {
        *id
    } else {
        return Err(invalid());
    };
    let path = ancestors(env, src).await?;
    if path.is_empty() {
        return dst.link(env, *target, outcome.ok_or_else(invalid)?).await;
    }
    let prior:Vec<i64>=sqlx::query_scalar("SELECT t.source_outcome_group_id FROM learning_outcome_groups t JOIN learning_outcome_groups s ON s.id=t.source_outcome_group_id WHERE t.learning_outcome_group_id=$1 AND t.workflow_state='active' AND s.id<>$2 AND s.workflow_state='active' ORDER BY t.id")
 .bind(target).bind(src).fetch_all(pool).await?;
    let mut paths = vec![path];
    for group in prior {
        let p = ancestors(env, group).await?;
        if p.first() == paths[0].first() {
            paths.push(p)
        }
    }
    let shared = (0..paths[0].len())
        .take_while(|i| paths.iter().all(|p| p.get(*i) == paths[0].get(*i)))
        .count()
        .saturating_sub(1);
    let mut copies = HashMap::new();
    for path in paths {
        let mut parent = *target;
        for id in path.into_iter().skip(shared) {
            if let Some(copy) = copies.get(&id) {
                parent = *copy;
                continue;
            }
            parent = dst.copy(env, parent, id, true).await?;
            copies.insert(id, parent);
        }
    }
    let copy = copies[&src];
    if let Some(oid) = outcome {
        return dst.link(env, copy, oid).await;
    }
    let mut todo = vec![(src, copy)];
    let mut visited = HashSet::new();
    while let Some((from, to)) = todo.pop() {
        if !visited.insert(from) {
            return Err(JobError::new("Cyclic outcome groups"));
        }
        let outcomes:Vec<i64>=sqlx::query_scalar("SELECT content_id FROM content_tags WHERE tag_type='learning_outcome_association' AND associated_asset_id=$1 AND workflow_state='active' ORDER BY id").bind(from).fetch_all(pool).await?;
        for oid in outcomes {
            dst.link(env, to, oid).await?;
        }
        let children:Vec<i64>=sqlx::query_scalar("SELECT id FROM learning_outcome_groups WHERE learning_outcome_group_id=$1 AND workflow_state='active' ORDER BY id").bind(from).fetch_all(pool).await?;
        for id in children {
            let child = dst.copy(env, to, id, false).await?;
            todo.push((id, child));
        }
    }
    Ok(())
}
