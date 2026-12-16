use crate::{Result, qualify};
use chrono::{Datelike, Days, Months, NaiveDate};
use sha2::{Digest, Sha256};
use sqlx::{Executor, PgConnection};

pub async fn create(db: &mut PgConnection, schema: &str) -> Result<()> {
    let today: NaiveDate = sqlx::query_scalar("SELECT current_date")
        .fetch_one(&mut *db)
        .await?;
    for template in include_str!("../sql/partitions.sql")
        .split("-- partition ")
        .skip(1)
    {
        let (table, sql) = template.split_once(";\n").unwrap();
        let weekly = table == "messages";
        let count = if weekly || table == "quiz_submission_events" {
            3
        } else {
            2
        };
        let mut start = if weekly {
            today - Days::new(today.weekday().num_days_from_monday().into())
        } else {
            today.with_day(1).unwrap()
        };
        for _ in 0..count {
            let end = if weekly {
                start + Days::new(7)
            } else {
                start + Months::new(1)
            };
            let suffix = start
                .format(if weekly { "%G_%V" } else { "%Y_%-m" })
                .to_string();
            let mut ddl = sql
                .replace("@suffix", &suffix)
                .replace("@start", &start.to_string())
                .replace("@end", &end.to_string());
            // Rails derives each FK name from the child table and FK column.
            for line in sql.lines().filter(|l| l.contains("@fk")) {
                let column = line
                    .split_once("FOREIGN KEY (\"")
                    .unwrap()
                    .1
                    .split('"')
                    .next()
                    .unwrap();
                let hash = Sha256::digest(format!("{table}_{suffix}_{column}_fk"));
                ddl = ddl.replacen(
                    "@fk",
                    &format!("fk_rails_{}", &format!("{hash:x}")[..10]),
                    1,
                );
            }
            db.execute(qualify(&ddl, schema).as_str()).await?;
            start = end;
        }
    }
    Ok(())
}
