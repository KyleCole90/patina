-- InstallTemplateRegistrationService with create_tool: false.
WITH templates AS (
    SELECT r.*,k.id AS key_id,k.unified_tool_id FROM lti_registrations r
    JOIN developer_keys k ON k.lti_registration_id=r.id
    WHERE r.account_id=(SELECT value::bigint FROM settings WHERE name='site_admin_account_id')
        AND r.workflow_state='active'
        AND NOT EXISTS(SELECT FROM lti_ims_registrations i WHERE i.lti_registration_id=r.id)
), eligible AS (
    SELECT t.id AS template_id,a.id AS target,t.key_id,t.unified_tool_id FROM templates t
    JOIN lti_registration_account_bindings b ON b.registration_id=t.id AND b.workflow_state='on'
    JOIN accounts a ON CASE WHEN $1 THEN b.account_id=t.account_id AND a.workflow_state<>'deleted'
                           ELSE a.id=b.account_id END
    WHERE (CASE WHEN $1 THEN a.id ELSE b.id END) BETWEEN $2 AND $3 AND a.root_account_id=0 AND a.id BETWEEN 1 AND 9999999999999 AND a.id<>t.account_id
        AND NOT EXISTS(SELECT FROM lti_registrations copy WHERE copy.account_id=a.id
            AND copy.template_registration_id=t.id AND copy.workflow_state<>'deleted')
        AND EXISTS(SELECT FROM lti_tool_configurations c WHERE c.lti_registration_id=t.id)
), copies AS (
    INSERT INTO lti_registrations(account_id,root_account_id,template_registration_id,internal_service,
        admin_nickname,description,vendor,name,created_at,updated_at)
    SELECT e.target,e.target,t.id,t.internal_service,t.admin_nickname,t.description,t.vendor,t.name,now(),now()
    FROM eligible e JOIN templates t ON t.id=e.template_id ORDER BY e.target,t.id
    RETURNING id,account_id,template_registration_id
), configs AS (
    INSERT INTO lti_tool_configurations(lti_registration_id,unified_tool_id,created_at,updated_at,privacy_level,
        title,description,target_link_uri,domain,tool_id,public_jwk_url,oidc_initiation_url,oidc_initiation_urls,
        custom_fields,launch_settings,placements,public_jwk,scopes,redirect_uris)
    SELECT copy.id,t.unified_tool_id,now(),now(),c.privacy_level,c.title,c.description,c.target_link_uri,c.domain,
        c.tool_id,c.public_jwk_url,c.oidc_initiation_url,c.oidc_initiation_urls,c.custom_fields,c.launch_settings,
        c.placements,c.public_jwk,c.scopes,c.redirect_uris
    FROM copies copy JOIN templates t ON t.id=copy.template_registration_id
    JOIN lti_tool_configurations c ON c.lti_registration_id=t.id
    RETURNING id,lti_registration_id
), overlays AS (
    INSERT INTO lti_overlays(account_id,root_account_id,registration_id,created_at,updated_at)
    SELECT account_id,account_id,id,now(),now() FROM copies
), old_keys AS (
    UPDATE developer_key_account_bindings k SET workflow_state='on'
    FROM eligible e WHERE k.account_id=e.target AND k.developer_key_id=e.key_id
    RETURNING k.id,k.account_id,k.developer_key_id
), new_keys AS (
    INSERT INTO developer_key_account_bindings(account_id,root_account_id,developer_key_id,workflow_state,created_at,updated_at)
    SELECT target,target,key_id,'on',now(),now() FROM eligible e
    WHERE NOT EXISTS(SELECT FROM old_keys k WHERE k.account_id=e.target AND k.developer_key_id=e.key_id)
    RETURNING id,account_id,developer_key_id
), keys AS (
    SELECT * FROM old_keys UNION ALL SELECT * FROM new_keys
), old_bindings AS (
    UPDATE lti_registration_account_bindings b SET workflow_state='on',developer_key_account_binding_id=k.id,updated_by_id=NULL
    FROM eligible e JOIN keys k ON k.account_id=e.target AND k.developer_key_id=e.key_id
    WHERE b.account_id=e.target AND b.registration_id=e.template_id
    RETURNING b.account_id,b.registration_id
), new_bindings AS (
    INSERT INTO lti_registration_account_bindings(account_id,root_account_id,registration_id,developer_key_account_binding_id,
        workflow_state,created_at,updated_at)
    SELECT e.target,e.target,e.template_id,k.id,'on',now(),now() FROM eligible e
    JOIN keys k ON k.account_id=e.target AND k.developer_key_id=e.key_id
    WHERE NOT EXISTS(SELECT FROM old_bindings b WHERE b.account_id=e.target AND b.registration_id=e.template_id)
)
SELECT c.account_id,c.id,c.template_registration_id,t.id FROM copies c
JOIN configs t ON t.lti_registration_id=c.id ORDER BY c.account_id,c.template_registration_id
