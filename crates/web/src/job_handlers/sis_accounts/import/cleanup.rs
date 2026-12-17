//! Batch mode only removes previously SIS-managed rows of supplied types.
//! Compute every threshold before deleting anything.
use super::super::restore::put;
use super::*;
use crate::job_handlers::courses::sections;

impl Batch {
    async fn abort_cleanup(&mut self, env: &Env<'_>, message: &str) -> Result<bool, JobError> {
        self.error(env, None, message, false).await?;
        let data: Option<String> = sqlx::query_scalar(
            "UPDATE sis_batches SET workflow_state='aborted',updated_at=$2 WHERE id=$1 RETURNING data",
        )
        .bind(self.id)
        .bind(env.now())
        .fetch_one(env.pool)
        .await?;
        self.data = hash(data.as_deref())?;
        Ok(true)
    }

    pub(super) async fn cleanup(&mut self, env: &Env<'_>) -> Result<bool, JobError> {
        let mode: Option<(Option<i64>, Option<i64>)> = sqlx::query_as(
            "SELECT batch_mode_term_id,change_threshold::bigint FROM sis_batches
            WHERE id=$1 AND batch_mode AND workflow_state NOT IN ('failed','failed_with_messages','aborted')",
        )
        .bind(self.id)
        .fetch_optional(env.pool)
        .await?;
        let Some((term, threshold)) = mode else {
            return Ok(false);
        };
        let supplied = self
            .data
            .get("supplied_batches")
            .and_then(V::as_array)
            .unwrap_or_default();
        let kinds: Vec<_> = ["course", "section", "enrollment"]
            .into_iter()
            .filter(|k| supplied.contains(&V::Symbol((*k).into())))
            .collect();
        if kinds.is_empty() {
            return Ok(false);
        }
        let terms: Vec<i64> = if self.options.get("multi_term_batch_mode") == Some(&V::Bool(true)) {
            sqlx::query_scalar("SELECT id FROM enrollment_terms WHERE root_account_id=$1 AND sis_batch_id=$2")
                .bind(self.root)
                .bind(self.id)
                .fetch_all(env.pool)
                .await?
        } else if let Some(term) = term {
            vec![term]
        } else {
            return Ok(false);
        };
        if terms.is_empty() {
            return self
                .abort_cleanup(
                    env,
                    "Terms not found. Terms must be included with multi_term_batch_mode",
                )
                .await;
        }
        let state = self
            .options
            .get("batch_mode_enrollment_drop_status")
            .and_then(V::as_str)
            .unwrap_or("deleted")
            .to_owned();
        if !matches!(state.as_str(), "deleted" | "inactive" | "completed") {
            return Err(JobError::new("Invalid batch mode enrollment drop status"));
        }
        sqlx::query("UPDATE sis_batches SET workflow_state='cleanup_batch' WHERE id=$1 AND workflow_state='importing'")
            .bind(self.id)
            .execute(env.pool)
            .await?;
        let mut plan = Vec::new();
        for kind in kinds {
            let (from, extra) = match kind {
                "course" => ("courses x JOIN courses c ON c.id=x.id", "x.sis_source_id IS NOT NULL"),
                "section" => (
                    "course_sections x JOIN courses c ON c.id=coalesce(x.nonxlist_course_id,x.course_id)",
                    "x.sis_source_id IS NOT NULL",
                ),
                _ => (
                    "enrollments x JOIN courses c ON c.id=x.course_id",
                    "x.workflow_state<>$4",
                ),
            };
            let sql = format!(
                "SELECT x.id,x.sis_batch_id<>$3 FROM {from} WHERE x.root_account_id=$1 AND c.enrollment_term_id=ANY($2)
                AND x.workflow_state<>'deleted' AND x.sis_batch_id IS NOT NULL AND {extra} ORDER BY x.id"
            );
            let query = sqlx::query_as(&sql).bind(self.root).bind(&terms).bind(self.id);
            let rows: Vec<(i64, bool)> = if kind == "enrollment" {
                query.bind(&state)
            } else {
                query
            }
            .fetch_all(env.pool)
            .await?;
            let all = rows.len();
            let ids: Vec<_> = rows.into_iter().filter_map(|(id, stale)| stale.then_some(id)).collect();
            if let Some(limit) = threshold
                && ids.len() as i64 * 100 > limit * all as i64
            {
                return self
                    .abort_cleanup(
                        env,
                        &format!(
                            "{} {kind}s would be deleted and exceeds the set threshold of {limit}%",
                            ids.len()
                        ),
                    )
                    .await;
            }
            plan.push((kind, ids));
        }
        let mut counts = self.data.get("counts").cloned().unwrap_or(V::Hash(vec![]));
        let total = plan.iter().map(|(_, ids)| ids.len()).sum::<usize>();
        let mut removed = 0;
        for (kind, ids) in plan.into_iter().rev() {
            for batch in ids.chunks(1000) {
                let aborted: bool = sqlx::query_scalar("SELECT workflow_state='aborted' FROM sis_batches WHERE id=$1")
                    .bind(self.id)
                    .fetch_one(env.pool)
                    .await?;
                if aborted {
                    return Ok(true);
                }
                match kind {
                    "enrollment" => self.drop_enrollments(env, batch, &state).await?,
                    "section" => {
                        self.remove_contexts(env, batch, "CourseSection", "course_sections")
                            .await?;
                        let dependent:Vec<i64>=sqlx::query_scalar("SELECT id FROM enrollments WHERE course_section_id=ANY($1) AND workflow_state<>'deleted' ORDER BY id")
                            .bind(batch).fetch_all(env.pool).await?;
                        for ids in dependent.chunks(1000) {
                            self.drop_enrollments(env, ids, "deleted").await?;
                        }
                        let mut tx = env.pool.begin().await?;
                        for &id in batch {
                            canvas_db::enrollments_store::delete_section_overrides_and_visibilities(
                                &mut tx,
                                id,
                                env.now(),
                            )
                            .await?;
                        }
                        tx.commit().await?;
                    }
                    _ => {
                        let dependent:Vec<i64>=sqlx::query_scalar("SELECT id FROM enrollments WHERE course_id=ANY($1) AND workflow_state<>'deleted' ORDER BY id")
                            .bind(batch).fetch_all(env.pool).await?;
                        for ids in dependent.chunks(1000) {
                            self.remove_contexts(env, ids, "Enrollment", "enrollments").await?;
                            let mut tx = env.pool.begin().await?;
                            sqlx::query("UPDATE enrollment_states SET state='deleted',state_is_current=true,lock_version=lock_version+1,updated_at=$2 WHERE enrollment_id=ANY($1)")
                                .bind(ids).bind(env.now()).execute(&mut *tx).await?;
                            let users:Vec<i64>=sqlx::query_scalar("UPDATE users SET updated_at=$2 WHERE id IN (SELECT user_id FROM enrollments WHERE id=ANY($1)) RETURNING id")
                                .bind(ids).bind(env.now()).fetch_all(&mut *tx).await?;
                            for user in users {
                                canvas_db::courses_rows::sync_user_account_associations(
                                    &mut tx,
                                    user,
                                    false,
                                    env.now(),
                                )
                                .await?;
                            }
                            tx.commit().await?;
                        }
                        self.remove_contexts(env, batch, "Course", "courses").await?;
                    }
                }
                removed += batch.len();
                if kind != "section" {
                    sqlx::query("UPDATE sis_batches SET progress=$2,updated_at=NOW() WHERE id=$1 AND workflow_state='cleanup_batch'")
                        .bind(self.id).bind((removed*100/total) as i32).execute(env.pool).await?;
                }
            }
            put(&mut counts, &format!("batch_{kind}s_deleted"), V::Int(ids.len() as i64))?;
        }
        put(&mut self.data, "counts", counts)?;
        Ok(false)
    }

