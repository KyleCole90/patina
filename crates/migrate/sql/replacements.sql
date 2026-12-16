UPDATE attachment_associations aa SET attachment_id=(
    WITH RECURSIVE chain AS (
        SELECT id,replacement_attachment_id,0 AS depth FROM attachments WHERE id=aa.attachment_id
        UNION ALL
        SELECT a.id,a.replacement_attachment_id,c.depth+1 FROM attachments a
            JOIN chain c ON a.id=c.replacement_attachment_id WHERE c.depth<50
    )
    SELECT id FROM chain ORDER BY depth DESC LIMIT 1
)
FROM attachments a WHERE aa.id BETWEEN $1 AND $2 AND a.id=aa.attachment_id AND a.file_state='deleted'
    AND a.replacement_attachment_id IS NOT NULL
