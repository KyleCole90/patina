begin;
delete from delayed_jobs;
update lti_registrations set root_account_id=2,account_id=2;
update developer_keys set root_account_id=2,account_id=2,is_lti_key=true;
update lti_overlays set root_account_id=2,account_id=2;
insert into developer_key_account_bindings(account_id,developer_key_id,root_account_id,workflow_state,created_at,updated_at) values(1,1,1,'on',now(),now());
insert into lti_registration_account_bindings(registration_id,account_id,root_account_id,developer_key_account_binding_id,workflow_state,created_at,updated_at) values(1,1,1,1,'on',now(),now());
delete from schema_migrations where version='20260323000002';
commit;
