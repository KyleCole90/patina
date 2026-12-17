//! SIS and provisioning select the same records but project different columns.
use super::{PgPool, Result, parameters::Parameters, row};
use canvas_flags::{Env, Target};
use std::io::{Cursor, Write};
use zip::{ZipWriter, write::SimpleFileOptions};

const REPORTS: &[&str] = &[
    "users",
    "accounts",
    "terms",
    "courses",
    "sections",
    "enrollments",
    "groups",
    "group_membership",
    "group_categories",
    "xlist",
    "user_observers",
    "admins",
    "institutional_tag_categories",
    "institutional_tags",
    "institutional_tag_associations",
];

pub(super) struct Files {
    pub bytes: Vec<u8>,
    pub count: i64,
    pub names: String,
    pub zipped: bool,
}

pub(super) async fn export(
    pool: &PgPool,
    account: i64,
    root: i64,
    user: i64,
    kind: &str,
    registry: &canvas_flags::Registry,
    params: &Parameters,
    inline: bool,
) -> Result<Files> {
    let use_default_courses = inline && !params.any_sis_selected();
    let selected = REPORTS
        .iter()
        .copied()
        .filter(|&name| {
            if use_default_courses {
                name == "courses"
            } else {
                params.enabled(name)
            }
        })
        .collect::<Vec<_>>();
    if selected.is_empty() {
        return Err("No SIS files selected".into());
    }
    let zipped = selected.len() > 1;
    let mut archive = ZipWriter::new(Cursor::new(Vec::new()));
    let mut bytes = vec![];
    let mut count = 0;
    for &name in &selected {
        let (csv, rows) = if name == "courses" {
            super::courses(pool, account, root, user, kind, registry, params).await?
        } else {
            table(pool, account, root, name, kind == "sis_export_csv", registry, params).await?
        };
        count = rows;
        if zipped {
            archive.start_file(
                format!("{name}.csv"),
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
            )?;
            archive.write_all(csv.as_bytes())?;
        } else {
            bytes = csv.into_bytes();
        }
    }
    if zipped {
        bytes = archive.finish()?.into_inner();
    }
    Ok(Files {
        bytes,
        count,
        zipped,
        names: selected.join(" "),
    })
}

// $1 is the root, $2 the requested account, $3 the optional term. Keep ancestry
// checks in the query so a subaccount never sees another subaccount's users.
const SCOPE:&str="WITH RECURSIVE tree AS (
    SELECT $2::bigint id UNION SELECT a.id FROM accounts a JOIN tree t ON a.parent_account_id=t.id
), visible_courses AS (
    SELECT c.* FROM courses c WHERE c.root_account_id=$1 AND ($3::bigint IS NULL OR c.enrollment_term_id=$3)
    AND ($1=$2 OR EXISTS(SELECT FROM course_account_associations ca WHERE ca.course_id=c.id AND ca.account_id=$2 AND ca.course_section_id IS NULL))
), logins AS (
    SELECT DISTINCT ON(user_id) user_id,sis_user_id FROM pseudonyms WHERE account_id=$1 AND (workflow_state<>'deleted' OR $4::bool)
    ORDER BY user_id,sis_user_id IS NULL,unique_id,position
), opts AS (SELECT $5::bool created,$6::bool sis)
";

