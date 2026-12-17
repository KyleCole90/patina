//! Initial inserts for plain Canvas assets in an empty destination course.
//! The caller owns the import transaction, link resolution and course callbacks.
use super::{Asset, import_assets};
use canvas_db::{
    assignment_versions as versions, assignments_store as assignments, pages_store as pages,
};
use canvas_jobs::worker::JobError;
use canvas_web_core::routes::{calendar::tz::CalTz, pages::json::page_version_yaml};
use chrono::NaiveDateTime;
use serde_json::Value;
use sqlx::{Postgres, Transaction};

fn required<'a>(item: &'a Value, name: &str) -> Result<&'a str, JobError> {
    item[name]
        .as_str()
        .ok_or_else(|| JobError::new(format!("missing {name}")))
}

pub struct Destination {
    pub course_id: i64,
    pub root_account_id: i64,
    pub wiki_id: i64,
}

impl Destination {
    pub async fn insert_assets(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        data: &Value,
        settings: &mut Value,
        now: NaiveDateTime,
    ) -> Result<(), JobError> {
        let valid: Option<i64> = sqlx::query_scalar(
            "SELECT c.id FROM public.courses c JOIN public.wikis w ON w.id=c.wiki_id
            WHERE c.id=$1 AND c.root_account_id=$2 AND w.id=$3
            AND NOT EXISTS (SELECT FROM public.assignment_groups WHERE context_type='Course' AND context_id=c.id)
            AND NOT EXISTS (SELECT FROM public.wiki_pages WHERE wiki_id=w.id)
            AND NOT EXISTS (SELECT FROM public.assignments WHERE context_type='Course' AND context_id=c.id)
            FOR UPDATE OF c",
        )
            .bind(self.course_id).bind(self.root_account_id).bind(self.wiki_id).fetch_optional(&mut **tx).await?;
        if valid.is_none() {
            return Err(JobError::new("expected an empty course with a wiki"));
        }
        import_assets(data, settings, async |asset| match asset {
            Asset::AssignmentGroup(item) => self.group(tx, item, now).await,
            Asset::WikiPage(item) => self.page(tx, item, now).await,
            Asset::Assignment { data, group_id } => self.assignment(tx, data, group_id, now).await,
        })
        .await
    }

    async fn group(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        item: &Value,
        now: NaiveDateTime,
    ) -> Result<i64, JobError> {
        let mut rules = String::new();
        for rule in item["rules"].as_array().into_iter().flatten() {
            match required(rule, "drop_type")? {
                kind @ ("drop_lowest" | "drop_highest") => {
                    rules.push_str(&format!("{kind}:{}\n", rule["drop_count"]))
                }
                _ => return Err(JobError::new("unsupported assignment group rule")),
            }
        }
        // The migration suppresses course touches and sets migration_id on
        // the initial save, unlike the ordinary group creation endpoint.
        Ok(sqlx::query_scalar("INSERT INTO public.assignment_groups (context_type,context_id,context_code,root_account_id,
          name,default_assignment_name,migration_id,position,group_weight,rules,workflow_state,created_at,updated_at)
          VALUES ('Course',$1,$2,$3,$4,'Assignment',$5,$6,$7,NULLIF($8,''),'available',$9,$9) RETURNING id")
           .bind(self.course_id).bind(format!("course_{}",self.course_id)).bind(self.root_account_id)
           .bind(required(item,"title")?).bind(required(item,"migration_id")?).bind(item["position"].as_i64())
           .bind(item["group_weight"].as_f64()).bind(rules).bind(now).fetch_one(&mut **tx).await?)
    }

    async fn page(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        item: &Value,
        now: NaiveDateTime,
    ) -> Result<i64, JobError> {
        if [
            "assignment",
            "block_editor",
            "todo_date",
            "publish_at",
            "lock_at",
            "unlock_at",
        ]
        .iter()
        .any(|k| !item[*k].is_null())
            || item["front_page"] == true
        {
            return Err(JobError::new("unsupported page settings"));
        }
        let url = required(item, "url_name")?;
        let mut page = pages::insert_wiki_page(
            tx,
            &pages::NewWikiPage {
                wiki_id: self.wiki_id,
                context_type: "Course",
                context_id: self.course_id,
                root_account_id: self.root_account_id,
                title: required(item, "title")?,
                url,
                body: item["text"].as_str(),
                workflow_state: required(item, "workflow_state")?,
                user_id: None,
                editing_roles: item["editing_roles"].as_str(),
                protected_editing: false,
                todo_date: None,
                publish_at: None,
                now,
            },
        )
        .await?;
        page.migration_id = Some(required(item, "migration_id")?.into());
        sqlx::query("UPDATE public.wiki_pages SET migration_id=$2 WHERE id=$1")
            .bind(page.id)
            .bind(&page.migration_id)
            .execute(&mut **tx)
            .await?;
        page.current_lookup_id = Some(
            pages::create_lookup(
                tx,
                page.id,
                "Course",
                self.course_id,
                self.root_account_id,
                url,
                now,
            )
            .await?,
        );
        let yaml = page_version_yaml(tx, &page, true, &[], &CalTz::utc())
            .await
            .map_err(|e| JobError::new(e.0))?;
        pages::insert_version(tx, page.id, &yaml, now).await?;
        Ok(page.id)
    }

