//! Compare the local LTI registration with the template's effective binding.
use crate::Result;
use canvas_core::id::IDS_PER_SHARD;
use sqlx::{PgPool, Row};
use std::{fmt::Write, fs};

fn csv(s: &str) -> String {
    if s.is_empty() || s.contains([',', '"', '\r', '\n']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_owned()
    }
}

pub async fn report(pool: &PgPool, path: Option<&str>) -> Result<()> {
    let default = canvas_db::shards::default_shard_id(pool).await?;
    let site = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .map(|a| a.id);
    let mut output = String::from(
        "account_id,account_name,template_registration_id,template_registration_name,local_registration_id,local_registration_name,binding_state,local_reg_state\n",
    );
    let mut count = 0;
    // Templates live on the default shard. Bindings live beside the
    // account. PostgreSQL quotes the namespace before it enters the query.
    let shards: Vec<(i64, String)> = sqlx::query_as(
        r#"SELECT id, CASE WHEN "default" THEN 'public' ELSE quote_ident(name) END
           FROM public.switchman_shards ORDER BY id"#,
    )
    .fetch_all(pool)
    .await?;
    for (shard, schema) in shards {
        let sql = format!(
            r#"
          SELECT a.id, a.name, t.id, t.name, l.id, l.name,
                 COALESCE(s.workflow_state,b.workflow_state,'none'), l.workflow_state
          FROM {schema}.lti_registrations l
          JOIN {schema}.accounts a ON a.id=l.account_id
          JOIN public.lti_registrations t ON
              t.id=CASE WHEN l.template_registration_id / $1 = $2
                        THEN l.template_registration_id % $1 ELSE l.template_registration_id END
          LEFT JOIN public.lti_registration_account_bindings s ON
              t.account_id=$3 AND s.account_id=t.account_id AND s.registration_id=t.id
              AND s.workflow_state <> 'allow'
          LEFT JOIN {schema}.lti_registration_account_bindings b ON
              b.account_id=COALESCE(NULLIF(a.root_account_id,0),a.id)
              AND b.registration_id=l.template_registration_id
          WHERE l.workflow_state <> 'deleted' AND l.template_registration_id IS NOT NULL
            AND (COALESCE(s.workflow_state,b.workflow_state,'none')='on') <> (l.workflow_state='active')
          ORDER BY l.id"#
        );
        for row in sqlx::query(&sql)
            .bind(IDS_PER_SHARD)
            .bind(default)
            .bind(site)
            .fetch_all(pool)
            .await?
        {
            let global = |idx, source: i64| -> Result<i64> {
                let id: i64 = row.try_get(idx)?;
                Ok(if id >= IDS_PER_SHARD {
                    id
                } else {
                    source * IDS_PER_SHARD + id
                })
            };
            let text = |idx| -> Result<String> { Ok(csv(row.try_get::<&str, _>(idx)?)) };
            writeln!(
                output,
                "{},{},{},{},{},{},{},{}",
                global(0usize, shard)?,
                text(1usize)?,
                global(2, default)?,
                text(3)?,
                global(4, shard)?,
                text(5)?,
                text(6)?,
                text(7)?
            )?;
            count += 1;
        }
    }
    if count == 0 {
        println!("No mismatches found between account bindings and local registration states.");
    } else {
        println!("Found {count} mismatches between account binding and local registration state.");
        if let Some(file) = path {
            fs::write(file, output)?;
            println!("\nResults written to {file}");
        } else {
            print!("{output}");
        }
    }
    Ok(())
}

#[test]
fn csv_distinguishes_empty_strings_and_escapes_quotes() {
    assert_eq!(csv(""), "\"\"");
    assert_eq!(csv("North, \"West\""), "\"North, \"\"West\"\"\"");
    assert_eq!(csv("a\nb"), "\"a\nb\"");
}