    async fn rollback(
        &self,
        conn: &mut sqlx::PgConnection,
        ids: &[i64],
        kind: &str,
        table: &str,
        state: &str,
        now: chrono::NaiveDateTime,
    ) -> Result<(), JobError> {
        let order = if table == "enrollments" { "course_id,id" } else { "id" };
        sqlx::query(&format!("INSERT INTO sis_batch_roll_back_data(sis_batch_id,context_type,context_id,previous_workflow_state,updated_workflow_state,batch_mode_delete,workflow_state,created_at,updated_at)
            SELECT $1,$2,id,workflow_state,$3,true,'active',$4,$4 FROM {table} WHERE id=ANY($5) ORDER BY {order} FOR UPDATE"))
            .bind(self.id).bind(kind).bind(state).bind(now).bind(ids).execute(conn).await?;
        Ok(())
    }

    async fn remove_contexts(&self, env: &Env<'_>, ids: &[i64], kind: &str, table: &str) -> Result<(), JobError> {
        let mut tx = env.pool.begin().await?;
        self.rollback(&mut tx, ids, kind, table, "deleted", env.now()).await?;
        let clear = if kind == "Course" {
            ",stuck_sis_fields=nullif(array_to_string(array_remove(string_to_array(stuck_sis_fields,','),'workflow_state'),','),'')"
        } else {
            ""
        };
        sqlx::query(&format!(
            "UPDATE {table} SET workflow_state='deleted',updated_at=$2{clear} WHERE id=ANY($1)"
        ))
        .bind(ids)
        .bind(env.now())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn drop_enrollments(&self, env: &Env<'_>, ids: &[i64], state: &str) -> Result<(), JobError> {
        let mut tx = env.pool.begin().await?;
        self.rollback(&mut tx, ids, "Enrollment", "enrollments", state, env.now())
            .await?;
        sqlx::query("UPDATE enrollments SET sis_batch_id=$2, workflow_state=CASE WHEN $3='deleted' THEN workflow_state ELSE $3 END,updated_at=$4 WHERE id=ANY($1)")
            .bind(ids).bind(self.id).bind(state).bind(env.now()).execute(&mut *tx).await?;
        tx.commit().await?;
        let shard = canvas_db::default_shard_id(env.pool).await?;
        if state == "deleted" {
            sections::destroy_batch(env, shard, ids).await?;
        } else {
            let job = RubyJob::PerformableMethod(
                PerformableMethod::on_class("Enrollment::BatchStateUpdater", "run_call_backs_for")
                    .arg(R::Array(ids.iter().copied().map(R::Int).collect()))
                    .kwarg(
                        "root_account",
                        R::ActiveRecord {
                            class: "Account".into(),
                            id: self.root,
                        },
                    )
                    .kwarg("n_strand_root", R::Str("batch_mode_for".into())),
            );
            let call = Call::parse(
                self.job,
                super::super::ruby::shard_id_from_default(shard),
                &job.tag(),
                &job.handler(),
            )?;
            super::super::restore::callbacks(env, &call).await?;
        }
        Ok(())
    }
}
