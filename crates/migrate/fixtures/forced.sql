-- Run after inherited.sql, before the inherited migration runs.
begin;
update developer_key_account_bindings set account_id=2,root_account_id=2;
update lti_registration_account_bindings set account_id=2,root_account_id=2;
update schema_migrations set version='20260323000002' where version='20260325201852';
commit;