async fn table(
    pool: &PgPool,
    account: i64,
    root: i64,
    name: &str,
    sis: bool,
    registry: &canvas_flags::Registry,
    params: &Parameters,
) -> Result<(String, i64)> {
    if name.starts_with("institutional_tag") {
        let env = Env {
            pool,
            registry,
            domain_root_account_id: Some(root),
            site_admin_id: canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id),
            local: super::super::app().test_mode,
        };
        let target = Target::load(&env, canvas_db::feature_flags::ContextRef::Account(root))
            .await
            .map_err(|canvas_flags::EvalError::Db(e)| e)?
            .ok_or("missing root")?;
        if !env
            .feature_enabled(&target, "institutional_tags")
            .await
            .map_err(|canvas_flags::EvalError::Db(e)| e)?
        {
            return Ok(("\n".into(), 0));
        }
    }
    let (provisioning,import,query)=match name {
        "users"=>("canvas_user_id,user_id,integration_id,authentication_provider_id,login_id,first_name,last_name,full_name,sortable_name,short_name,email,status,created_by_sis,uuid",
            "user_id,integration_id,authentication_provider_id,login_id,password,first_name,last_name,full_name,sortable_name,short_name,email,status",
            "SELECT ARRAY[p.user_id::text,p.sis_user_id,p.integration_id,p.authentication_provider_id::text,p.unique_id,
              CASE WHEN strpos(coalesce(u.sortable_name,''),',')>0 THEN btrim(split_part(u.sortable_name,',',2)) ELSE u.sortable_name END,
              CASE WHEN strpos(coalesce(u.sortable_name,''),',')>0 THEN btrim(split_part(u.sortable_name,',',1)) ELSE '' END,
              u.name,u.sortable_name,u.short_name,
             (SELECT path FROM communication_channels WHERE user_id=u.id AND path_type='email' AND workflow_state='active' ORDER BY position LIMIT 1),
             p.workflow_state,(p.sis_batch_id IS NOT NULL)::text,u.uuid]
             FROM pseudonyms p JOIN users u ON u.id=p.user_id WHERE p.account_id=$1
             AND (NOT $6 OR p.sis_user_id IS NOT NULL) AND (NOT $5 OR p.sis_batch_id IS NOT NULL)
             AND (p.workflow_state<>'deleted' OR ($4 AND p.sis_user_id IS NOT NULL))
             AND NOT EXISTS(SELECT FROM enrollments e WHERE e.user_id=u.id AND e.type='StudentViewEnrollment')
             AND ($1=$2 OR EXISTS(SELECT FROM user_account_associations ua WHERE ua.account_id=$2 AND ua.user_id=u.id)) ORDER BY p.id"),
        "accounts"=>("canvas_account_id,account_id,canvas_parent_id,parent_account_id,name,status,created_by_sis","account_id,parent_account_id,name,status",
            "SELECT ARRAY[a.id::text,a.sis_source_id,p.id::text,p.sis_source_id,a.name,a.workflow_state,(a.sis_batch_id IS NOT NULL)::text]
             FROM accounts a JOIN accounts p ON p.id=a.parent_account_id WHERE a.root_account_id=$1 AND ($1=$2 OR p.id=$2)
             AND (NOT $6 OR a.sis_source_id IS NOT NULL) AND (NOT $5 OR a.sis_batch_id IS NOT NULL)
             AND (a.workflow_state<>'deleted' OR ($4 AND a.sis_source_id IS NOT NULL)) ORDER BY a.id"),
        "terms"=>("canvas_term_id,term_id,name,status,start_date,end_date,created_by_sis","term_id,name,status,start_date,end_date",
            "SELECT ARRAY[id::text,sis_source_id,name,workflow_state,to_char(start_at,'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'),to_char(end_at,'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'),(sis_batch_id IS NOT NULL)::text]
             FROM enrollment_terms WHERE root_account_id=$1 AND (NOT $6 OR sis_source_id IS NOT NULL) AND (NOT $5 OR sis_batch_id IS NOT NULL)
             AND (workflow_state<>'deleted' OR ($4 AND sis_source_id IS NOT NULL)) ORDER BY id"),
        "sections"=>("canvas_section_id,section_id,canvas_course_id,course_id,integration_id,name,status,start_date,end_date,canvas_account_id,account_id,created_by_sis",
            "section_id,course_id,integration_id,name,status,start_date,end_date",
            "SELECT ARRAY[s.id::text,s.sis_source_id,c.id::text,c.sis_source_id,s.integration_id,s.name,s.workflow_state,
              CASE WHEN s.restrict_enrollments_to_section_dates THEN to_char(s.start_at,'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') END,
              CASE WHEN s.restrict_enrollments_to_section_dates THEN to_char(s.end_at,'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') END,
              a.id::text,a.sis_source_id,(s.sis_batch_id IS NOT NULL)::text]
             FROM course_sections s JOIN visible_courses c ON c.id=s.course_id JOIN accounts a ON a.id=c.account_id
             WHERE (NOT $6 OR (s.sis_source_id IS NOT NULL AND c.sis_source_id IS NOT NULL))
             AND (NOT $5 OR s.sis_batch_id IS NOT NULL) AND (s.workflow_state<>'deleted' OR ($4 AND s.sis_source_id IS NOT NULL))
             AND ($4 OR c.workflow_state<>'deleted') ORDER BY s.id"),
        "enrollments"=>("canvas_course_id,course_id,canvas_user_id,user_id,role,role_id,canvas_section_id,section_id,status,canvas_associated_user_id,associated_user_id,created_by_sis,base_role_type,limit_section_privileges,canvas_enrollment_id",
            "course_id,user_id,role,role_id,section_id,status,associated_user_id,limit_section_privileges",
            "SELECT ARRAY[c.id::text,c.sis_source_id,e.user_id::text,p.sis_user_id,
             CASE WHEN r.name=e.type THEN lower(replace(e.type,'Enrollment','')) ELSE r.name END,e.role_id::text,s.id::text,s.sis_source_id,
             CASE WHEN s.workflow_state='deleted' OR c.workflow_state='deleted' THEN 'deleted'
              WHEN es.state='completed' OR e.workflow_state='completed' THEN 'concluded'
              WHEN e.workflow_state='creation_pending' THEN 'invited' ELSE e.workflow_state END,
             e.associated_user_id::text,other.sis_user_id,(e.sis_batch_id IS NOT NULL)::text,e.type,e.limit_privileges_to_course_section::text,e.id::text]
             FROM enrollments e JOIN course_sections s ON s.id=e.course_section_id JOIN visible_courses c ON c.id=s.course_id
             JOIN enrollment_states es ON es.enrollment_id=e.id JOIN roles r ON r.id=e.role_id JOIN logins p ON p.user_id=e.user_id
             LEFT JOIN logins other ON other.user_id=e.associated_user_id WHERE e.root_account_id=$1 AND e.type<>'StudentViewEnrollment'
             AND (NOT $5 OR e.sis_batch_id IS NOT NULL) AND (NOT $6 OR (e.workflow_state NOT IN ('rejected','invited','creation_pending')
             AND (c.sis_source_id IS NOT NULL OR s.sis_source_id IS NOT NULL)))
             AND ($7::text[] IS NULL OR e.type=ANY($7)) AND ($8::text[] IS NULL OR e.workflow_state=ANY($8))
             AND CASE WHEN $4 THEN e.workflow_state<>'deleted' OR e.sis_batch_id IS NOT NULL ELSE e.workflow_state NOT IN ('deleted','completed') AND es.state<>'completed' END ORDER BY e.id"),
        "admins"=>("admin_user_name,canvas_user_id,user_id,canvas_account_id,account_id,role_id,role,status,created_by_sis","user_id,account_id,role_id,role,status",
            "SELECT ARRAY[u.name,u.id::text,p.sis_user_id,a.id::text,a.sis_source_id,r.id::text,r.name,au.workflow_state,(au.sis_batch_id IS NOT NULL)::text]
             FROM account_users au JOIN accounts a ON au.account_id=a.id JOIN users u ON au.user_id=u.id JOIN roles r ON r.id=au.role_id
             JOIN logins p ON p.user_id=u.id WHERE a.id IN (SELECT id FROM tree) AND (NOT $6 OR au.sis_batch_id IS NOT NULL)
             AND ($4 OR au.workflow_state<>'deleted') ORDER BY au.id"),
        "xlist"=>("canvas_xlist_course_id,xlist_course_id,canvas_section_id,section_id,status,canvas_nonxlist_course_id,nonxlist_course_id","xlist_course_id,section_id,status",
            "SELECT ARRAY[c.id::text,c.sis_source_id,s.id::text,s.sis_source_id,s.workflow_state,n.id::text,n.sis_source_id] FROM course_sections s
             JOIN visible_courses c ON c.id=s.course_id JOIN courses n ON n.id=s.nonxlist_course_id
             WHERE (NOT $5 OR s.sis_batch_id IS NOT NULL) AND (NOT $6 OR (s.sis_source_id IS NOT NULL AND c.sis_source_id IS NOT NULL))
             AND ($4 OR (s.workflow_state<>'deleted' AND c.workflow_state<>'deleted')) ORDER BY s.id"),
        "user_observers"=>("canvas_observer_id,observer_id,canvas_student_id,student_id,status,created_by_sis","observer_id,student_id,status",
            "SELECT ARRAY[o.observer_id::text,p.sis_user_id,o.user_id::text,s.sis_user_id,o.workflow_state,(o.sis_batch_id IS NOT NULL)::text]
             FROM user_observers o JOIN logins p ON p.user_id=o.observer_id JOIN logins s ON s.user_id=o.user_id WHERE o.root_account_id=$1
             AND (NOT ($5 OR $6) OR o.sis_batch_id IS NOT NULL) AND ($4 OR o.workflow_state<>'deleted')
             AND ($1=$2 OR EXISTS (SELECT FROM user_account_associations ua WHERE ua.user_id=o.user_id AND ua.account_id=$2)) ORDER BY o.id"),
        "groups"=>("canvas_group_id,group_id,canvas_group_category_id,group_category_id,canvas_account_id,account_id,canvas_course_id,course_id,name,status,created_by_sis,context_id,context_type,max_membership",
            "group_id,group_category_id,account_id,course_id,name,status",
            "SELECT ARRAY[g.id::text,g.sis_source_id,g.group_category_id::text,gc.sis_source_id,a.id::text,a.sis_source_id,c.id::text,c.sis_source_id,
             g.name,g.workflow_state,(g.sis_batch_id IS NOT NULL)::text,g.context_id::text,g.context_type,g.max_membership::text]
             FROM groups g LEFT JOIN group_categories gc ON gc.id=g.group_category_id
             LEFT JOIN accounts a ON g.context_type='Account' AND g.context_id=a.id LEFT JOIN visible_courses c ON g.context_type='Course' AND g.context_id=c.id
             WHERE g.root_account_id=$1 AND (a.id IN (SELECT id FROM tree) OR c.id IS NOT NULL)
             AND (NOT $6 OR g.sis_source_id IS NOT NULL) AND (NOT $5 OR g.sis_batch_id IS NOT NULL)
             AND (g.workflow_state<>'deleted' OR ($4 AND g.sis_source_id IS NOT NULL)) ORDER BY g.id"),
        "group_categories"=>("canvas_group_category_id,group_category_id,context_id,context_type,name,role,self_signup,group_limit,auto_leader,status,account_id,course_id",
            "group_category_id,account_id,course_id,category_name,status",
            "SELECT ARRAY[g.id::text,g.sis_source_id,g.context_id::text,g.context_type,g.name,g.role,g.self_signup::text,g.group_limit::text,g.auto_leader,
             CASE WHEN g.deleted_at IS NULL THEN 'active' ELSE 'deleted' END,a.sis_source_id,c.sis_source_id]
             FROM group_categories g LEFT JOIN accounts a ON g.context_type='Account' AND g.context_id=a.id
             LEFT JOIN visible_courses c ON g.context_type='Course' AND g.context_id=c.id
             WHERE g.root_account_id=$1 AND (a.id IN (SELECT id FROM tree) OR c.id IS NOT NULL)
             AND (NOT ($5 OR $6) OR g.sis_batch_id IS NOT NULL) AND ($4 OR g.deleted_at IS NULL) ORDER BY g.id"),
        "group_membership"=>("canvas_group_id,group_id,canvas_user_id,user_id,status,created_by_sis","group_id,user_id,status",
            "SELECT ARRAY[g.id::text,g.sis_source_id,m.user_id::text,p.sis_user_id,m.workflow_state,(m.sis_batch_id IS NOT NULL)::text]
             FROM groups g JOIN group_memberships m ON g.id=m.group_id JOIN logins p ON p.user_id=m.user_id WHERE g.root_account_id=$1
             AND ((g.context_type='Account' AND g.context_id IN (SELECT id FROM tree)) OR (g.context_type='Course' AND g.context_id IN (SELECT id FROM visible_courses)))
             AND (NOT ($5 OR $6) OR m.sis_batch_id IS NOT NULL) AND ($4 OR (m.workflow_state<>'deleted' AND g.workflow_state<>'deleted'))
             AND NOT EXISTS(SELECT FROM enrollments e WHERE e.user_id=m.user_id AND e.type='StudentViewEnrollment') ORDER BY m.id"),
        "institutional_tag_categories"=>("canvas_category_id,category_id,name,description,status,created_by_sis","category_id,name,description,status",
            "SELECT ARRAY[id::text,sis_source_id,name,description,workflow_state,(sis_batch_id IS NOT NULL)::text] FROM institutional_tag_categories
             WHERE root_account_id=$1 AND (NOT $6 OR sis_source_id IS NOT NULL) AND (NOT $5 OR sis_batch_id IS NOT NULL)
             AND (workflow_state<>'deleted' OR ($4 AND sis_source_id IS NOT NULL)) ORDER BY id"),
        "institutional_tags"=>("canvas_tag_id,institutional_tag_id,canvas_category_id,category_id,name,description,status,created_by_sis","institutional_tag_id,category_id,name,description,status",
            "SELECT ARRAY[t.id::text,t.sis_source_id,c.id::text,c.sis_source_id,t.name,t.description,t.workflow_state,(t.sis_batch_id IS NOT NULL)::text]
             FROM institutional_tags t JOIN institutional_tag_categories c ON c.id=t.category_id WHERE t.root_account_id=$1
             AND (NOT $6 OR (t.sis_source_id IS NOT NULL AND c.sis_source_id IS NOT NULL)) AND (NOT $5 OR t.sis_batch_id IS NOT NULL)
             AND (t.workflow_state<>'deleted' OR ($4 AND t.sis_source_id IS NOT NULL)) ORDER BY t.id"),
        "institutional_tag_associations"=>("canvas_tag_id,institutional_tag_id,canvas_user_id,user_id,status,created_by_sis","institutional_tag_id,user_id,status",
            "SELECT ARRAY[t.id::text,t.sis_source_id,a.user_id::text,p.sis_user_id,a.workflow_state,(a.sis_batch_id IS NOT NULL)::text]
             FROM institutional_tag_associations a JOIN institutional_tags t ON t.id=a.institutional_tag_id JOIN logins p ON p.user_id=a.user_id
             WHERE a.root_account_id=$1 AND (NOT $6 OR t.sis_source_id IS NOT NULL) AND (NOT ($5 OR $6) OR a.sis_batch_id IS NOT NULL)
             AND (a.workflow_state<>'deleted' OR ($4 AND a.sis_batch_id IS NOT NULL)) ORDER BY a.id"),
        _=>return Err("unknown SIS report".into()),
    };
    let columns = provisioning.split(',').collect::<Vec<_>>();
    let headers = if sis {
        import
    } else if name == "group_categories" {
        provisioning.trim_end_matches(",account_id,course_id")
    } else {
        provisioning
    };
    let indices = headers
        .split(',')
        .map(|key| {
            columns
                .iter()
                .position(|&column| column == if key == "category_name" { "name" } else { key })
        })
        .collect::<Vec<_>>();
    let mut csv = format!("{headers}\n");
    let sql = format!("{SCOPE}{query}");
    let mut q = sqlx::query_scalar(&sql)
        .bind(root)
        .bind(account)
        .bind(params.term)
        .bind(params.enabled("include_deleted"))
        .bind(params.enabled("created_by_sis"))
        .bind(sis);
    if name == "enrollments" {
        q = q.bind(params.enrollment_filter()).bind(params.enrollment_states());
    }
    let rows: Vec<Vec<Option<String>>> = q.fetch_all(pool).await?;
    for mut fields in rows.iter().cloned() {
        if name == "users" {
            let (first, last, _) = canvas_serializers::user::name_parts(fields[8].as_deref(), true);
            fields[5] = first;
            fields[6] = last;
        }
        row(
            &mut csv,
            &indices
                .iter()
                .map(|i| i.and_then(|i| fields[i].as_deref()).unwrap_or_default())
                .collect::<Vec<_>>(),
        );
    }
    Ok((csv, rows.len() as i64))
}