    async fn assignment(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        item: &Value,
        group: Option<i64>,
        now: NaiveDateTime,
    ) -> Result<i64, JobError> {
        let flag = |name: &str| item[name].as_bool().unwrap_or(false);
        let number = |name: &str| item[name].as_i64().and_then(|v| i32::try_from(v).ok());
        let types = required(item, "submission_types")?;
        if !types.split(',').all(|t| {
            matches!(
                t,
                "online_text_entry" | "online_upload" | "online_url" | "on_paper" | "none"
            )
        }) || [
            "due_at",
            "lock_at",
            "unlock_at",
            "peer_reviews_due_at",
            "rubric_migration_id",
            "grading_standard_migration_id",
            "assignment_overrides",
        ]
        .iter()
        .any(|k| !item[*k].is_null())
            || [
                "moderated_grading",
                "anonymous_grading",
                "has_group_category",
                "turnitin_enabled",
                "vericite_enabled",
            ]
            .iter()
            .any(|k| flag(k))
        {
            return Err(JobError::new("unsupported assignment settings"));
        }
        let uuid = canvas_web_core::routes::assignments::random_uuid_v4()
            .map_err(|e| JobError::new(e.0))?;
        let id = assignments::create_assignment_in(
            tx,
            &assignments::NewAssignmentRow {
                course_id: self.course_id,
                root_account_id: Some(self.root_account_id),
                assignment_group_id: group
                    .ok_or_else(|| JobError::new("missing assignment group"))?,
                title: required(item, "title")?,
                description: item["description"].as_str(),
                position: number("position"),
                points_possible: item["points_possible"].as_f64(),
                grading_type: required(item, "grading_type")?,
                grading_standard_id: None,
                submission_types: types,
                workflow_state: required(item, "workflow_state")?,
                due_at: None,
                unlock_at: None,
                lock_at: None,
                all_day: false,
                all_day_date: None,
                only_visible_to_overrides: flag("only_visible_to_overrides"),
                omit_from_final_grade: flag("omit_from_final_grade"),
                hide_in_gradebook: flag("hide_in_gradebook"),
                post_to_sis: flag("post_to_sis"),
                peer_reviews: flag("peer_reviews"),
                automatic_peer_reviews: flag("automatic_peer_reviews"),
                peer_review_count: number("peer_review_count").unwrap_or(0),
                peer_reviews_due_at: None,
                intra_group_peer_reviews: flag("intra_group_peer_reviews"),
                anonymous_peer_reviews: flag("anonymous_peer_reviews"),
                group_category_id: None,
                grade_group_students_individually: flag("grade_group_students_individually"),
                allowed_attempts: number("allowed_attempts"),
                allowed_extensions: item["allowed_extensions"]
                    .as_str()
                    .filter(|s| !s.is_empty()),
                important_dates: false,
                sis_source_id: None,
                integration_id: None,
                integration_data: None,
                lti_context_id: &uuid,
                time_zone_edited: item["time_zone_edited"].as_str(),
                muted: true,
                now,
            },
        )
        .await?;
        sqlx::query("UPDATE public.assignments SET migration_id=$2,freeze_on_copy=$3 WHERE id=$1")
            .bind(id)
            .bind(required(item, "migration_id")?)
            .bind(flag("freeze_on_copy"))
            .execute(&mut **tx)
            .await?;
        sqlx::query("INSERT INTO public.post_policies (course_id,assignment_id,post_manually,root_account_id,created_at,updated_at) VALUES ($1,$2,$3,$4,$5,$5)")
            .bind(self.course_id).bind(id).bind(item["post_policy"]["post_manually"].as_bool().unwrap_or(false)).bind(self.root_account_id).bind(now).execute(&mut **tx).await?;
        let attrs = versions::load_row_attrs(tx, "assignments", id)
            .await
            .map_err(|e| JobError::new(format!("{e:?}")))?;
        versions::insert_version(tx, id, &attrs.new_record_version_yaml(), now).await?;
        Ok(id)
    }
}

