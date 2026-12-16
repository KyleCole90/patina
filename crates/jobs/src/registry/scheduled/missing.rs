//! ObserverAlert.create_assignment_missing_alerts.
use crate::worker::{Env, JobError};
use chrono::TimeDelta;

// Submission.missing uses the database clock for its grace period, even
// when Time.zone.now is frozen. The recent-submission filter uses Ruby time.
pub const MISSING: &str = "s.excused IS NOT TRUE AND s.custom_grade_status_id IS NULL
    AND s.late_policy_status IS DISTINCT FROM 'extended'
    AND (s.late_policy_status='missing' OR (
        s.cached_due_date IS NOT NULL AND CURRENT_TIMESTAMP >= s.cached_due_date +
            CASE a.submission_types WHEN 'online_quiz' THEN interval '1 minute' ELSE interval '0 minutes' END
        AND s.submission_type IS NULL AND a.submission_types IS NOT NULL
        AND (s.cached_quiz_lti IS TRUE OR a.submission_types NOT IN
            ('','none','not_graded','on_paper','wiki_page','external_tool','ams'))
        AND (s.late_policy_status IS NOT NULL OR s.grader_id IS NULL)))";

pub(super) async fn alerts(env: &Env<'_>) -> Result<(), JobError> {
    let now = env.now();
    // All observers of a submission must see the same pre-insert set.
    // In particular, deduplication is by submission, not observer.
    let sql = format!(
        "INSERT INTO observer_alerts(observer_id,user_id,observer_alert_threshold_id,
           alert_type,context_type,context_id,created_at,updated_at,action_date,title)
         SELECT t.observer_id,t.user_id,t.id,t.alert_type,'Submission',s.id,$1,$1,$1,
                concat('Assignment missing: ',a.title,' in ',c.course_code)
         FROM observer_alert_thresholds t
         JOIN submissions s ON s.user_id=t.user_id
         JOIN assignments a ON a.id=s.assignment_id
         JOIN courses c ON c.id=a.context_id
         WHERE t.alert_type='assignment_missing' AND s.workflow_state<>'deleted'
           AND a.type='Assignment' AND a.workflow_state='published'
           AND a.submission_types NOT IN ('on_paper','external_tool','none','not_graded','wiki_page','peer_review')
           AND (s.late_policy_status='missing' OR s.cached_due_date>$2)
           AND EXISTS (SELECT FROM enrollments e WHERE e.user_id=s.user_id
                       AND e.workflow_state NOT IN ('rejected','completed','deleted'))
           AND EXISTS (SELECT FROM enrollments o WHERE o.type='ObserverEnrollment'
                       AND o.course_id=a.context_id AND o.user_id=t.observer_id AND o.associated_user_id=s.user_id)
           AND NOT EXISTS (SELECT FROM observer_alerts old WHERE old.context_type='Submission'
                           AND old.alert_type='assignment_missing' AND old.context_id=s.id)
           AND {MISSING} ORDER BY s.id,t.id"
    );
    sqlx::query(&sql)
        .bind(now)
        .bind(now - TimeDelta::days(1))
        .execute(env.pool)
        .await?;
    Ok(())
}
