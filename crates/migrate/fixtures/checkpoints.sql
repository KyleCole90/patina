-- On a production fixture after migration, before processing delayed jobs.
-- This enables the parent submission callback for the fixture course.
insert into feature_flags(feature,context_type,context_id,state,root_account_ids,created_at,updated_at)
values ('discussion_checkpoints','Account',1,'on','{1}',now(),now());
