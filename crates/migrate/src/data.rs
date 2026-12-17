use crate::{Result, partitions, qualify};
use sqlx::{Executor, PgConnection, query_scalar};

pub async fn run(
    db: &mut PgConnection,
    version: &str,
    environment: &str,
    schema: &str,
    is_default: bool,
) -> Result<()> {
    if version == "20260203134857" && environment == "development" {
        crate::setup::account(db, false).await?;
    }
    canvas_migrate::run(db, version, environment).await?;
    match version {
        "20101201000099" => {
            let old: bool = query_scalar(
                "SELECT EXISTS(SELECT FROM schema_migrations WHERE version='20101210192618')
                AND NOT EXISTS(SELECT FROM schema_migrations WHERE version='20251228084313')",
            )
            .fetch_one(&mut *db)
            .await?;
            if old {
                return Err("Upgrade to a version including migration 20251228084313 first".into());
            }
        }
        "20111111214312" => {
            db.execute("SET CONSTRAINTS fk_rails_5de7ad5dec DEFERRED;
                WITH token AS (SELECT left(replace(gen_random_uuid()::text || gen_random_uuid()::text,'-',''),40) AS uuid)
                INSERT INTO accounts(id,name,created_at,updated_at,workflow_state,root_account_id,allow_sis_import,uuid,stuck_sis_fields,lti_guid)
                SELECT 0,'Dummy Root Account',now(),now(),'deleted',0,true,uuid,'name',uuid || ':canvas-lms' FROM token
                ON CONFLICT (id) DO NOTHING;
                SET CONSTRAINTS fk_rails_5de7ad5dec IMMEDIATE;").await?;
            if is_default {
                db.execute("INSERT INTO switchman_shards(\"default\",created_at,updated_at)
                SELECT true,now(),now() WHERE NOT EXISTS(SELECT FROM switchman_shards WHERE \"default\")").await?;
            }
            if environment != "test" {
                db.execute(include_str!("../sql/development.sql")).await?;
                if environment == "production" {
                    canvas_migrate::jobs::initial(db).await?;
                }
            }
        }
        "20141109202906" => partitions::create(db, schema).await?,
        "20260217175943" => {
            let sql = qualify(include_str!("../sql/duplicates.sql"), schema);
            let (update, delete) = sql.split_once('\n').unwrap();
            db.execute(update).await?;
            loop {
                db.execute("BEGIN; SET LOCAL inst.max_update_limit=10000")
                    .await?;
                let rows = db.execute(delete).await?.rows_affected();
                db.execute("COMMIT").await?;
                if rows < 10000 {
                    break;
                }
            }
        }
        "937157303960263479" | "937157303960263480" => {
            crate::brand::regenerate(db, environment).await?
        }
        "20260331180231" | "20260427000000" if environment != "test" && is_default => {
            let name = if version == "20260331180231" {
                "Pseudonym Suspended After Failed Login"
            } else {
                "Access Token Expiring Soon"
            };
            sqlx::query("INSERT INTO notifications(name,subject,category,delay_for,created_at,updated_at,priority) SELECT $1,'No Subject','Registration',0,now(),now(),true WHERE NOT EXISTS(SELECT FROM notifications WHERE name=$1)").bind(name).execute(&mut *db).await?;
        }
        "99999999999999999999" => {
            db.execute(include_str!("../sql/test_empty.sql")).await?;
        }
        _ => {}
    }
    Ok(())
}
