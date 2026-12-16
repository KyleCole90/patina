WITH ranked AS (
    SELECT s.id,row_number() OVER (PARTITION BY s.root_account_id ORDER BY s.id) AS position
    FROM custom_grade_statuses s JOIN accounts a ON a.id=s.root_account_id
    WHERE a.root_account_id=0 AND a.id BETWEEN 1 AND 9999999999999
        AND a.workflow_state<>'deleted' AND s.workflow_state='active' AND s.icon IS NULL
)
UPDATE custom_grade_statuses s SET icon='custom-'||ranked.position
FROM ranked WHERE ranked.position<=3 AND ranked.id=s.id