#[tokio::test]
#[ignore = "requires a private slot seeded by scripts/jobs-courses/import_assets.rb"]
async fn initial_assets_match_rails() {
    let log = std::fs::read_to_string(std::env::var("CANVAS_ASSETS_ORACLE").unwrap()).unwrap();
    let field = |prefix: &str| log.lines().find_map(|l| l.strip_prefix(prefix)).unwrap();
    let [course_id, root_account_id, wiki_id]: [i64; 3] =
        serde_json::from_str(field("TARGET ")).unwrap();
    let now = field("NOW ").parse().unwrap();
    let target = Destination {
        course_id,
        root_account_id,
        wiki_id,
    };
    let pool = sqlx::PgPool::connect(&std::env::var("CANVAS_RUST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let mut tx = pool.begin().await.unwrap();
    use base64::{Engine, engine::general_purpose::STANDARD};
    let original = super::tests::members(STANDARD.decode(field("SOURCE ")).unwrap());
    let expected: Value = serde_json::from_str(field("DATA ")).unwrap();
    let (data, _) =
        super::convert(&original, expected["export_folder_path"].as_str().unwrap()).unwrap();
    assert_eq!(data, expected);
    let mut settings = serde_json::json!({"migration_ids_to_import":{"copy":{"everything":true}}});
    target
        .insert_assets(&mut tx, &data, &mut settings, now)
        .await
        .unwrap();
    let mut ids = std::collections::HashMap::new();
    let mut version_map = vec![];
    for table in [
        "assignment_groups",
        "wiki_page_lookups",
        "wiki_pages",
        "assignments",
        "post_policies",
    ] {
        let filter = if table == "post_policies" {
            "course_id=$1 AND assignment_id IS NOT NULL"
        } else {
            "context_type='Course' AND context_id=$1"
        };
        let actual: Vec<Value> = sqlx::query_scalar(&format!(
            "SELECT to_jsonb(t) FROM public.{table} t WHERE {filter}"
        ))
        .bind(course_id)
        .fetch_all(&mut *tx)
        .await
        .unwrap();
        assert_eq!(actual.len(), 1, "{table}");
        let row = &actual[0];
        let mut expected: Value = serde_json::from_str(field(&format!("ROW {table} "))).unwrap();
        ids.insert(table, row["id"].clone());
        version_map.push((
            format!("\nid: {}\n", expected["id"]),
            format!("\nid: {}\n", row["id"]),
            table,
        ));
        expected["id"] = row["id"].clone();
        for (name, foreign) in [
            ("assignment_group_id", "assignment_groups"),
            ("current_lookup_id", "wiki_page_lookups"),
            ("assignment_id", "assignments"),
            ("wiki_page_id", "wiki_pages"),
        ] {
            if !expected[name].is_null() {
                let id = if foreign == "wiki_pages" {
                    settings["imported_assets"]["WikiPage"]
                        .as_str()
                        .unwrap()
                        .parse::<i64>()
                        .unwrap()
                        .into()
                } else {
                    ids[foreign].clone()
                };
                version_map.push((
                    format!("\n{name}: {}\n", expected[name]),
                    format!("\n{name}: {id}\n"),
                    "both",
                ));
                expected[name] = id;
            }
        }
        if table == "assignments" {
            assert_eq!(row["lti_context_id"].as_str().unwrap().len(), 36);
            version_map.push((
                expected["lti_context_id"].as_str().unwrap().to_string(),
                row["lti_context_id"].as_str().unwrap().to_string(),
                "both",
            ));
            expected["lti_context_id"] = row["lti_context_id"].clone();
        }
        assert_eq!(*row, expected, "{table}");
    }
    for (kind, table) in [("WikiPage", "wiki_pages"), ("Assignment", "assignments")] {
        let mut expected: String =
            serde_json::from_str(field(&format!("VERSION {kind} "))).unwrap();
        for (old, new, scope) in &version_map {
            if *scope == "both" || *scope == table {
                expected = expected.replace(old, new);
            }
        }
        let yaml: Vec<String> = sqlx::query_scalar(
            "SELECT yaml FROM public.versions WHERE versionable_type=$1 AND versionable_id=$2",
        )
        .bind(kind)
        .bind(ids[table].as_i64().unwrap())
        .fetch_all(&mut *tx)
        .await
        .unwrap();
        assert_eq!(yaml, vec![expected], "{kind}");
    }
    // A second initial insert must never create duplicates in a populated course.
    assert!(
        target
            .insert_assets(&mut tx, &data, &mut settings, now)
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();
}
