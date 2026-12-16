INSERT INTO attachment_associations(attachment_id,root_account_id,context_id,context_type)
SELECT a.id,a.root_account_id,m.id,'ConversationMessage'
FROM conversation_messages m JOIN attachments a ON a.id=ANY(string_to_array(m.attachment_ids,',')::bigint[])
WHERE a.id BETWEEN $1 AND $2 AND m.attachment_ids<>'' AND NOT EXISTS (
    SELECT FROM attachment_associations aa WHERE aa.context_id=m.id
        AND aa.context_type='ConversationMessage' AND aa.attachment_id=a.id)
ON CONFLICT DO NOTHING
