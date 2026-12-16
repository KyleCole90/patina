use crate::Result;
use chrono::{Datelike, NaiveDate};
use sqlx::{Connection, Executor, PgConnection, query, query_as, query_scalar};

pub async fn account(db: &mut PgConnection, site_admin: bool) -> Result<()> {
    let (name, key) = if site_admin {
        ("Site Admin", "site_admin_account_id")
    } else {
        ("Default Account", "default_account_id")
    };
    let sql = include_str!("../sql/default_account.sql")
        .replace("@name", name)
        .replace("@setting", key);
    db.execute(sql.as_str()).await?;
    Ok(())
}

pub async fn install(db: &mut PgConnection, environment: &str) -> Result<()> {
    let test = environment == "test";
    let mut tx = db.begin().await?;
    let db = &mut *tx;
    let populated:bool=query_scalar("SELECT EXISTS(SELECT FROM users) OR EXISTS(SELECT FROM accounts WHERE id<>0 AND id IS DISTINCT FROM (SELECT value::bigint FROM settings WHERE name='default_account_id')) OR EXISTS(SELECT FROM settings WHERE name='usage_statistics_collection')").fetch_one(&mut *db).await?;
    if populated {
        return Err("Initial setup requires a fresh installation".into());
    }
    if !test || std::env::var_os("CANVAS_SECURITY_CONFIG").is_some() {
        crate::installer::check_key(db, environment).await?;
    }
    let answers = crate::installer::Answers::read(test)?;
    for (site_admin, setting) in [
        (false, "default_account_id"),
        (true, "site_admin_account_id"),
    ] {
        account(db, site_admin).await?;
        if environment == "production" {
            crate::installer::queue_chain_clear(db, setting).await?;
        }
    }
    answers
        .create_admin(db, environment == "production")
        .await?;
    if let Some(name) = answers.name {
        query("UPDATE accounts SET name=$1 WHERE id=(SELECT value::bigint FROM settings WHERE name='default_account_id')")
            .bind(name).execute(&mut *db).await?;
    }
    let stats = answers.stats;
    for (name, value) in [
        ("usage_statistics_collection", stats.as_str()),
        ("support_multiple_account_types", "false"),
        ("show_opensource_linkback", "true"),
    ] {
        query("INSERT INTO settings(name,value,created_at,updated_at) VALUES($1,$2,now(),now())")
            .bind(name)
            .bind(value)
            .execute(&mut *db)
            .await?;
        if !test && name == "usage_statistics_collection" {
            db.execute("INSERT INTO settings(name,value,created_at,updated_at) VALUES('installation_uuid',gen_random_uuid()::text,now(),now()) ON CONFLICT(name) DO NOTHING").await?;
        }
    }
    let yesterday: NaiveDate = query_scalar("SELECT current_date-1")
        .fetch_one(&mut *db)
        .await?;
    let time = yesterday
        .and_hms_opt(23, 59, 0)
        .unwrap()
        .and_utc()
        .timestamp_millis();
    let (year, month, week) = (
        yesterday.year(),
        yesterday.month(),
        yesterday.iso_week().week(),
    );
    let accounts: Vec<(i64, String)> = query_as(
        "SELECT id,name FROM accounts WHERE id<>0 ORDER BY CASE WHEN $1 THEN id ELSE -id END",
    )
    .bind(test)
    .fetch_all(&mut *db)
    .await?;
    for (id, name) in accounts {
        let empty = r#""courses":0,"teachers":0,"students":0,"users":0,"files":0,"files_size":0,"media_files":0,"media_files_size":0"#;
        let name = serde_json::to_string(&name)?;
        let detail = format!(
            r#"{{"generated_at":{time},"id":{id},"name":{name},"external_status":"active",{empty}}}"#
        );
        let counts = format!(r#""institutions":null,{empty}"#);
        let progressive = format!(
            r#"{{"yearly":[{{"year":{year},{counts}}}],"monthly":[{{"year":{year},"month":{month},{counts}}}],"weekly":[{{"year":{year},"month":{month},"week":{week},{counts}}}],"generated_at":{time}}}"#
        );
        for (kind, data) in [
            ("counts_detailed", detail),
            ("counts_progressive_detailed", progressive),
        ] {
            query("INSERT INTO report_snapshots(report_type,data,created_at,updated_at,account_id) VALUES ($1,$2,current_date-1+time '23:59',now(),$3)")
                .bind(kind).bind(data).bind(id).execute(&mut *db).await?;
        }
    }
    db.execute(include_str!("../sql/notifications.sql")).await?;
    db.execute("UPDATE notifications SET priority=false WHERE name IN ('Pseudonym Suspended After Failed Login','Access Token Expiring Soon')").await?;
    tx.commit().await?;
    println!("Notifications Loaded\n\nInitial data loaded");
    Ok(())
}
