INSERT INTO role_overrides(permission,context_type,context_id,role_id,locked,enabled,
    applies_to_self,applies_to_descendants,root_account_id,created_at,updated_at)
SELECT $2,o.context_type,o.context_id,o.role_id,o.locked,o.enabled,
    o.applies_to_self,o.applies_to_descendants,o.root_account_id,now(),now()
FROM role_overrides o
WHERE o.permission=$1 AND NOT EXISTS (
    SELECT FROM role_overrides n WHERE n.permission=$2 AND n.context_type=o.context_type
    AND n.context_id=o.context_id AND n.role_id=o.role_id)
ORDER BY o.id
