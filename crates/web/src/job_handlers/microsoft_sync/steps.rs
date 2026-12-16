use super::{graph::Graph, *};
use indexmap::{IndexMap, IndexSet};
use sqlx::postgres::PgRow;

pub(super) enum Next {
    Continue(&'static str),
    Delay(&'static str, i64, R),
    Ignore,
    Done,
}

pub(super) struct Sync<'a> {
    job: &'a Job<'a>,
    course: i64,
    root: i64,
    remote: Option<String>,
    last_error: Option<String>,
    course_data: PgRow,
    settings: Value,
    graph: Graph,
    debug: Vec<R>,
    diff: Diff,
}

#[derive(Default)]
struct Diff {
    add_members: IndexSet<String>,
    add_owners: IndexSet<String>,
    remove_members: IndexSet<String>,
    remove_owners: IndexSet<String>,
    members: usize,
    owners: usize,
}

const ENROLLED: &str = "SELECT user_id,type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment') AS owner
    FROM enrollments WHERE course_id=$1 AND type<>'StudentViewEnrollment'
    AND workflow_state NOT IN ('rejected','completed','deleted','inactive','invited') ORDER BY id";

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}
fn truncate(s: &str, len: usize) -> String {
    if s.chars().count() > len {
        s.chars().take(len - 3).collect::<String>() + "..."
    } else {
        s.into()
    }
}
fn id(item: &Value) -> Result<String> {
    item["id"]
        .as_str()
        .filter(|v| !v.is_empty() && v.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-'))
        .map(str::to_owned)
        .ok_or_else(|| Failure::internal("Invalid Graph response id"))
}

impl<'a> Sync<'a> {
    pub(super) async fn load(job: &'a Job<'a>, row: &PgRow) -> Result<Self> {
        let course = row.try_get("course_id")?;
        let root = row.try_get("root_account_id")?;
        let course_data = sqlx::query(
            "SELECT uuid,name,course_code,public_description,lti_context_id,sis_source_id FROM courses WHERE id=$1",
        )
        .bind(course)
        .fetch_one(job.env.pool)
        .await?;
        let settings = Self::settings(job, root).await?;
        let graph = Graph::new(&settings);
        let debug = match decode(row.try_get("debug_info")?)? {
            R::Array(values) => values,
            _ => vec![],
        };
        Ok(Self {
            job,
            course,
            root,
            course_data,
            settings,
            graph,
            debug,
            remote: row.try_get("ms_group_id")?,
            last_error: row.try_get("last_error")?,
            diff: Diff::default(),
        })
    }
    async fn settings(job: &Job<'_>, root: i64) -> Result<Value> {
        let raw: Option<String> = sqlx::query_scalar("SELECT settings FROM accounts WHERE id=$1")
            .bind(root)
            .fetch_one(job.env.pool)
            .await?;
        raw.as_deref()
            .map(|s| yaml::decode(s).and_then(|v| v.as_json()))
            .transpose()
            .map(|v| v.unwrap_or(Value::Null))
            .map_err(|_| Failure::internal("Invalid account settings"))
    }
    fn debug(&mut self, msg: &str, data: Vec<(R, R)>) {
        self.debug.push(R::Hash(vec![
            (
                sym("timestamp"),
                R::Str(self.job.env.now().format("%Y-%m-%dT%H:%M:%SZ").to_string()),
            ),
            (sym("msg"), R::Str(msg.into())),
            (sym("data"), R::Hash(data)),
        ]));
    }
    async fn save_debug(&self) -> Result<()> {
        sqlx::query("UPDATE microsoft_sync_groups SET debug_info=$2 WHERE id=$1 AND workflow_state<>'deleted'")
            .bind(self.job.group)
            .bind(yaml::encode_ruby(&R::Array(self.debug.clone())))
            .execute(self.job.env.pool)
            .await?;
        Ok(())
    }
    fn remote(&self) -> Result<String> {
        self.remote
            .clone()
            .ok_or_else(|| Failure::internal("Missing Microsoft group"))
    }
    async fn limits(&self, members: usize, owners: usize) -> Result<()> {
        let (kind, max, role) = if members > 25000 {
            ("MaxMemberEnrollmentsReached", 25000, "members")
        } else if owners > 100 {
            ("MaxOwnerEnrollmentsReached", 100, "owners")
        } else {
            return Ok(());
        };
        let e = Failure::cancel(
            &format!("SyncerSteps::{kind}"),
            &format!("Microsoft 365 allows a maximum of %{{max}} {role} in a team."),
        );
        let error = json!({"class":e.class,"message":e.message,"extra_metadata":{},"public_message":e.public,"public_interpolated_values":{"max":max}});
        sqlx::query(
            "UPDATE microsoft_sync_groups SET workflow_state='deleted',last_error=$2,updated_at=$3 WHERE id=$1",
        )
        .bind(self.job.group)
        .bind(error.to_string())
        .bind(self.job.env.now())
        .execute(self.job.env.pool)
        .await?;
        Err(e)
    }

    pub(super) async fn step(&mut self, step: &str, data: &R) -> Result<Next> {
        let pool = self.job.env.pool;
        match step {
            "step_full_sync_prerequisites" => {
                let (members, owners): (i64, i64) = sqlx::query_as(&format!(
                    "SELECT count(DISTINCT user_id),count(DISTINCT user_id) FILTER (WHERE owner) FROM ({ENROLLED}) e"
                ))
                .bind(self.course)
                .fetch_one(pool)
                .await?;
                self.limits(members as usize, owners as usize).await?;
                sqlx::query("DELETE FROM microsoft_sync_partial_sync_changes WHERE course_id=$1")
                    .bind(self.course)
                    .execute(pool)
                    .await?;
                Ok(Next::Continue("step_ensure_class_group_exists"))
            }
            "step_ensure_class_group_exists" => self.ensure_group().await,
            "step_update_group_with_course_data" => {
                let group = text(data).ok_or_else(|| Failure::internal("Missing class id"))?;
                let ctx = match self.course_data.try_get::<Option<String>, _>("lti_context_id")? {
                    Some(ctx) => ctx,
                    None => {
                        canvas_web_core::routes::lti::notice_handlers::save_opaque_id(
                            pool,
                            super::super::app().encryption_keys.current(),
                            self.job.shard,
                            "Course",
                            self.course,
                            self.job.env.now(),
                        )
                        .await?
                    }
                };
                let payload = json!({"microsoft_EducationClassLmsExt":{"ltiContextId":ctx,
                    "lmsCourseId":self.course_data.try_get::<&str,_>("uuid")?,"lmsCourseName":self.course_data.try_get::<&str,_>("name")?,
                    "lmsCourseDescription":self.course_data.try_get::<Option<&str>,_>("public_description")?.map(|s|truncate(s,256))},
                    "microsoft_EducationClassSisExt":{"sisCourseId":self.course_data.try_get::<Option<&str>,_>("sis_source_id")?}});
                self.graph.request("PATCH", &format!("groups/{group}"), payload).await?;
                sqlx::query("UPDATE microsoft_sync_groups SET ms_group_id=$2,updated_at=$3 WHERE id=$1")
                    .bind(self.job.group)
                    .bind(group)
                    .bind(self.job.env.now())
                    .execute(pool)
                    .await?;
                self.remote = Some(group.into());
                Ok(Next::Continue("step_ensure_enrollments_user_mappings_filled"))
            }
            "step_ensure_enrollments_user_mappings_filled" => {
                let users:Vec<i64>=sqlx::query_scalar(&format!("SELECT DISTINCT e.user_id FROM ({ENROLLED}) e
                    WHERE NOT EXISTS (SELECT FROM microsoft_sync_user_mappings m WHERE m.root_account_id=$2 AND m.user_id=e.user_id AND NOT needs_updating) LIMIT 25000"))
                    .bind(self.course).bind(self.root).fetch_all(pool).await?;
                for batch in users.chunks(750) {
                    self.mappings(batch).await?;
                }
                Ok(Next::Continue("step_generate_diff"))
            }
            "step_generate_diff" => {
                self.full_diff().await?;
                Ok(Next::Continue("step_execute_diff"))
            }
            "step_execute_diff" => {
                let (owners, members) = (self.diff.owners, self.diff.members);
                if owners == 0 {
                    return Err(Failure::cancel(
                        "Errors::MissingOwners",
                        "A Microsoft 365 Group must have owners, and no users corresponding to the instructors of the Canvas course could be found on the Microsoft side. If you recently added and removed course owners, a re-sync may resolve the issue.",
                    ));
                }
                self.limits(members, owners).await?;
                self.execute().await?;
                if owners == 1 {
                    self.debug("Syncing Microsoft group to have one owner", vec![]);
                } else {
                    self.debug(
                        "Syncing Microsoft group to have %{n_owners} owners",
                        vec![(sym("n_owners"), R::Int(owners as i64))],
                    );
                }
                if members == 1 {
                    self.debug("Syncing Microsoft group to have one member (including owner)", vec![]);
                } else {
                    self.debug(
                        "Syncing Microsoft group to have %{n_owners_or_members} members (including owners)",
                        vec![(sym("n_owners_or_members"), R::Int(members as i64))],
                    );
                }
                self.save_debug().await?;
                Ok(Next::Continue("step_check_team_exists"))
            }
            "step_check_team_exists" => {
                let has_owner:bool=sqlx::query_scalar("SELECT EXISTS(SELECT FROM enrollments WHERE course_id=$1 AND type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment'))").bind(self.course).fetch_one(pool).await?;
                if has_owner {
                    match self
                        .graph
                        .request("GET", &format!("teams/{}", self.remote()?), Value::Null)
                        .await
                    {
                        Err(e) if e.status == 404 => {
                            return Ok(Next::Delay("step_create_team", 24, R::Nil));
                        }
                        Err(e) => return Err(e),
                        Ok(_) => {}
                    }
                }
                Ok(Next::Done)
            }
            "step_create_team" => {
                self.graph.request("POST","teams",json!({"template@odata.bind":"https://graph.microsoft.com/v1.0/teamsTemplates('educationClass')",
                    "group@odata.bind":format!("https://graph.microsoft.com/v1.0/groups({})",quote(&self.remote()?))})).await?;
                Ok(Next::Done)
            }
            "step_partial_sync" => self.partial().await,
            _ => Err(Failure::internal("Unknown Microsoft sync step")),
        }
    }
    async fn ensure_group(&mut self) -> Result<Next> {
        let uuid = self.course_data.try_get::<&str, _>("uuid")?;
        let classes = self
            .graph
            .list(
                "education/classes",
                &[("$filter", &format!("externalId eq {}", quote(uuid)))],
            )
            .await?;
        if classes.len() > 1 {
            return Err(Failure::cancel(
                "SyncerSteps::MultipleEducationClasses",
                "Multiple Microsoft education classes already exist for the course.",
            ));
        }
        let existing = classes.first().map(id).transpose()?;
        let known = existing.is_some() && existing == self.remote;
        let group = if let Some(group) = existing {
            group
        } else {
            let name = self.course_data.try_get::<&str, _>("name")?;
            let code = self.course_data.try_get::<&str, _>("course_code")?;
            let safe = code
                .split(|c: char| !c.is_ascii_alphanumeric())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("_")
                .to_lowercase();
            let nickname = format!(
                "Course_{}-{}",
                safe.chars().take(43).collect::<String>(),
                uuid.chars().take(13).collect::<String>()
            );
            id(&self.graph.request("POST","education/classes",json!({
                "description":self.course_data.try_get::<Option<&str>,_>("public_description")?.filter(|s|!s.trim().is_empty()).map(|s|truncate(s,1024)),
                "displayName":name,"externalId":uuid,"externalName":name,"externalSource":"manual","mailNickname":nickname})).await?)?
        };
        self.debug.clear();
        self.debug(
            if known {
                "Using existing group with Microsoft ID: %{group_id}"
            } else {
                "Created new group with Microsoft ID: %{group_id}"
            },
            vec![(sym("group_id"), self.remote.clone().map(R::Str).unwrap_or(R::Nil))],
        );
        self.save_debug().await?;
        Ok(if known {
            Next::Continue("step_ensure_enrollments_user_mappings_filled")
        } else {
            Next::Delay("step_update_group_with_course_data", 8, R::Str(group))
        })
    }
    async fn mappings(&mut self, users: &[i64]) -> Result<()> {
        if users.is_empty() {
            return Ok(());
        }
        let pool = self.job.env.pool;
        let login = self.settings["microsoft_sync_login_attribute"]
            .as_str()
            .unwrap_or_default();
        let (field, label) = match login {
            "email" => ("path", "email address"),
            "preferred_username" => ("unique_id", "unique user ID"),
            "sis_user_id" => ("sis_user_id", "SIS user ID"),
            "integration_id" => ("integration_id", "integration ID"),
            _ => {
                return Err(Failure::cancel(
                    "InvalidOrMissingLoginAttributeConfig",
                    "Invalid or missing \"login attribute\" config in account",
                ));
            }
        };
        let values: Vec<(i64, String)> = if field == "path" {
            sqlx::query_as(
                "SELECT DISTINCT ON(user_id) user_id,path FROM communication_channels WHERE user_id=ANY($1)
                AND workflow_state='active' AND path_type='email' ORDER BY user_id,position",
            )
            .bind(users)
            .fetch_all(pool)
            .await?
        } else {
            sqlx::query_as(&format!(
                "SELECT DISTINCT ON(user_id) user_id,{field} FROM pseudonyms WHERE user_id=ANY($1)
                AND workflow_state='active' AND {field} IS NOT NULL ORDER BY user_id,(account_id=$2) DESC,position"
            ))
            .bind(users)
            .bind(self.root)
            .fetch_all(pool)
            .await?
        };
        let suffix = self.settings["microsoft_sync_login_attribute_suffix"]
            .as_str()
            .unwrap_or_default();
        let remote = self.settings["microsoft_sync_remote_attribute"]
            .as_str()
            .unwrap_or("userPrincipalName");
        if !matches!(remote, "userPrincipalName" | "mail" | "mailNickname") {
            return Err(Failure::internal("Invalid Microsoft remote attribute"));
        }
        let mut mapped = IndexSet::new();
        for batch in values.chunks(15) {
            let names = batch
                .iter()
                .map(|(_, s)| format!("{s}{suffix}").to_lowercase())
                .collect::<Vec<_>>();
            let quoted = names
                .iter()
                .map(|s| quote(s))
                .collect::<IndexSet<_>>()
                .into_iter()
                .collect::<Vec<_>>()
                .join(", ");
            let found = self
                .graph
                .list(
                    "users",
                    &[
                        ("$filter", &format!("{remote} in ({quoted})")),
                        ("$select", &format!("id,{remote}")),
                    ],
                )
                .await?;
            let mut tx = pool.begin().await?;
            for item in found {
                let key = item[remote].as_str().unwrap_or_default().to_lowercase();
                if !names.contains(&key) {
                    return Err(Failure::internal("Unexpected user returned by Microsoft Graph"));
                }
                for ((user, _), name) in batch.iter().zip(&names) {
                    if name != &key {
                        continue;
                    }
                    sqlx::query("INSERT INTO microsoft_sync_user_mappings(root_account_id,user_id,aad_id,created_at,updated_at,needs_updating)
                        VALUES($1,$2,$3,$4,$4,false) ON CONFLICT(user_id,root_account_id) DO UPDATE SET
                        aad_id=excluded.aad_id,created_at=excluded.created_at,updated_at=excluded.updated_at,needs_updating=false")
                        .bind(self.root).bind(user).bind(id(&item)?).bind(self.job.env.now()).execute(&mut *tx).await?;
                    mapped.insert(*user);
                }
            }
            let current = Self::settings(self.job, self.root).await?;
            if [
                "microsoft_sync_tenant",
                "microsoft_sync_login_attribute",
                "microsoft_sync_login_attribute_suffix",
                "microsoft_sync_remote_attribute",
            ]
            .iter()
            .any(|key| current[*key] != self.settings[*key])
            {
                return Err(Failure::cancel(
                    "UserMapping::AccountSettingsChanged",
                    "The account-wide sync settings were changed while syncing. Please attempt the sync again.",
                ));
            }
            tx.commit().await?;
        }
        let missing = users
            .iter()
            .copied()
            .filter(|id| !mapped.contains(id))
            .collect::<Vec<_>>();
        sqlx::query(
            "DELETE FROM microsoft_sync_user_mappings WHERE root_account_id=$1 AND user_id=ANY($2) AND needs_updating",
        )
        .bind(self.root)
        .bind(&missing)
        .execute(pool)
        .await?;
        self.debug(&format!("Using login attribute: {label}"), vec![]);
        let valid = values.iter().map(|(id, _)| *id).collect::<IndexSet<_>>();
        self.filtered(
            &missing
                .iter()
                .copied()
                .filter(|id| !valid.contains(id))
                .collect::<Vec<_>>(),
            false,
        );
        if let Some(label) = match self.settings["microsoft_sync_remote_attribute"].as_str() {
            Some("mail") => Some("email address (mail)"),
            Some("mailNickname") => Some("mail nickname"),
            Some("userPrincipalName") => Some("User Principal Name (UPN)"),
            _ => None,
        } {
            self.debug(
                &format!("Looking up Microsoft users by remote attribute: {label}"),
                vec![],
            );
        }
        self.filtered(
            &missing
                .iter()
                .copied()
                .filter(|id| valid.contains(id))
                .collect::<Vec<_>>(),
            true,
        );
        self.save_debug().await
    }
    fn filtered(&mut self, users: &[i64], aad: bool) {
        if users.is_empty() {
            return;
        }
        let mut data = vec![];
        let msg = if users.len() == 1 {
            if aad {
                "One Canvas user without corresponding Microsoft user:"
            } else {
                "One user without valid login attribute:"
            }
        } else {
            data.push((sym("n_users"), R::Int(users.len() as i64)));
            if users.len() > 5 {
                data.push((sym("n_shown"), R::Int(5)));
                if aad {
                    "%{n_users} Canvas users without corresponding Microsoft user. First %{n_shown}:"
                } else {
                    "%{n_users} users without valid login attribute. First %{n_shown}:"
                }
            } else if aad {
                "%{n_users} Canvas users without corresponding Microsoft user:"
            } else {
                "%{n_users} users without valid login attribute:"
            }
        };
        self.debug(msg, data);
        if let Some(R::Hash(fields)) = self.debug.last_mut() {
            fields.push((
                sym("user_ids"),
                R::Array(users.iter().take(5).copied().map(R::Int).collect()),
            ));
        }
    }
    async fn full_diff(&mut self) -> Result<()> {
        let group = self.remote()?;
        let mut remote = vec![];
        for role in ["members", "owners"] {
            let list = self
                .graph
                .list(&format!("groups/{group}/{role}"), &[("$select", "id"), ("$top", "999")])
                .await?;
            remote.push(list.iter().map(id).collect::<Result<IndexSet<_>>>()?);
        }
        let local:Vec<(String,bool)>=sqlx::query_as(&format!("SELECT m.aad_id,e.owner FROM ({ENROLLED}) e JOIN microsoft_sync_user_mappings m ON m.user_id=e.user_id AND m.root_account_id=$2"))
            .bind(self.course).bind(self.root).fetch_all(self.job.env.pool).await?;
        let (mut owners, mut members) = (IndexSet::new(), IndexSet::new());
        for (aad, owner) in local {
            if owner {
                owners.insert(aad);
            } else {
                members.insert(aad);
            }
        }
        let all = owners.union(&members).cloned().collect::<IndexSet<_>>();
        self.diff = Diff {
            add_members: &all - &remote[0],
            add_owners: &owners - &remote[1],
            remove_members: &remote[0] - &all,
            remove_owners: &remote[1] - &owners,
            members: all.len(),
            owners: owners.len(),
        };
        Ok(())
    }
    async fn execute(&mut self) -> Result<()> {
        let group = self.remote()?;
        let diff = std::mem::take(&mut self.diff);
        self.graph
            .change(
                &group,
                false,
                &diff.remove_members.into_iter().collect::<Vec<_>>(),
                &diff.remove_owners.into_iter().collect::<Vec<_>>(),
            )
            .await?;
        let missing = self
            .graph
            .change(
                &group,
                true,
                &diff.add_members.into_iter().collect::<Vec<_>>(),
                &diff.add_owners.into_iter().collect::<Vec<_>>(),
            )
            .await?;
        if !missing.is_empty() {
            sqlx::query("DELETE FROM microsoft_sync_user_mappings WHERE root_account_id=$1 AND aad_id=ANY($2)")
                .bind(self.root)
                .bind(missing)
                .execute(self.job.env.pool)
                .await?;
        }
        Ok(())
    }
    async fn partial(&mut self) -> Result<Next> {
        if let Some(error) = self
            .last_error
            .as_deref()
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            && error["extra_metadata"]["step"]
                .as_str()
                .is_some_and(|s| s != "step_partial_sync")
        {
            return Ok(Next::Ignore);
        }
        let pool = self.job.env.pool;
        let changes:Vec<(i64,String,NaiveDateTime)>=sqlx::query_as("SELECT user_id,enrollment_type,updated_at FROM microsoft_sync_partial_sync_changes WHERE course_id=$1 LIMIT 501")
            .bind(self.course).fetch_all(pool).await?;
        if self.remote.is_none() || changes.len() > 500 {
            return Ok(Next::Continue("step_full_sync_prerequisites"));
        }
        if changes.is_empty() {
            return Ok(Next::Done);
        }
        let mut roles = IndexMap::<i64, bool>::new();
        for (user, role, _) in &changes {
            *roles.entry(*user).or_default() |= role == "owner";
        }
        let users = roles.keys().copied().collect::<Vec<_>>();
        let unmapped:Vec<i64>=sqlx::query_scalar("SELECT unnest($1::bigint[]) EXCEPT SELECT user_id FROM microsoft_sync_user_mappings WHERE root_account_id=$2 AND user_id=ANY($1)")
            .bind(&users).bind(self.root).fetch_all(pool).await?;
        self.mappings(&unmapped).await?;
        let rows:Vec<(i64,String,bool,bool)>=sqlx::query_as(&format!("SELECT m.user_id,m.aad_id,coalesce(bool_or(e.owner),false),coalesce(bool_or(NOT e.owner),false)
            FROM microsoft_sync_user_mappings m LEFT JOIN ({ENROLLED}) e ON e.user_id=m.user_id WHERE m.root_account_id=$2 AND m.user_id=ANY($3) GROUP BY m.user_id,m.aad_id"))
            .bind(self.course).bind(self.root).bind(users).fetch_all(pool).await?;
        for (user, aad, owner, member) in rows {
            if roles[&user] {
                if owner {
                    self.diff.add_owners.insert(aad.clone());
                } else {
                    self.diff.remove_owners.insert(aad.clone());
                }
            }
            if member || (owner && roles[&user]) {
                self.diff.add_members.insert(aad);
            } else if !owner {
                self.diff.remove_members.insert(aad);
            }
        }
        self.execute().await?;
        let mut tx = pool.begin().await?;
        for (user, role, updated) in changes {
            sqlx::query("DELETE FROM microsoft_sync_partial_sync_changes WHERE course_id=$1 AND user_id=$2 AND enrollment_type=$3 AND updated_at=$4")
                .bind(self.course).bind(user).bind(role).bind(updated).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(Next::Done)
    }
}
