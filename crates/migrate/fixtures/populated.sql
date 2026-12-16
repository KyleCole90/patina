-- Run only on a private clone of a fresh development initial_setup with an admin.
begin;
delete from delayed_jobs;
update enrollment_terms set end_at='2026-03-01' where id=1;
insert into courses(name,account_id,root_account_id,enrollment_term_id,workflow_state,uuid,created_at,updated_at,restrict_enrollments_to_course_dates,start_at,conclude_at,syllabus_body)
values ('Past term',1,1,1,'available',repeat('a',40),now(),now(),true,'2026-01-01','2040-01-01','<p><a class="external" href="https://example.org"><span>Help</span><span class="external_link_icon"></span></a></p><span class="instructure_file_holder"><a class="previewable" aria-expanded="true" href="/courses/1/files/1">read</a></span><a class="file_download_btn"></a><div class="preview_container">x</div><a class="youtubed"><img class="media_comment_thumbnail"></a><a href="#" data-download="/download" class="instructure_inline_media_comment"><span class="media_comment_thumbnail"></span>clip</a>');
insert into course_sections(course_id,root_account_id,name,created_at,updated_at) values(1,1,'Example',now(),now());
insert into users(name,workflow_state,created_at,updated_at,uuid) values ('Student','registered',now(),now(),repeat('s',40));
insert into enrollments(user_id,course_id,type,workflow_state,created_at,updated_at,course_section_id,root_account_id,role_id) values
(1,1,'TeacherEnrollment','active',now(),now(),1,1,4),(2,1,'StudentEnrollment','active',now(),now(),1,1,3);
insert into enrollment_states(enrollment_id,root_account_id,state,state_is_current,updated_at) values(1,1,'completed',true,'2026-04-01'),(2,1,'active',true,now());
insert into assignments(context_id,context_type,root_account_id,type,title,workflow_state,created_at,updated_at,has_sub_assignments,parent_assignment_id,due_at,description) values
(1,'Course',1,'Assignment','Parent','published',now(),now(),true,null,'2030-01-03','<img src="/courses/1/files/1/preview"><a href="/courses/1/files/2">File</a>'),
(1,'Course',1,'SubAssignment','Child','published',now(),now(),false,1,'2030-01-01',null);
insert into attachments(context_id,context_type,root_account_id,filename,file_state,workflow_state,created_at,updated_at,replacement_attachment_id)
values (1,'Course',1,'new.png','available','processed',now(),now(),null),(1,'Course',1,'other.png','available','processed',now(),now(),null),(1,'Course',1,'old.png','deleted','deleted',now(),now(),2);
insert into attachment_associations(attachment_id,context_id,context_type,root_account_id) values(3,2,'Assignment',1);
insert into authentication_providers(account_id,auth_type,position,settings,idp_entity_id,log_in_url,log_out_url,created_at,updated_at)
values(1,'saml',2,'{}','https://idp.example.org','https://idp.example.org/login?a=1&b=2','https://idp.example.org/logout',now(),now()),
(1,'saml',3,'{"metadata":"existing"}','existing','https://idp.example.org/login',null,now(),now());
insert into lti_registrations(account_id,root_account_id,name,created_at,updated_at) values(1,1,'Demo',now(),now());
insert into developer_keys(root_account_id,account_id,lti_registration_id,public_jwk,created_at,updated_at) values(1,1,1,'[]',now(),now());
insert into lti_tool_configurations(lti_registration_id,developer_key_id,title,description,target_link_uri,oidc_initiation_url,redirect_uris,privacy_level,placements,launch_settings,custom_fields,created_at,updated_at)
values(1,1,'Demo','Sample','https://example.org/go','https://example.org/login','{}','public','[{"placement":"course_navigation","enabled":"true","message_type":"LtiResourceLinkRequest"}]','{"launch_height":"420"}','{"number":23}',now(),now());
insert into lti_overlays(registration_id,account_id,root_account_id,data,created_at,updated_at) values(1,1,1,'{"title":"Updated","disabled_placements":["course_navigation"]}',now(),now());
update lti_overlays set updated_by_id=1;
update lti_tool_configurations set public_jwk_url='https://example.org/keys';
delete from schema_migrations where version in ('20260210234646','20260210235011','20260213115455','20260218150746','20260224132152','20260303134706','20260310150000','20260311102627','20260327005556','20260422164602');
commit;
