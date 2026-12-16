WITH RECURSIVE paths AS (
    SELECT id,'a'||id||'.' AS path FROM accounts WHERE parent_account_id IS NULL
    UNION ALL
    SELECT child.id,p.path||'a'||child.id||'.' FROM paths p
        JOIN accounts child ON child.parent_account_id=p.id
), fixed AS (
    SELECT ctl.id,p.path||CASE WHEN ctl.account_id IS NULL THEN 'c'||course.id||'.' ELSE '' END AS path
    FROM lti_context_controls ctl LEFT JOIN courses course ON course.id=ctl.course_id
    JOIN paths p ON p.id=coalesce(ctl.account_id,course.account_id) WHERE ctl.id BETWEEN $1 AND $2 AND ctl.path='.'
)
UPDATE lti_context_controls ctl SET path=fixed.path FROM fixed WHERE ctl.id=fixed.id
