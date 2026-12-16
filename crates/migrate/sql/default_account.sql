DO $$
DECLARE
    account bigint;
    token text := left(replace(gen_random_uuid()::text || gen_random_uuid()::text, '-', ''),40);
BEGIN
    IF EXISTS (SELECT FROM settings WHERE name='@setting') THEN RETURN; END IF;
    INSERT INTO accounts(name,created_at,updated_at,root_account_id,allow_sis_import,uuid,stuck_sis_fields,lti_guid)
        VALUES ('@name',now(),now(),0,true,token,'name',token || ':canvas-lms') RETURNING id INTO account;
    INSERT INTO settings(name,value,created_at,updated_at) VALUES ('@setting',account,now(),now());
    INSERT INTO enrollment_terms(root_account_id,name,created_at,updated_at,stuck_sis_fields)
        VALUES (account,'Default Term',now(),now(),'name');
    INSERT INTO authentication_providers(account_id,auth_type,created_at,updated_at,position,settings)
        VALUES (account,'canvas',now(),now(),1,'{"federated_attributes":{}}');
    INSERT INTO terms_of_services(account_id,created_at,updated_at,workflow_state) VALUES (account,now(),now(),'active');
    INSERT INTO roles(name,base_role_type,workflow_state,created_at,updated_at,root_account_id)
        SELECT role,role,'built_in',now(),now(),account FROM unnest(ARRAY['AccountAdmin','AccountMembership',
            'StudentEnrollment','TeacherEnrollment','TaEnrollment','DesignerEnrollment','ObserverEnrollment','NoPermissions']) role;
END $$;
