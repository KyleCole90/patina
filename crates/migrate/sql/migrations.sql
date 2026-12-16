-- migration 20101201000099 predeploy direct ValidateMigrationIntegrity
-- migration 20101210192618 predeploy atomic InitCanvasDb
CREATE EXTENSION IF NOT EXISTS pg_trgm SCHEMA public;
CREATE FUNCTION "public"."setting_as_int"( IN p_setting TEXT ) RETURNS INT4 as $$ DECLARE v_text text; v_int8 int8; BEGIN v_text := current_setting( p_setting, true ); IF v_text IS NULL THEN RETURN NULL; END IF; IF NOT v_text ~ '^-?[0-9]{1,10}$' THEN RETURN NULL; END IF; v_int8 := v_text::INT8; IF v_int8 > 2147483647 OR v_int8 < -2147483648 THEN RETURN NULL; END IF; RETURN v_int8::int4; END; $$ language plpgsql;
CREATE FUNCTION "public"."guard_excessive_updates"() RETURNS TRIGGER AS $BODY$ DECLARE record_count integer; max_record_count integer; BEGIN SELECT count(*) FROM oldtbl INTO record_count; max_record_count := COALESCE(setting_as_int('inst.max_update_limit.' || TG_TABLE_NAME), setting_as_int('inst.max_update_limit'), '1000'); IF record_count > max_record_count THEN IF current_setting('inst.max_update_fail', true) IS NOT DISTINCT FROM 'true' THEN RAISE EXCEPTION 'guard_excessive_updates: % to %.% failed', TG_OP, TG_TABLE_SCHEMA, TG_TABLE_NAME USING DETAIL = 'Would update ' || record_count || ' records but max is ' || max_record_count || ', orig query: ' || current_query(); ELSE RAISE WARNING 'guard_excessive_updates: % to %.% was dangerous', TG_OP, TG_TABLE_SCHEMA, TG_TABLE_NAME USING DETAIL = 'Updated ' || record_count || ' records but threshold is ' || max_record_count || ', orig query: ' || current_query(); END IF; END IF; RETURN NULL; END $BODY$ LANGUAGE plpgsql;
ALTER FUNCTION "public"."guard_excessive_updates"()
              SET search_path TO public;
CREATE TABLE "public"."accounts" ("id" bigserial primary key, "name" character varying(255), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "workflow_state" character varying(255) DEFAULT 'active' NOT NULL, "deleted_at" timestamp, "parent_account_id" bigint CONSTRAINT "fk_rails_add3a59cd7" REFERENCES "public"."accounts" ("id"), "sis_source_id" character varying(255), "sis_batch_id" bigint, "current_sis_batch_id" bigint, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_5de7ad5dec" REFERENCES "public"."accounts" ("id") DEFERRABLE INITIALLY IMMEDIATE, "last_successful_sis_batch_id" bigint, "membership_types" character varying(255), "default_time_zone" character varying(255), "external_status" character varying(255) DEFAULT 'active', "storage_quota" bigint, "default_storage_quota" bigint, "allowed_services" character varying(255), "turnitin_pledge" text, "turnitin_comments" text, "turnitin_account_id" character varying(255), "turnitin_salt" character varying(255), "turnitin_crypted_secret" character varying(255), "show_section_name_as_course_name" boolean DEFAULT FALSE, "allow_sis_import" boolean DEFAULT FALSE, "equella_endpoint" character varying(255), "settings" text, "uuid" character varying(255), "default_locale" character varying(255), "stuck_sis_fields" text, "default_user_storage_quota" bigint, "lti_guid" character varying(255), "default_group_storage_quota" bigint, "turnitin_host" character varying(255), "integration_id" character varying(255), "lti_context_id" character varying(255), "brand_config_md5" character varying(32), "turnitin_originality" character varying(255), "account_calendar_subscription_type" character varying(255) DEFAULT 'manual' NOT NULL, "latest_outcome_import_id" bigint, "course_template_id" bigint, "account_calendar_visible" boolean DEFAULT FALSE NOT NULL, "grading_standard_id" bigint);
CREATE INDEX "index_accounts_on_sis_batch_id" ON "public"."accounts" ("sis_batch_id") WHERE sis_batch_id IS NOT NULL;
CREATE UNIQUE INDEX "index_accounts_on_uuid" ON "public"."accounts" ("uuid");
CREATE UNIQUE INDEX "index_accounts_on_lti_context_id" ON "public"."accounts" ("lti_context_id");
CREATE INDEX "index_accounts_on_brand_config_md5" ON "public"."accounts" ("brand_config_md5") WHERE brand_config_md5 IS NOT NULL;
CREATE INDEX "index_accounts_on_account_calendar_subscription_type" ON "public"."accounts" ("account_calendar_subscription_type") WHERE account_calendar_subscription_type <> 'manual';
CREATE INDEX "index_accounts_on_latest_outcome_import_id" ON "public"."accounts" ("latest_outcome_import_id") WHERE latest_outcome_import_id IS NOT NULL;
CREATE INDEX "index_accounts_on_course_template_id" ON "public"."accounts" ("course_template_id") WHERE course_template_id IS NOT NULL;
CREATE INDEX "index_accounts_on_grading_standard_id" ON "public"."accounts" ("grading_standard_id") WHERE grading_standard_id IS NOT NULL;
CREATE UNIQUE INDEX "index_accounts_replica_identity" ON "public"."accounts" ("root_account_id", "id");
CREATE INDEX "index_accounts_on_name_and_parent_account_id" ON "public"."accounts" ("name", "parent_account_id");
CREATE INDEX "index_accounts_on_parent_account_id_and_root_account_id" ON "public"."accounts" ("parent_account_id", "root_account_id");
CREATE UNIQUE INDEX "index_accounts_on_sis_source_id_and_root_account_id" ON "public"."accounts" ("sis_source_id", "root_account_id") WHERE sis_source_id IS NOT NULL;
CREATE UNIQUE INDEX "index_accounts_on_integration_id" ON "public"."accounts" ("integration_id", "root_account_id") WHERE integration_id IS NOT NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."accounts" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."accounts" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."cloned_items" ("id" bigserial primary key, "original_item_id" bigint, "original_item_type" character varying(255), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."cloned_items" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."cloned_items" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."courses" ("id" bigserial primary key, "name" character varying(255), "account_id" bigint NOT NULL CONSTRAINT "fk_rails_f9bb591b41" REFERENCES "public"."accounts" ("id"), "group_weighting_scheme" character varying(255), "workflow_state" character varying(255) NOT NULL, "uuid" character varying(255), "start_at" timestamp, "conclude_at" timestamp, "grading_standard_id" bigint, "is_public" boolean, "allow_student_wiki_edits" boolean, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "show_public_context_messages" boolean, "syllabus_body" text, "allow_student_forum_attachments" boolean DEFAULT FALSE, "default_wiki_editing_roles" character varying(255), "wiki_id" bigint, "allow_student_organized_groups" boolean DEFAULT TRUE, "course_code" character varying(255), "default_view" character varying(255), "abstract_course_id" bigint, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_8f8adab10c" REFERENCES "public"."accounts" ("id"), "enrollment_term_id" bigint NOT NULL, "sis_source_id" character varying(255), "sis_batch_id" bigint, "open_enrollment" boolean, "storage_quota" bigint, "tab_configuration" text, "allow_wiki_comments" boolean, "turnitin_comments" text, "self_enrollment" boolean, "license" character varying(255), "indexed" boolean, "restrict_enrollments_to_course_dates" boolean, "template_course_id" bigint CONSTRAINT "fk_rails_fa9ac2c08c" REFERENCES "public"."courses" ("id"), "locale" character varying(255), "settings" text, "replacement_course_id" bigint, "stuck_sis_fields" text, "public_description" text, "self_enrollment_code" character varying(255), "self_enrollment_limit" integer, "integration_id" character varying(255), "time_zone" character varying(255), "lti_context_id" character varying(255), "turnitin_id" bigint, "show_announcements_on_home_page" boolean, "home_page_announcement_limit" integer, "latest_outcome_import_id" bigint, "grade_passback_setting" character varying(255), "template" boolean DEFAULT FALSE NOT NULL, "homeroom_course" boolean DEFAULT FALSE NOT NULL, "sync_enrollments_from_homeroom" boolean DEFAULT FALSE NOT NULL, "homeroom_course_id" bigint, "deleted_at" timestamp(6), "archived_at" timestamp(6), "horizon_course" boolean DEFAULT FALSE NOT NULL, "content_library" boolean DEFAULT FALSE NOT NULL);
CREATE INDEX "index_courses_on_account_id" ON "public"."courses" ("account_id");
CREATE INDEX "index_courses_on_uuid" ON "public"."courses" ("uuid");
CREATE INDEX "index_courses_on_wiki_id" ON "public"."courses" ("wiki_id") WHERE wiki_id IS NOT NULL;
CREATE INDEX "index_courses_on_abstract_course_id" ON "public"."courses" ("abstract_course_id") WHERE abstract_course_id IS NOT NULL;
CREATE INDEX "index_courses_on_enrollment_term_id" ON "public"."courses" ("enrollment_term_id");
CREATE INDEX "index_courses_on_sis_batch_id" ON "public"."courses" ("sis_batch_id") WHERE sis_batch_id IS NOT NULL;
CREATE INDEX "index_courses_on_template_course_id" ON "public"."courses" ("template_course_id");
CREATE UNIQUE INDEX "index_courses_on_self_enrollment_code" ON "public"."courses" ("self_enrollment_code") WHERE self_enrollment_code IS NOT NULL;
CREATE UNIQUE INDEX "index_courses_on_lti_context_id" ON "public"."courses" ("lti_context_id");
CREATE INDEX "index_courses_on_latest_outcome_import_id" ON "public"."courses" ("latest_outcome_import_id") WHERE latest_outcome_import_id IS NOT NULL;
CREATE INDEX "index_courses_on_homeroom_course" ON "public"."courses" ("homeroom_course") WHERE "homeroom_course";
CREATE INDEX "index_courses_on_sync_enrollments_from_homeroom" ON "public"."courses" ("sync_enrollments_from_homeroom") WHERE "sync_enrollments_from_homeroom";
CREATE INDEX "index_courses_on_homeroom_course_id" ON "public"."courses" ("homeroom_course_id") WHERE homeroom_course_id IS NOT NULL;
CREATE UNIQUE INDEX "index_courses_replica_identity" ON "public"."courses" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_courses_on_sis_source_id_and_root_account_id" ON "public"."courses" ("sis_source_id", "root_account_id") WHERE sis_source_id IS NOT NULL;
CREATE INDEX "index_courses_on_grading_standard" ON "public"."courses" ("grading_standard_id");
CREATE INDEX "index_gin_trgm_courses_composite_search" ON "public"."courses" USING gin ((
          coalesce(lower(name), '') || ' ' ||
          coalesce(lower(sis_source_id), '') || ' ' ||
          coalesce(lower(course_code), '')
        ) public.gin_trgm_ops);
CREATE UNIQUE INDEX "index_courses_on_integration_id" ON "public"."courses" ("integration_id", "root_account_id") WHERE integration_id IS NOT NULL;
CREATE INDEX "index_courses_on_archived_at" ON "public"."courses" ("archived_at") WHERE archived_at IS NOT NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."courses" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."courses" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."course_reports" ("id" bigserial primary key, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_6b5d22344f" REFERENCES "public"."accounts" ("id"), "course_id" bigint NOT NULL CONSTRAINT "fk_rails_0b2cfdfe97" REFERENCES "public"."courses" ("id"), "user_id" bigint NOT NULL, "attachment_id" bigint, "workflow_state" character varying DEFAULT 'created' NOT NULL, "report_type" character varying NOT NULL, "parameters" text, "message" text, "job_ids" bigint[] DEFAULT '{}' NOT NULL, "start_at" timestamp, "end_at" timestamp, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL);
CREATE INDEX "index_course_reports_on_course_id" ON "public"."course_reports" ("course_id");
CREATE INDEX "index_course_reports_on_user_id" ON "public"."course_reports" ("user_id");
CREATE INDEX "index_course_reports_on_attachment_id" ON "public"."course_reports" ("attachment_id") WHERE attachment_id IS NOT NULL;
CREATE UNIQUE INDEX "index_course_reports_replica_identity" ON "public"."course_reports" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."course_reports" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."course_reports" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."sis_batches" ("id" bigserial primary key, "account_id" bigint NOT NULL, "ended_at" timestamp, "workflow_state" character varying(255) NOT NULL, "data" text, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "attachment_id" bigint, "progress" integer, "processing_errors" text, "processing_warnings" text, "batch_mode" boolean, "batch_mode_term_id" bigint, "options" text, "user_id" bigint, "started_at" timestamp, "diffing_data_set_identifier" character varying(255), "diffing_remaster" boolean, "generated_diff_id" bigint, "errors_attachment_id" bigint, "change_threshold" integer, "diffing_threshold_exceeded" boolean DEFAULT FALSE NOT NULL, "job_ids" bigint[] DEFAULT '{}' NOT NULL);
CREATE INDEX "index_sis_batches_on_attachment_id" ON "public"."sis_batches" ("attachment_id");
CREATE INDEX "index_sis_batches_on_batch_mode_term_id" ON "public"."sis_batches" ("batch_mode_term_id") WHERE batch_mode_term_id IS NOT NULL;
CREATE INDEX "index_sis_batches_on_user_id" ON "public"."sis_batches" ("user_id") WHERE user_id IS NOT NULL;
CREATE INDEX "index_sis_batches_on_errors_attachment_id" ON "public"."sis_batches" ("errors_attachment_id");
CREATE INDEX "index_sis_batches_account_id_created_at" ON "public"."sis_batches" ("account_id", "created_at");
CREATE INDEX "index_sis_batches_diffing" ON "public"."sis_batches" ("account_id", "diffing_data_set_identifier", "created_at");
CREATE INDEX "index_sis_batches_workflow_state_for_accounts" ON "public"."sis_batches" ("account_id", "workflow_state", "created_at");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."sis_batches" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."sis_batches" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."users" ("id" bigserial primary key, "name" character varying(255), "sortable_name" character varying(255), "workflow_state" character varying(255) NOT NULL, "time_zone" character varying(255), "uuid" character varying(255), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "avatar_image_url" character varying(255), "avatar_image_source" character varying(255), "avatar_image_updated_at" timestamp, "phone" character varying(255), "school_name" character varying(255), "school_position" character varying(255), "short_name" character varying(255), "deleted_at" timestamp, "show_user_services" boolean DEFAULT TRUE, "reminder_time_for_due_dates" integer DEFAULT 172800, "reminder_time_for_grading" integer DEFAULT 0, "storage_quota" bigint, "visible_inbox_types" character varying(255), "subscribe_to_emails" boolean, "features_used" text, "preferences" text, "avatar_state" character varying(255), "locale" character varying(255), "browser_locale" character varying(255), "unread_conversations_count" integer DEFAULT 0, "stuck_sis_fields" text, "public" boolean, "otp_secret_key_enc" character varying(255), "otp_secret_key_salt" character varying(255), "otp_communication_channel_id" bigint, "initial_enrollment_type" character varying(255), "crocodoc_id" integer, "last_logged_out" timestamp, "lti_context_id" character varying(255), "turnitin_id" bigint, "lti_id" text, "pronouns" character varying, "root_account_ids" bigint[] DEFAULT '{}' NOT NULL, "merged_into_user_id" bigint CONSTRAINT "fk_rails_a47cd9d666" REFERENCES "public"."users" ("id"), "instructure_identity_id" character varying(255));
CREATE INDEX "index_users_on_workflow_state" ON "public"."users" ("workflow_state");
CREATE UNIQUE INDEX "index_users_on_unique_uuid" ON "public"."users" ("uuid");
CREATE UNIQUE INDEX "index_users_on_lti_context_id" ON "public"."users" ("lti_context_id");
CREATE UNIQUE INDEX "index_users_on_turnitin_id" ON "public"."users" ("turnitin_id") WHERE turnitin_id IS NOT NULL;
CREATE UNIQUE INDEX "index_users_on_unique_lti_id" ON "public"."users" ("lti_id");
CREATE INDEX "index_users_on_merged_into_user_id" ON "public"."users" ("merged_into_user_id") WHERE merged_into_user_id IS NOT NULL;
CREATE UNIQUE INDEX "index_users_on_instructure_identity_id" ON "public"."users" ("instructure_identity_id");
CREATE UNIQUE INDEX "index_users_replica_identity" ON "public"."users" ("root_account_ids", "id");
CREATE INDEX "index_users_on_avatar_state_and_avatar_image_updated_at" ON "public"."users" ("avatar_state", "avatar_image_updated_at");
CREATE INDEX "index_gin_trgm_users_name" ON "public"."users" USING gin (lower(name) public.gin_trgm_ops);
CREATE INDEX "index_gin_trgm_users_short_name" ON "public"."users" USING gin (LOWER(short_name) public.gin_trgm_ops);
CREATE INDEX "index_gin_trgm_users_name_active_only" ON "public"."users" USING gin (LOWER(name) public.gin_trgm_ops) WHERE workflow_state IN ('registered', 'pre_registered');
CREATE INDEX "index_users_on_sortable_name" ON "public"."users" ((sortable_name COLLATE public."und-u-kn-true"), id);
CREATE INDEX "index_active_users_on_id" ON "public"."users" ("id") WHERE workflow_state <> 'deleted';
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."users" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."users" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."abstract_courses" ("id" bigserial primary key, "sis_source_id" character varying(255), "sis_batch_id" bigint CONSTRAINT "fk_rails_9c92877701" REFERENCES "public"."sis_batches" ("id"), "account_id" bigint NOT NULL CONSTRAINT "fk_rails_c38b94c5bc" REFERENCES "public"."accounts" ("id"), "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_3077d9a014" REFERENCES "public"."accounts" ("id"), "short_name" character varying(255), "name" character varying(255), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "enrollment_term_id" bigint NOT NULL, "workflow_state" character varying(255) NOT NULL, "stuck_sis_fields" text);
CREATE INDEX "index_abstract_courses_on_sis_source_id" ON "public"."abstract_courses" ("sis_source_id");
CREATE INDEX "index_abstract_courses_on_sis_batch_id" ON "public"."abstract_courses" ("sis_batch_id") WHERE sis_batch_id IS NOT NULL;
CREATE INDEX "index_abstract_courses_on_account_id" ON "public"."abstract_courses" ("account_id");
CREATE INDEX "index_abstract_courses_on_enrollment_term_id" ON "public"."abstract_courses" ("enrollment_term_id");
CREATE INDEX "index_abstract_courses_on_root_account_id_and_sis_source_id" ON "public"."abstract_courses" ("root_account_id", "sis_source_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."abstract_courses" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."abstract_courses" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."access_tokens" ("id" bigserial primary key, "developer_key_id" bigint NOT NULL, "user_id" bigint CONSTRAINT "fk_rails_96fc070778" REFERENCES "public"."users" ("id"), "last_used_at" timestamp, "expires_at" timestamp, "purpose" character varying(255), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "crypted_token" character varying(255), "token_hint" character varying(255), "scopes" text, "remember_access" boolean, "crypted_refresh_token" character varying(255), "workflow_state" character varying DEFAULT 'active' NOT NULL, "root_account_id" bigint NOT NULL, "real_user_id" bigint CONSTRAINT "fk_rails_ecb5f23187" REFERENCES "public"."users" ("id"), "permanent_expires_at" timestamp);
CREATE INDEX "index_access_tokens_on_user_id" ON "public"."access_tokens" ("user_id");
CREATE UNIQUE INDEX "index_access_tokens_on_crypted_token" ON "public"."access_tokens" ("crypted_token");
CREATE UNIQUE INDEX "index_access_tokens_on_crypted_refresh_token" ON "public"."access_tokens" ("crypted_refresh_token");
CREATE INDEX "index_access_tokens_on_workflow_state" ON "public"."access_tokens" ("workflow_state");
CREATE INDEX "index_access_tokens_on_real_user_id" ON "public"."access_tokens" ("real_user_id") WHERE real_user_id IS NOT NULL;
CREATE UNIQUE INDEX "index_access_tokens_replica_identity" ON "public"."access_tokens" ("root_account_id", "id");
CREATE INDEX "index_access_tokens_on_developer_key_id_and_last_used_at" ON "public"."access_tokens" ("developer_key_id", "last_used_at");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."access_tokens" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."access_tokens" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."accessibility_issues" ("id" bigserial primary key, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_a661c7f6bb" REFERENCES "public"."accounts" ("id"), "course_id" bigint NOT NULL CONSTRAINT "fk_rails_6e9f1a2f14" REFERENCES "public"."courses" ("id"), "wiki_page_id" bigint, "assignment_id" bigint, "attachment_id" bigint, "rule_type" character varying NOT NULL, "node_path" character varying(1024), "metadata" jsonb DEFAULT '{}' NOT NULL, "workflow_state" character varying DEFAULT 'active' NOT NULL, "updated_by_id" bigint CONSTRAINT "fk_rails_45c5c138ab" REFERENCES "public"."users" ("id"), "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, "accessibility_resource_scan_id" bigint NOT NULL, "discussion_topic_id" bigint, "announcement_id" bigint, "is_syllabus" boolean DEFAULT FALSE NOT NULL, CONSTRAINT chk_rule_type_enum CHECK (rule_type IN ('adjacent-links', 'headings-sequence', 'headings-start-at-h2', 'img-alt-filename', 'img-alt-length', 'img-alt', 'large-text-contrast', 'list-structure', 'paragraphs-for-headings', 'small-text-contrast', 'table-caption', 'table-header', 'table-header-scope')), CONSTRAINT chk_workflow_state_enum CHECK (workflow_state IN ('active', 'resolved', 'dismissed')), CONSTRAINT chk_context_disjunction CHECK (((wiki_page_id IS NOT NULL)::int + (assignment_id IS NOT NULL)::int + (attachment_id IS NOT NULL)::int + (discussion_topic_id IS NOT NULL)::int + (announcement_id IS NOT NULL)::int) <= 1));
CREATE INDEX "index_accessibility_issues_on_course_id" ON "public"."accessibility_issues" ("course_id");
CREATE INDEX "index_accessibility_issues_on_wiki_page_id" ON "public"."accessibility_issues" ("wiki_page_id") WHERE wiki_page_id IS NOT NULL;
CREATE INDEX "index_accessibility_issues_on_assignment_id" ON "public"."accessibility_issues" ("assignment_id") WHERE assignment_id IS NOT NULL;
CREATE INDEX "index_accessibility_issues_on_attachment_id" ON "public"."accessibility_issues" ("attachment_id") WHERE attachment_id IS NOT NULL;
CREATE INDEX "index_accessibility_issues_on_rule_type" ON "public"."accessibility_issues" ("rule_type");
CREATE INDEX "index_accessibility_issues_on_updated_by_id" ON "public"."accessibility_issues" ("updated_by_id") WHERE updated_by_id IS NOT NULL;
CREATE INDEX "index_accessibility_issues_on_accessibility_resource_scan_id" ON "public"."accessibility_issues" ("accessibility_resource_scan_id");
CREATE INDEX "index_accessibility_issues_on_discussion_topic_id" ON "public"."accessibility_issues" ("discussion_topic_id") WHERE discussion_topic_id IS NOT NULL;
CREATE INDEX "index_accessibility_issues_on_announcement_id" ON "public"."accessibility_issues" ("announcement_id") WHERE announcement_id IS NOT NULL;
CREATE UNIQUE INDEX "index_accessibility_issues_replica_identity" ON "public"."accessibility_issues" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."accessibility_issues" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."accessibility_issues" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."accessibility_course_statistics" ("id" bigserial primary key, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_96ece56ebe" REFERENCES "public"."accounts" ("id"), "course_id" bigint NOT NULL CONSTRAINT "fk_rails_52d300dc8c" REFERENCES "public"."courses" ("id"), "active_issue_count" integer, "workflow_state" character varying DEFAULT 'initialized' NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, CONSTRAINT chk_workflow_state_enum CHECK (workflow_state IN ('initialized', 'queued', 'in_progress', 'active', 'failed', 'deleted')));
CREATE UNIQUE INDEX "index_accessibility_course_statistics_on_course_id" ON "public"."accessibility_course_statistics" ("course_id");
CREATE UNIQUE INDEX "index_accessibility_course_statistics_replica_identity" ON "public"."accessibility_course_statistics" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."accessibility_course_statistics" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."accessibility_course_statistics" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."accessibility_resource_scans" ("id" bigserial primary key, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_cef6ed8ffa" REFERENCES "public"."accounts" ("id"), "course_id" bigint NOT NULL CONSTRAINT "fk_rails_bfde289996" REFERENCES "public"."courses" ("id"), "wiki_page_id" bigint, "assignment_id" bigint, "attachment_id" bigint, "error_message" character varying(255), "workflow_state" character varying DEFAULT 'queued' NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, "resource_name" character varying(255), "resource_workflow_state" character varying DEFAULT 'unpublished' NOT NULL, "issue_count" integer DEFAULT 0 NOT NULL, "resource_updated_at" timestamp, "discussion_topic_id" bigint, "announcement_id" bigint, "is_syllabus" boolean DEFAULT FALSE NOT NULL, CONSTRAINT chk_workflow_state_enum CHECK (workflow_state IN ('queued', 'in_progress', 'completed', 'failed')), CONSTRAINT chk_resource_workflow_state_enum CHECK (resource_workflow_state IN ('unpublished', 'published')), CONSTRAINT chk_context_disjunction CHECK (((wiki_page_id IS NOT NULL)::int + (assignment_id IS NOT NULL)::int + (attachment_id IS NOT NULL)::int + (discussion_topic_id IS NOT NULL)::int + (announcement_id IS NOT NULL)::int) <= 1));
CREATE INDEX "index_accessibility_resource_scans_on_course_id" ON "public"."accessibility_resource_scans" ("course_id");
CREATE UNIQUE INDEX "index_accessibility_resource_scans_on_wiki_page_id" ON "public"."accessibility_resource_scans" ("wiki_page_id") WHERE wiki_page_id IS NOT NULL;
CREATE UNIQUE INDEX "index_accessibility_resource_scans_on_assignment_id" ON "public"."accessibility_resource_scans" ("assignment_id") WHERE assignment_id IS NOT NULL;
CREATE UNIQUE INDEX "index_accessibility_resource_scans_on_attachment_id" ON "public"."accessibility_resource_scans" ("attachment_id") WHERE attachment_id IS NOT NULL;
CREATE INDEX "index_accessibility_resource_scans_on_resource_name" ON "public"."accessibility_resource_scans" ("resource_name");
CREATE INDEX "index_accessibility_resource_scans_on_resource_workflow_state" ON "public"."accessibility_resource_scans" ("resource_workflow_state");
CREATE INDEX "index_accessibility_resource_scans_on_issue_count" ON "public"."accessibility_resource_scans" ("issue_count");
CREATE INDEX "index_accessibility_resource_scans_on_resource_updated_at" ON "public"."accessibility_resource_scans" ("resource_updated_at") WHERE resource_updated_at IS NOT NULL;
CREATE INDEX "index_accessibility_resource_scans_on_discussion_topic_id" ON "public"."accessibility_resource_scans" ("discussion_topic_id") WHERE discussion_topic_id IS NOT NULL;
CREATE INDEX "index_accessibility_resource_scans_on_announcement_id" ON "public"."accessibility_resource_scans" ("announcement_id") WHERE announcement_id IS NOT NULL;
CREATE UNIQUE INDEX "index_accessibility_resource_scans_replica_identity" ON "public"."accessibility_resource_scans" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."accessibility_resource_scans" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."accessibility_resource_scans" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."account_notifications" ("id" bigserial primary key, "subject" character varying(255), "icon" character varying(255) DEFAULT 'warning', "message" text, "account_id" bigint NOT NULL CONSTRAINT "fk_rails_9a3f0df4a1" REFERENCES "public"."accounts" ("id"), "user_id" bigint NOT NULL CONSTRAINT "fk_rails_f83172407d" REFERENCES "public"."users" ("id"), "start_at" timestamp NOT NULL, "end_at" timestamp NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "required_account_service" character varying(255), "months_in_display_cycle" integer, "domain_specific" boolean DEFAULT FALSE NOT NULL, "send_message" boolean DEFAULT FALSE NOT NULL, "messages_sent_at" timestamp, "workflow_state" character varying(255) DEFAULT 'active' NOT NULL);
CREATE INDEX "index_account_notifications_on_user_id" ON "public"."account_notifications" ("user_id");
CREATE INDEX "index_account_notifications_by_account_and_timespan" ON "public"."account_notifications" ("account_id", "end_at", "start_at");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."account_notifications" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."account_notifications" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."account_notification_roles" ("id" bigserial primary key, "account_notification_id" bigint NOT NULL CONSTRAINT "fk_rails_5948b12a95" REFERENCES "public"."account_notifications" ("id"), "role_id" bigint, "workflow_state" character varying(255) DEFAULT 'active' NOT NULL);
CREATE INDEX "index_account_notification_roles_only_on_role_id" ON "public"."account_notification_roles" ("role_id") WHERE role_id IS NOT NULL;
CREATE UNIQUE INDEX "index_account_notification_roles_on_role_id" ON "public"."account_notification_roles" ("account_notification_id", "role_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."account_notification_roles" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."account_notification_roles" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."account_reports" ("id" bigserial primary key, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_1ee483dd34" REFERENCES "public"."users" ("id"), "message" text, "account_id" bigint NOT NULL CONSTRAINT "fk_rails_865683f386" REFERENCES "public"."accounts" ("id"), "attachment_id" bigint, "workflow_state" character varying(255) DEFAULT 'created' NOT NULL, "report_type" character varying(255), "progress" integer, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "parameters" text, "current_line" integer, "total_lines" integer, "start_at" timestamp, "end_at" timestamp, "job_ids" bigint[] DEFAULT '{}' NOT NULL);
CREATE INDEX "index_account_reports_on_user_id" ON "public"."account_reports" ("user_id");
CREATE INDEX "index_account_reports_on_attachment_id" ON "public"."account_reports" ("attachment_id");
CREATE INDEX "index_account_reports_latest_of_type_per_account" ON "public"."account_reports" ("account_id", "report_type", "created_at" DESC);
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."account_reports" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."account_reports" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."account_report_runners" ("id" bigserial primary key, "account_report_id" bigint NOT NULL CONSTRAINT "fk_rails_e03a0118ae" REFERENCES "public"."account_reports" ("id"), "workflow_state" character varying(255) DEFAULT 'created' NOT NULL, "batch_items" character varying[] DEFAULT '{}', "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "started_at" timestamp, "ended_at" timestamp, "job_ids" bigint[] DEFAULT '{}' NOT NULL);
CREATE INDEX "index_account_report_runners_on_account_report_id" ON "public"."account_report_runners" ("account_report_id");
CREATE INDEX "index_account_report_runners_on_created_at" ON "public"."account_report_runners" ("created_at");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."account_report_runners" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."account_report_runners" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."account_report_rows" ("id" bigserial primary key, "account_report_id" bigint NOT NULL CONSTRAINT "fk_rails_bb695932fe" REFERENCES "public"."account_reports" ("id"), "account_report_runner_id" bigint NOT NULL CONSTRAINT "fk_rails_df404c1a41" REFERENCES "public"."account_report_runners" ("id"), "row_number" integer, "row" character varying[] DEFAULT '{}', "created_at" timestamp NOT NULL, "file" character varying);
CREATE INDEX "index_account_report_rows_on_account_report_id" ON "public"."account_report_rows" ("account_report_id");
CREATE INDEX "index_account_report_rows_on_account_report_runner_id" ON "public"."account_report_rows" ("account_report_runner_id");
CREATE INDEX "index_account_report_rows_on_created_at" ON "public"."account_report_rows" ("created_at");
CREATE INDEX "index_account_report_rows_on_file" ON "public"."account_report_rows" ("file");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."account_report_rows" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."account_report_rows" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."account_users" ("id" bigserial primary key, "account_id" bigint NOT NULL CONSTRAINT "fk_rails_c96445f213" REFERENCES "public"."accounts" ("id"), "user_id" bigint NOT NULL CONSTRAINT "fk_rails_685e030c15" REFERENCES "public"."users" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "role_id" bigint NOT NULL, "workflow_state" character varying DEFAULT 'active' NOT NULL, "sis_batch_id" bigint, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_23b8e88a4b" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_account_users_on_account_id" ON "public"."account_users" ("account_id");
CREATE INDEX "index_account_users_on_user_id" ON "public"."account_users" ("user_id");
CREATE INDEX "index_account_users_on_role_id" ON "public"."account_users" ("role_id");
CREATE INDEX "index_account_users_on_workflow_state" ON "public"."account_users" ("workflow_state");
CREATE INDEX "index_account_users_on_sis_batch_id" ON "public"."account_users" ("sis_batch_id") WHERE sis_batch_id IS NOT NULL;
CREATE UNIQUE INDEX "index_account_users_replica_identity" ON "public"."account_users" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."account_users" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."account_users" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."ai_conversations" ("id" bigserial primary key, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_745208bce5" REFERENCES "public"."accounts" ("id"), "account_id" bigint NOT NULL CONSTRAINT "fk_rails_cb39739d09" REFERENCES "public"."accounts" ("id"), "course_id" bigint NOT NULL CONSTRAINT "fk_rails_144ce1b97d" REFERENCES "public"."courses" ("id"), "user_id" bigint NOT NULL CONSTRAINT "fk_rails_faada8ac9a" REFERENCES "public"."users" ("id"), "ai_experience_id" bigint NOT NULL, "llm_conversation_id" character varying(255) NOT NULL, "workflow_state" character varying(255) DEFAULT 'active' NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, CONSTRAINT chk_workflow_state_enum CHECK (workflow_state IN ('active', 'completed', 'deleted')));
CREATE INDEX "index_ai_conversations_on_account_id" ON "public"."ai_conversations" ("account_id");
CREATE INDEX "index_ai_conversations_on_course_id" ON "public"."ai_conversations" ("course_id");
CREATE INDEX "index_ai_conversations_on_user_id" ON "public"."ai_conversations" ("user_id");
CREATE INDEX "index_ai_conversations_on_ai_experience_id" ON "public"."ai_conversations" ("ai_experience_id");
CREATE UNIQUE INDEX "index_ai_conversations_replica_identity" ON "public"."ai_conversations" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_ai_conversations_on_llm_conversation_id" ON "public"."ai_conversations" ("llm_conversation_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."ai_conversations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."ai_conversations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."ai_experiences" ("id" bigserial primary key, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_95634c12a1" REFERENCES "public"."accounts" ("id"), "account_id" bigint NOT NULL CONSTRAINT "fk_rails_6e8c2eb435" REFERENCES "public"."accounts" ("id"), "course_id" bigint NOT NULL CONSTRAINT "fk_rails_530a9b0bbe" REFERENCES "public"."courses" ("id"), "title" character varying(255) NOT NULL, "description" character varying(65536), "facts" character varying(65536), "learning_objective" character varying(65536) NOT NULL, "pedagogical_guidance" character varying(65536) NOT NULL, "workflow_state" character varying(255) DEFAULT 'unpublished' NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, "llm_conversation_context_id" character varying(255));
CREATE INDEX "index_ai_experiences_on_account_id" ON "public"."ai_experiences" ("account_id");
CREATE INDEX "index_ai_experiences_on_llm_conversation_context_id" ON "public"."ai_experiences" ("llm_conversation_context_id") WHERE llm_conversation_context_id IS NOT NULL;
CREATE UNIQUE INDEX "index_ai_experiences_replica_identity" ON "public"."ai_experiences" ("root_account_id", "id");
CREATE INDEX "index_ai_experiences_on_root_account_id_and_workflow_state" ON "public"."ai_experiences" ("root_account_id", "workflow_state");
CREATE INDEX "index_ai_experiences_on_course_id_and_workflow_state" ON "public"."ai_experiences" ("course_id", "workflow_state");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."ai_experiences" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."ai_experiences" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."alerts" ("id" bigserial primary key, "context_id" bigint NOT NULL, "context_type" character varying(255) NOT NULL, "recipients" text NOT NULL, "repetition" integer, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."alerts" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."alerts" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."alert_criteria" ("id" bigserial primary key, "alert_id" bigint CONSTRAINT "fk_rails_f95d56943d" REFERENCES "public"."alerts" ("id"), "criterion_type" character varying(255), "threshold" float);
CREATE INDEX "index_alert_criteria_on_alert_id" ON "public"."alert_criteria" ("alert_id") WHERE alert_id IS NOT NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."alert_criteria" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."alert_criteria" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."allocation_rules" ("id" bigserial primary key, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_556613ea81" REFERENCES "public"."accounts" ("id"), "course_id" bigint NOT NULL CONSTRAINT "fk_rails_143c6a7221" REFERENCES "public"."courses" ("id"), "assignment_id" bigint NOT NULL, "assessor_id" bigint NOT NULL CONSTRAINT "fk_rails_3374ea0bdb" REFERENCES "public"."users" ("id"), "assessee_id" bigint NOT NULL CONSTRAINT "fk_rails_755ef0fed7" REFERENCES "public"."users" ("id"), "must_review" boolean DEFAULT TRUE NOT NULL, "review_permitted" boolean DEFAULT TRUE NOT NULL, "applies_to_assessor" boolean DEFAULT TRUE NOT NULL, "workflow_state" character varying DEFAULT 'active' NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, CONSTRAINT chk_workflow_state_enum CHECK (workflow_state IN ('active', 'deleted')));
CREATE INDEX "index_allocation_rules_on_course_id" ON "public"."allocation_rules" ("course_id");
CREATE INDEX "index_allocation_rules_on_assessor_id" ON "public"."allocation_rules" ("assessor_id");
CREATE INDEX "index_allocation_rules_on_assessee_id" ON "public"."allocation_rules" ("assessee_id");
CREATE UNIQUE INDEX "index_allocation_rules_replica_identity" ON "public"."allocation_rules" ("root_account_id", "id");
CREATE INDEX "index_allocation_rules_on_asgnt_assr_must_review_permitted" ON "public"."allocation_rules" ("assignment_id", "assessor_id", "must_review", "review_permitted");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."allocation_rules" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."allocation_rules" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."anonymous_or_moderation_events" ("id" bigserial primary key, "assignment_id" bigint NOT NULL, "user_id" bigint CONSTRAINT "fk_rails_8c95885a92" REFERENCES "public"."users" ("id"), "submission_id" bigint, "canvadoc_id" bigint, "event_type" character varying NOT NULL, "payload" jsonb DEFAULT '{}' NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "context_external_tool_id" bigint, "quiz_id" bigint);
CREATE INDEX "index_anonymous_or_moderation_events_on_assignment_id" ON "public"."anonymous_or_moderation_events" ("assignment_id");
CREATE INDEX "index_anonymous_or_moderation_events_on_user_id" ON "public"."anonymous_or_moderation_events" ("user_id");
CREATE INDEX "index_anonymous_or_moderation_events_on_submission_id" ON "public"."anonymous_or_moderation_events" ("submission_id");
CREATE INDEX "index_anonymous_or_moderation_events_on_canvadoc_id" ON "public"."anonymous_or_moderation_events" ("canvadoc_id");
CREATE INDEX "index_ame_on_context_external_tool_id" ON "public"."anonymous_or_moderation_events" ("context_external_tool_id") WHERE context_external_tool_id IS NOT NULL;
CREATE INDEX "index_anonymous_or_moderation_events_on_quiz_id" ON "public"."anonymous_or_moderation_events" ("quiz_id") WHERE quiz_id IS NOT NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."anonymous_or_moderation_events" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."anonymous_or_moderation_events" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."appointment_groups" ("id" bigserial primary key, "title" character varying(255), "description" text, "location_name" character varying(255), "location_address" character varying(255), "context_code" character varying(255), "sub_context_code" character varying(255), "workflow_state" character varying(255) NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "start_at" timestamp, "end_at" timestamp, "participants_per_appointment" integer, "max_appointments_per_participant" integer, "min_appointments_per_participant" integer DEFAULT 0, "participant_visibility" character varying(255), "allow_observer_signup" boolean DEFAULT FALSE NOT NULL);
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."appointment_groups" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."appointment_groups" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."appointment_group_contexts" ("id" bigserial primary key, "appointment_group_id" bigint, "context_code" character varying(255), "context_id" bigint, "context_type" character varying(255), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE INDEX "index_appointment_group_contexts_on_appointment_group_id" ON "public"."appointment_group_contexts" ("appointment_group_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."appointment_group_contexts" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."appointment_group_contexts" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."appointment_group_sub_contexts" ("id" bigserial primary key, "appointment_group_id" bigint, "sub_context_id" bigint, "sub_context_type" character varying(255), "sub_context_code" character varying(255), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE INDEX "index_appointment_group_sub_contexts_on_appointment_group_id" ON "public"."appointment_group_sub_contexts" ("appointment_group_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."appointment_group_sub_contexts" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."appointment_group_sub_contexts" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."assessment_question_banks" ("id" bigserial primary key, "context_id" bigint, "context_type" character varying(255), "title" text, "workflow_state" character varying(255) NOT NULL, "deleted_at" timestamp, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "migration_id" character varying(255), "root_account_id" bigint CONSTRAINT "fk_rails_f991f9b353" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_assessment_question_banks_on_root_account_id" ON "public"."assessment_question_banks" ("root_account_id");
CREATE INDEX "index_aqb_context_and_title" ON "public"."assessment_question_banks" ("context_id", "context_type", "title", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."assessment_question_banks" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."assessment_question_banks" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."assessment_question_bank_users" ("id" bigserial primary key, "assessment_question_bank_id" bigint NOT NULL, "user_id" bigint NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE INDEX "assessment_qbu_aqb_id" ON "public"."assessment_question_bank_users" ("assessment_question_bank_id");
CREATE INDEX "assessment_qbu_u_id" ON "public"."assessment_question_bank_users" ("user_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."assessment_question_bank_users" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."assessment_question_bank_users" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."assessment_questions" ("id" bigserial primary key, "name" text, "question_data" text, "context_id" bigint, "context_type" character varying(255), "workflow_state" character varying(255), "created_at" timestamp, "updated_at" timestamp, "assessment_question_bank_id" bigint, "deleted_at" timestamp, "migration_id" character varying(255), "position" integer, "root_account_id" bigint CONSTRAINT "fk_rails_2ea0ec3c6e" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_assessment_questions_on_root_account_id" ON "public"."assessment_questions" ("root_account_id");
CREATE INDEX "question_bank_id_and_position" ON "public"."assessment_questions" ("assessment_question_bank_id", "position");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."assessment_questions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."assessment_questions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."assessment_requests" ("id" bigserial primary key, "rubric_assessment_id" bigint, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_33d90b7c30" REFERENCES "public"."users" ("id"), "asset_id" bigint NOT NULL, "asset_type" character varying(255) NOT NULL, "assessor_asset_id" bigint NOT NULL, "assessor_asset_type" character varying(255) NOT NULL, "workflow_state" character varying(255) NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "uuid" character varying(255), "rubric_association_id" bigint, "assessor_id" bigint NOT NULL CONSTRAINT "fk_rails_c86f7bbc12" REFERENCES "public"."users" ("id"), "peer_review_sub_assignment_id" bigint);
CREATE INDEX "index_assessment_requests_on_rubric_assessment_id" ON "public"."assessment_requests" ("rubric_assessment_id");
CREATE INDEX "index_assessment_requests_on_user_id" ON "public"."assessment_requests" ("user_id");
CREATE INDEX "index_assessment_requests_on_rubric_association_id" ON "public"."assessment_requests" ("rubric_association_id");
CREATE INDEX "index_assessment_requests_on_assessor_id" ON "public"."assessment_requests" ("assessor_id");
CREATE INDEX "index_assessment_requests_on_peer_review_sub_assignment_id" ON "public"."assessment_requests" ("peer_review_sub_assignment_id");
CREATE INDEX "aa_id_and_aa_type" ON "public"."assessment_requests" ("assessor_asset_id", "assessor_asset_type");
CREATE INDEX "index_assessment_requests_on_asset_id_and_asset_type" ON "public"."assessment_requests" ("asset_id", "asset_type");
CREATE INDEX "index_assessment_requests_on_workflow_state_and_asset_id" ON "public"."assessment_requests" ("workflow_state", "asset_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."assessment_requests" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."assessment_requests" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."asset_user_accesses" ("id" bigserial primary key, "asset_code" character varying(255), "asset_group_code" character varying(255), "user_id" bigint, "context_id" bigint, "context_type" character varying(255), "last_access" timestamp, "created_at" timestamp, "updated_at" timestamp, "asset_category" character varying(255), "view_score" float, "participate_score" float, "action_level" character varying(255), "display_name" text, "membership_type" character varying(255), "root_account_id" bigint NOT NULL);
CREATE UNIQUE INDEX "index_asset_user_accesses_replica_identity" ON "public"."asset_user_accesses" ("root_account_id", "id");
CREATE INDEX "index_asset_user_accesses_on_user_id_and_asset_code" ON "public"."asset_user_accesses" ("user_id", "asset_code");
CREATE INDEX "index_asset_user_accesses_on_ci_ct_ui_ua" ON "public"."asset_user_accesses" ("context_id", "context_type", "user_id", "updated_at");
CREATE INDEX "index_asset_user_accesses_on_user_id_context_id_asset_code" ON "public"."asset_user_accesses" ("user_id", "context_id", "asset_code", "id");
CREATE INDEX "index_on_updated_at_for_group_context" ON "public"."asset_user_accesses" ("updated_at") WHERE context_type = 'Group';
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."asset_user_accesses" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."asset_user_accesses" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."aua_logs_0" ("id" bigserial primary key, "asset_user_access_id" bigint NOT NULL, "created_at" timestamp NOT NULL);
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."aua_logs_0" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."aua_logs_0" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."aua_logs_1" ("id" bigserial primary key, "asset_user_access_id" bigint NOT NULL, "created_at" timestamp NOT NULL);
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."aua_logs_1" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."aua_logs_1" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."aua_logs_2" ("id" bigserial primary key, "asset_user_access_id" bigint NOT NULL, "created_at" timestamp NOT NULL);
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."aua_logs_2" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."aua_logs_2" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."aua_logs_3" ("id" bigserial primary key, "asset_user_access_id" bigint NOT NULL, "created_at" timestamp NOT NULL);
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."aua_logs_3" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."aua_logs_3" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."aua_logs_4" ("id" bigserial primary key, "asset_user_access_id" bigint NOT NULL, "created_at" timestamp NOT NULL);
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."aua_logs_4" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."aua_logs_4" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."aua_logs_5" ("id" bigserial primary key, "asset_user_access_id" bigint NOT NULL, "created_at" timestamp NOT NULL);
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."aua_logs_5" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."aua_logs_5" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."aua_logs_6" ("id" bigserial primary key, "asset_user_access_id" bigint NOT NULL, "created_at" timestamp NOT NULL);
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."aua_logs_6" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."aua_logs_6" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."assignment_groups" ("id" bigserial primary key, "name" character varying(255), "rules" text, "default_assignment_name" character varying(255), "position" integer, "assignment_weighting_scheme" character varying(255), "group_weight" float, "context_id" bigint NOT NULL, "context_type" character varying(255) NOT NULL, "workflow_state" character varying(255) NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "cloned_item_id" bigint CONSTRAINT "fk_rails_2d906abe72" REFERENCES "public"."cloned_items" ("id"), "context_code" character varying(255), "migration_id" character varying(255), "sis_source_id" character varying(255), "integration_data" text, "root_account_id" bigint CONSTRAINT "fk_rails_9a6cbb6167" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_assignment_groups_on_cloned_item_id" ON "public"."assignment_groups" ("cloned_item_id") WHERE cloned_item_id IS NOT NULL;
CREATE INDEX "index_assignment_groups_on_root_account_id" ON "public"."assignment_groups" ("root_account_id");
CREATE INDEX "index_assignment_groups_on_context_id_and_context_type" ON "public"."assignment_groups" ("context_id", "context_type");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."assignment_groups" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."assignment_groups" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."assignments" ("id" bigserial primary key, "title" character varying(255), "description" text, "due_at" timestamp, "unlock_at" timestamp, "lock_at" timestamp, "points_possible" float, "min_score" float, "max_score" float, "mastery_score" float, "grading_type" character varying(255), "submission_types" character varying(255), "workflow_state" character varying(255) DEFAULT 'published' NOT NULL, "context_id" bigint NOT NULL, "context_type" character varying(255) NOT NULL, "assignment_group_id" bigint, "grading_standard_id" bigint, "created_at" timestamp, "updated_at" timestamp, "submissions_downloads" integer DEFAULT 0, "peer_review_count" integer DEFAULT 0, "peer_reviews_due_at" timestamp, "peer_reviews_assigned" boolean DEFAULT FALSE NOT NULL, "peer_reviews" boolean DEFAULT FALSE NOT NULL, "automatic_peer_reviews" boolean DEFAULT FALSE NOT NULL, "all_day" boolean DEFAULT FALSE NOT NULL, "all_day_date" date, "could_be_locked" boolean DEFAULT FALSE NOT NULL, "cloned_item_id" bigint CONSTRAINT "fk_rails_289e40e18c" REFERENCES "public"."cloned_items" ("id"), "position" integer, "migration_id" character varying(255), "grade_group_students_individually" boolean DEFAULT FALSE NOT NULL, "anonymous_peer_reviews" boolean DEFAULT FALSE NOT NULL, "time_zone_edited" character varying(255), "turnitin_enabled" boolean DEFAULT FALSE NOT NULL, "allowed_extensions" character varying(255), "turnitin_settings" text, "muted" boolean DEFAULT FALSE NOT NULL, "group_category_id" bigint, "freeze_on_copy" boolean DEFAULT FALSE NOT NULL, "copied" boolean DEFAULT FALSE NOT NULL, "only_visible_to_overrides" boolean DEFAULT FALSE NOT NULL, "post_to_sis" boolean DEFAULT FALSE NOT NULL, "integration_id" character varying(255), "integration_data" text, "turnitin_id" bigint, "moderated_grading" boolean DEFAULT FALSE NOT NULL, "grades_published_at" timestamp, "omit_from_final_grade" boolean DEFAULT FALSE NOT NULL, "vericite_enabled" boolean DEFAULT FALSE NOT NULL, "intra_group_peer_reviews" boolean DEFAULT FALSE NOT NULL, "lti_context_id" character varying, "anonymous_instructor_annotations" boolean DEFAULT FALSE NOT NULL, "duplicate_of_id" bigint CONSTRAINT "fk_rails_47a0621bf1" REFERENCES "public"."assignments" ("id"), "anonymous_grading" boolean DEFAULT FALSE, "graders_anonymous_to_graders" boolean DEFAULT FALSE, "grader_count" integer DEFAULT 0, "grader_comments_visible_to_graders" boolean DEFAULT TRUE, "grader_section_id" bigint, "final_grader_id" bigint CONSTRAINT "fk_rails_efc38ac892" REFERENCES "public"."users" ("id"), "grader_names_visible_to_final_grader" boolean DEFAULT TRUE, "duplication_started_at" timestamp, "importing_started_at" timestamp, "allowed_attempts" integer, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_b5ed4ab660" REFERENCES "public"."accounts" ("id"), "sis_source_id" character varying, "migrate_from_id" bigint, "settings" jsonb, "annotatable_attachment_id" bigint, "important_dates" boolean DEFAULT FALSE NOT NULL, "hide_in_gradebook" boolean DEFAULT FALSE NOT NULL, "ab_guid" character varying[] DEFAULT '{}' NOT NULL, "parent_assignment_id" bigint CONSTRAINT "fk_rails_5546acbfe8" REFERENCES "public"."assignments" ("id"), "type" character varying(255) DEFAULT 'Assignment' NOT NULL, "sub_assignment_tag" character varying(255), "has_sub_assignments" boolean DEFAULT FALSE NOT NULL, "rubric_self_assessment_enabled" boolean DEFAULT FALSE NOT NULL, "suppress_assignment" boolean DEFAULT FALSE NOT NULL, "peer_review_submission_required" boolean DEFAULT TRUE NOT NULL, "peer_review_across_sections" boolean DEFAULT TRUE NOT NULL);
CREATE INDEX "index_assignments_on_workflow_state" ON "public"."assignments" ("workflow_state");
CREATE INDEX "index_assignments_active" ON "public"."assignments" ("context_id") WHERE context_type='Course' AND workflow_state<>'deleted';
CREATE INDEX "index_assignments_on_assignment_group_id" ON "public"."assignments" ("assignment_group_id");
CREATE INDEX "index_assignments_on_grading_standard_id" ON "public"."assignments" ("grading_standard_id");
CREATE INDEX "index_assignments_on_cloned_item_id" ON "public"."assignments" ("cloned_item_id") WHERE cloned_item_id IS NOT NULL;
CREATE INDEX "index_assignments_on_group_category_id" ON "public"."assignments" ("group_category_id") WHERE group_category_id IS NOT NULL;
CREATE UNIQUE INDEX "index_assignments_on_turnitin_id" ON "public"."assignments" ("turnitin_id") WHERE turnitin_id IS NOT NULL;
CREATE UNIQUE INDEX "index_assignments_on_lti_context_id" ON "public"."assignments" ("lti_context_id");
CREATE INDEX "index_assignments_on_duplicate_of_id" ON "public"."assignments" ("duplicate_of_id") WHERE duplicate_of_id IS NOT NULL;
CREATE INDEX "index_assignments_on_grader_section_id" ON "public"."assignments" ("grader_section_id") WHERE grader_section_id IS NOT NULL;
CREATE INDEX "index_assignments_on_final_grader_id" ON "public"."assignments" ("final_grader_id") WHERE final_grader_id IS NOT NULL;
CREATE INDEX "index_assignments_on_duplication_started_at" ON "public"."assignments" ("duplication_started_at") WHERE duplication_started_at IS NOT NULL AND workflow_state = 'duplicating';
CREATE INDEX "index_assignments_on_importing_started_at" ON "public"."assignments" ("importing_started_at") WHERE importing_started_at IS NOT NULL AND workflow_state = 'importing';
CREATE INDEX "index_assignments_on_root_account_id" ON "public"."assignments" ("root_account_id");
CREATE INDEX "index_assignments_on_migrate_from_id" ON "public"."assignments" ("migrate_from_id") WHERE migrate_from_id IS NOT NULL;
CREATE INDEX "index_assignments_on_annotatable_attachment_id" ON "public"."assignments" ("annotatable_attachment_id") WHERE annotatable_attachment_id IS NOT NULL;
CREATE INDEX "index_assignments_on_important_dates" ON "public"."assignments" ("important_dates") WHERE "important_dates";
CREATE INDEX "index_assignments_on_parent_assignment_id" ON "public"."assignments" ("parent_assignment_id");
CREATE INDEX "index_assignments_on_context_id_and_context_type" ON "public"."assignments" ("context_id", "context_type");
CREATE UNIQUE INDEX "index_assignments_on_sis_source_id_and_root_account_id" ON "public"."assignments" ("sis_source_id", "root_account_id") WHERE sis_source_id IS NOT NULL;
CREATE INDEX "index_assignments_duplicating_on_started_at" ON "public"."assignments" ("duplication_started_at") WHERE workflow_state = 'migrating' AND duplication_started_at IS NOT NULL;
CREATE INDEX "index_assignments_on_context_grading_standard_grading_type" ON "public"."assignments" ("context_id", "grading_standard_id", "grading_type");
CREATE UNIQUE INDEX "index_assignments_on_parent_assignment_peer_review_unique" ON "public"."assignments" ("parent_assignment_id") WHERE type = 'PeerReviewSubAssignment' AND workflow_state != 'deleted';
CREATE INDEX "index_assignments_on_null_parent_for_subassignments" ON "public"."assignments" ("type") WHERE type = 'SubAssignment' AND parent_assignment_id IS NULL AND workflow_state != 'deleted';
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."assignments" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."assignments" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."assignment_configuration_tool_lookups" ("id" bigserial primary key, "assignment_id" bigint NOT NULL CONSTRAINT "fk_rails_73f7ea9f92" REFERENCES "public"."assignments" ("id"), "tool_id" bigint, "tool_type" character varying(255) NOT NULL, "subscription_id" character varying, "tool_product_code" character varying, "tool_vendor_code" character varying, "tool_resource_type_code" character varying, "context_type" character varying DEFAULT 'Account' NOT NULL);
CREATE INDEX "index_assignment_configuration_tool_lookups_on_assignment_id" ON "public"."assignment_configuration_tool_lookups" ("assignment_id");
CREATE UNIQUE INDEX "index_tool_lookup_on_tool_assignment_id" ON "public"."assignment_configuration_tool_lookups" ("tool_id", "tool_type", "assignment_id");
CREATE INDEX "index_resource_codes_on_assignment_configuration_tool_lookups" ON "public"."assignment_configuration_tool_lookups" ("tool_product_code", "tool_vendor_code", "tool_resource_type_code");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."assignment_configuration_tool_lookups" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."assignment_configuration_tool_lookups" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."assignment_overrides" ("id" bigserial primary key, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "assignment_id" bigint CONSTRAINT "fk_rails_58f8ee369b" REFERENCES "public"."assignments" ("id"), "assignment_version" integer, "set_type" character varying(255), "set_id" bigint, "title" character varying(255) NOT NULL, "workflow_state" character varying(255) NOT NULL, "due_at_overridden" boolean DEFAULT FALSE NOT NULL, "due_at" timestamp, "all_day" boolean, "all_day_date" date, "unlock_at_overridden" boolean DEFAULT FALSE NOT NULL, "unlock_at" timestamp, "lock_at_overridden" boolean DEFAULT FALSE NOT NULL, "lock_at" timestamp, "quiz_id" bigint, "quiz_version" integer, "root_account_id" bigint CONSTRAINT "fk_rails_4aaa63725e" REFERENCES "public"."accounts" ("id"), "context_module_id" bigint, "unassign_item" boolean DEFAULT FALSE NOT NULL, "wiki_page_id" bigint, "discussion_topic_id" bigint, "attachment_id" bigint, "parent_override_id" bigint CONSTRAINT "fk_rails_8633b7dc44" REFERENCES "public"."assignment_overrides" ("id"), CONSTRAINT chk_require_context CHECK (workflow_state='deleted' OR assignment_id IS NOT NULL OR quiz_id IS NOT NULL OR context_module_id IS NOT NULL OR wiki_page_id IS NOT NULL OR discussion_topic_id IS NOT NULL OR attachment_id IS NOT NULL));
CREATE INDEX "index_assignment_overrides_on_assignment_id" ON "public"."assignment_overrides" ("assignment_id");
CREATE INDEX "index_assignment_overrides_on_set_type_and_set_id" ON "public"."assignment_overrides" ("set_type", "set_id");
CREATE INDEX "index_assignment_overrides_due_at_when_overridden" ON "public"."assignment_overrides" ("due_at") WHERE "due_at_overridden";
CREATE INDEX "index_assignment_overrides_on_quiz_id" ON "public"."assignment_overrides" ("quiz_id");
CREATE INDEX "index_assignment_overrides_on_root_account_id" ON "public"."assignment_overrides" ("root_account_id");
CREATE INDEX "index_assignment_overrides_on_context_module_id" ON "public"."assignment_overrides" ("context_module_id") WHERE context_module_id IS NOT NULL;
CREATE INDEX "index_assignment_overrides_on_wiki_page_id" ON "public"."assignment_overrides" ("wiki_page_id") WHERE wiki_page_id IS NOT NULL;
CREATE INDEX "index_assignment_overrides_on_discussion_topic_id" ON "public"."assignment_overrides" ("discussion_topic_id") WHERE discussion_topic_id IS NOT NULL;
CREATE INDEX "index_assignment_overrides_on_attachment_id" ON "public"."assignment_overrides" ("attachment_id") WHERE attachment_id IS NOT NULL;
CREATE INDEX "index_assignment_overrides_on_parent_override_id" ON "public"."assignment_overrides" ("parent_override_id") WHERE parent_override_id IS NOT NULL;
CREATE UNIQUE INDEX "index_assignment_overrides_on_assignment_and_set" ON "public"."assignment_overrides" ("assignment_id", "set_type", "set_id") WHERE workflow_state='active' and set_id is not null;
CREATE UNIQUE INDEX "index_assignment_overrides_on_context_module_id_and_set" ON "public"."assignment_overrides" ("context_module_id", "set_id", "set_type") WHERE context_module_id IS NOT NULL AND workflow_state = 'active' AND set_id IS NOT NULL;
CREATE UNIQUE INDEX "index_assignment_overrides_on_wiki_page_id_and_set" ON "public"."assignment_overrides" ("wiki_page_id", "set_id", "set_type") WHERE wiki_page_id IS NOT NULL AND workflow_state = 'active' AND set_id IS NOT NULL;
CREATE UNIQUE INDEX "index_assignment_overrides_on_discussion_topic_id_and_set" ON "public"."assignment_overrides" ("discussion_topic_id", "set_id", "set_type") WHERE discussion_topic_id IS NOT NULL AND workflow_state = 'active' AND set_id IS NOT NULL;
CREATE UNIQUE INDEX "index_assignment_overrides_on_attachment_id_and_set" ON "public"."assignment_overrides" ("attachment_id", "set_id", "set_type") WHERE attachment_id IS NOT NULL AND workflow_state = 'active' AND set_id IS NOT NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."assignment_overrides" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."assignment_overrides" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."assignment_override_students" ("id" bigserial primary key, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "assignment_id" bigint CONSTRAINT "fk_rails_9ffe0aa305" REFERENCES "public"."assignments" ("id"), "assignment_override_id" bigint NOT NULL CONSTRAINT "fk_rails_ea26ada45d" REFERENCES "public"."assignment_overrides" ("id"), "user_id" bigint NOT NULL CONSTRAINT "fk_rails_5215564217" REFERENCES "public"."users" ("id") DEFERRABLE INITIALLY IMMEDIATE, "quiz_id" bigint, "workflow_state" character varying DEFAULT 'active' NOT NULL, "root_account_id" bigint CONSTRAINT "fk_rails_9bb878faf3" REFERENCES "public"."accounts" ("id"), "context_module_id" bigint, "wiki_page_id" bigint, "discussion_topic_id" bigint, "attachment_id" bigint);
CREATE INDEX "index_assignment_override_students_on_assignment_id" ON "public"."assignment_override_students" ("assignment_id");
CREATE INDEX "index_assignment_override_students_on_assignment_override_id" ON "public"."assignment_override_students" ("assignment_override_id");
CREATE INDEX "index_assignment_override_students_on_user_id" ON "public"."assignment_override_students" ("user_id");
CREATE INDEX "index_assignment_override_students_on_quiz_id" ON "public"."assignment_override_students" ("quiz_id");
CREATE INDEX "index_assignment_override_students_on_workflow_state" ON "public"."assignment_override_students" ("workflow_state");
CREATE INDEX "index_assignment_override_students_on_root_account_id" ON "public"."assignment_override_students" ("root_account_id");
CREATE INDEX "index_assignment_override_students_on_wiki_page_id" ON "public"."assignment_override_students" ("wiki_page_id") WHERE wiki_page_id IS NOT NULL;
CREATE INDEX "index_assignment_override_students_on_discussion_topic_id" ON "public"."assignment_override_students" ("discussion_topic_id") WHERE discussion_topic_id IS NOT NULL;
CREATE INDEX "index_assignment_override_students_on_attachment_id" ON "public"."assignment_override_students" ("attachment_id") WHERE attachment_id IS NOT NULL;
CREATE UNIQUE INDEX "index_assignment_override_students_on_assignment_id_and_user_id" ON "public"."assignment_override_students" ("assignment_id", "user_id") WHERE workflow_state = 'active';
CREATE INDEX "index_assignment_override_students_on_user_id_and_quiz_id" ON "public"."assignment_override_students" ("user_id", "quiz_id");
CREATE UNIQUE INDEX "index_assignment_override_students_on_context_module_and_user" ON "public"."assignment_override_students" ("context_module_id", "user_id") WHERE context_module_id IS NOT NULL;
CREATE UNIQUE INDEX "index_aos_on_active_wiki_page_and_user" ON "public"."assignment_override_students" ("wiki_page_id", "user_id") WHERE wiki_page_id IS NOT NULL AND workflow_state = 'active';
CREATE UNIQUE INDEX "index_aos_on_active_discussion_topic_and_user" ON "public"."assignment_override_students" ("discussion_topic_id", "user_id") WHERE discussion_topic_id IS NOT NULL AND workflow_state = 'active';
CREATE UNIQUE INDEX "index_aos_on_active_attachment_and_user" ON "public"."assignment_override_students" ("attachment_id", "user_id") WHERE attachment_id IS NOT NULL AND workflow_state = 'active';
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."assignment_override_students" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."assignment_override_students" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."attachments" ("id" bigserial primary key, "context_id" bigint, "context_type" character varying(255), "size" bigint, "folder_id" bigint, "content_type" character varying(255), "filename" text, "uuid" character varying(255), "display_name" text, "created_at" timestamp, "updated_at" timestamp, "workflow_state" character varying(255), "user_id" bigint, "locked" boolean DEFAULT FALSE, "file_state" character varying(255), "deleted_at" timestamp, "position" integer, "lock_at" timestamp, "unlock_at" timestamp, "could_be_locked" boolean, "root_attachment_id" bigint CONSTRAINT "fk_rails_b6a31db404" REFERENCES "public"."attachments" ("id"), "cloned_item_id" bigint, "migration_id" character varying(255), "namespace" character varying(255), "media_entry_id" character varying(255), "md5" character varying(255), "encoding" character varying(255), "need_notify" boolean, "upload_error_message" text, "replacement_attachment_id" bigint CONSTRAINT "fk_rails_b7c6788fce" REFERENCES "public"."attachments" ("id"), "usage_rights_id" bigint, "modified_at" timestamp, "viewed_at" timestamp, "instfs_uuid" character varying, "root_account_id" bigint, "category" character varying DEFAULT 'uncategorized' NOT NULL, "word_count" integer, "visibility_level" character varying(32) DEFAULT 'inherit' NOT NULL, "only_visible_to_overrides" boolean DEFAULT FALSE NOT NULL);
CREATE INDEX "index_attachments_on_user_id" ON "public"."attachments" ("user_id");
CREATE INDEX "index_attachments_on_root_attachment_id_not_null" ON "public"."attachments" ("root_attachment_id") WHERE root_attachment_id IS NOT NULL;
CREATE INDEX "index_attachments_on_cloned_item_id" ON "public"."attachments" ("cloned_item_id");
CREATE INDEX "index_attachments_on_namespace" ON "public"."attachments" ("namespace");
CREATE INDEX "index_attachments_on_media_entry_id" ON "public"."attachments" ("media_entry_id");
CREATE INDEX "index_attachments_on_need_notify" ON "public"."attachments" ("need_notify") WHERE "need_notify";
CREATE INDEX "index_attachments_on_replacement_attachment_id" ON "public"."attachments" ("replacement_attachment_id") WHERE replacement_attachment_id IS NOT NULL;
CREATE INDEX "index_attachments_on_usage_rights_id" ON "public"."attachments" ("usage_rights_id") WHERE usage_rights_id IS NOT NULL;
CREATE INDEX "index_attachments_on_instfs_uuid" ON "public"."attachments" ("instfs_uuid") WHERE instfs_uuid IS NOT NULL;
CREATE INDEX "index_attachments_on_root_account_id" ON "public"."attachments" ("root_account_id");
CREATE INDEX "index_attachments_on_context_id_and_context_type" ON "public"."attachments" ("context_id", "context_type");
CREATE INDEX "index_attachments_on_md5_and_namespace" ON "public"."attachments" ("md5", "namespace");
CREATE INDEX "index_attachments_on_workflow_state_and_updated_at" ON "public"."attachments" ("workflow_state", "updated_at");
CREATE INDEX "index_attachments_on_folder_id_and_file_state_and_position" ON "public"."attachments" ("folder_id", "file_state", "position");
CREATE INDEX "index_attachments_on_folder_id_and_position" ON "public"."attachments" ("folder_id", "position") WHERE folder_id IS NOT NULL;
CREATE INDEX "index_attachments_on_context_and_migration_id" ON "public"."attachments" ("context_id", "context_type", "migration_id") WHERE migration_id IS NOT NULL;
CREATE INDEX "index_attachments_on_md5_and_namespace_and_content_type" ON "public"."attachments" ("md5", "namespace", "content_type") WHERE root_attachment_id IS NULL and filename IS NOT NULL;
CREATE INDEX "index_attachments_on_context_and_migration_id_pattern_ops" ON "public"."attachments" ("context_id", "context_type", "migration_id" text_pattern_ops) WHERE migration_id IS NOT NULL;
CREATE INDEX "index_attachments_on_created_at" ON "public"."attachments" ("created_at") WHERE context_type IN ('ContentExport', 'ContentMigration') and file_state NOT IN ('deleted', 'broken') and root_attachment_id is null;
CREATE INDEX "index_attachments_on_context_type" ON "public"."attachments" ("context_type") WHERE workflow_state = 'deleted' and file_state = 'deleted';
CREATE INDEX "index_attachments_on_folder_id_and_file_state_and_display_name" ON "public"."attachments" (folder_id, file_state, (display_name COLLATE public."und-u-kn-true")) WHERE folder_id IS NOT NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."attachments" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."attachments" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE FUNCTION "public"."attachment_before_insert_verify_active_folder__tr_fn" () RETURNS trigger AS $$
DECLARE
  folder_state text;
BEGIN
  SELECT workflow_state INTO folder_state FROM folders WHERE folders.id = NEW.folder_id FOR SHARE;
  if folder_state = 'deleted' then
    RAISE EXCEPTION 'Cannot create attachments in deleted folders --> %', NEW.folder_id;
  end if;
  RETURN NEW;
END;
$$ LANGUAGE plpgsql;
ALTER FUNCTION "public"."attachment_before_insert_verify_active_folder__tr_fn"()
              SET search_path TO public;
CREATE TRIGGER attachment_before_insert_verify_active_folder__tr BEFORE INSERT ON "public"."attachments" FOR EACH ROW EXECUTE PROCEDURE "public"."attachment_before_insert_verify_active_folder__tr_fn"();
CREATE TABLE "public"."attachment_associations" ("id" bigserial primary key, "attachment_id" bigint, "context_id" bigint, "context_type" character varying(255), "root_account_id" bigint, "created_at" timestamp(6) DEFAULT now() NOT NULL, "updated_at" timestamp(6) DEFAULT now() NOT NULL, "user_id" bigint CONSTRAINT "fk_rails_3665a98192" REFERENCES "public"."users" ("id"), "context_concern" character varying(255));
CREATE INDEX "index_attachment_associations_on_attachment_id" ON "public"."attachment_associations" ("attachment_id");
CREATE INDEX "index_attachment_associations_on_root_account_id" ON "public"."attachment_associations" ("root_account_id");
CREATE INDEX "index_attachment_associations_on_user_id" ON "public"."attachment_associations" ("user_id");
CREATE INDEX "attachment_associations_a_id_a_type" ON "public"."attachment_associations" ("context_id", "context_type");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."attachment_associations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."attachment_associations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."attachment_upload_statuses" ("id" bigserial primary key, "attachment_id" bigint NOT NULL CONSTRAINT "fk_rails_45ef35c05a" REFERENCES "public"."attachments" ("id"), "error" text NOT NULL, "created_at" timestamp NOT NULL);
CREATE INDEX "index_attachment_upload_statuses_on_attachment_id" ON "public"."attachment_upload_statuses" ("attachment_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."attachment_upload_statuses" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."attachment_upload_statuses" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."auditor_account_user_records" ("id" bigserial primary key, "performing_user_id" bigint CONSTRAINT "fk_rails_9140b9bfc6" REFERENCES "public"."users" ("id"), "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_db7fbd9272" REFERENCES "public"."accounts" ("id"), "account_user_id" bigint NOT NULL CONSTRAINT "fk_rails_d72214bb10" REFERENCES "public"."account_users" ("id"), "action" character varying(64) NOT NULL, "hostname" character varying(255) NOT NULL, "uuid" character varying(255) NOT NULL, "event_type" character varying(64) NOT NULL, "request_id" character varying(255), "created_at" timestamp(6) NOT NULL);
CREATE INDEX "index_auditor_account_user_records_on_performing_user_id" ON "public"."auditor_account_user_records" ("performing_user_id");
CREATE INDEX "index_auditor_account_user_records_on_account_user_id" ON "public"."auditor_account_user_records" ("account_user_id");
CREATE INDEX "index_auditor_account_user_records_on_uuid" ON "public"."auditor_account_user_records" ("uuid");
CREATE UNIQUE INDEX "index_auditor_account_user_records_replica_identity" ON "public"."auditor_account_user_records" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."auditor_account_user_records" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."auditor_account_user_records" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."auditor_authentication_records" ("id" bigserial primary key, "uuid" character varying NOT NULL, "account_id" bigint NOT NULL CONSTRAINT "fk_rails_150aa17e55" REFERENCES "public"."accounts" ("id"), "event_type" character varying NOT NULL, "pseudonym_id" bigint NOT NULL, "request_id" character varying NOT NULL, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_191f85fb7d" REFERENCES "public"."users" ("id"), "created_at" timestamp NOT NULL);
CREATE UNIQUE INDEX "index_auth_audits_on_unique_uuid" ON "public"."auditor_authentication_records" ("uuid");
CREATE INDEX "index_auditor_authentication_records_on_account_id" ON "public"."auditor_authentication_records" ("account_id");
CREATE INDEX "index_auditor_authentication_records_on_pseudonym_id" ON "public"."auditor_authentication_records" ("pseudonym_id");
CREATE INDEX "index_auditor_authentication_records_on_user_id" ON "public"."auditor_authentication_records" ("user_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."auditor_authentication_records" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."auditor_authentication_records" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."auditor_course_records" ("id" bigserial primary key, "uuid" character varying NOT NULL, "account_id" bigint NOT NULL CONSTRAINT "fk_rails_feace04d08" REFERENCES "public"."accounts" ("id"), "course_id" bigint NOT NULL CONSTRAINT "fk_rails_baec14f76a" REFERENCES "public"."courses" ("id"), "data" text, "event_source" character varying NOT NULL, "event_type" character varying NOT NULL, "request_id" character varying NOT NULL, "sis_batch_id" bigint, "user_id" bigint CONSTRAINT "fk_rails_d5dc35c78c" REFERENCES "public"."users" ("id"), "created_at" timestamp NOT NULL);
CREATE UNIQUE INDEX "index_course_audits_on_unique_uuid" ON "public"."auditor_course_records" ("uuid");
CREATE INDEX "index_auditor_course_records_on_account_id" ON "public"."auditor_course_records" ("account_id");
CREATE INDEX "index_auditor_course_records_on_course_id" ON "public"."auditor_course_records" ("course_id");
CREATE INDEX "index_auditor_course_records_on_sis_batch_id" ON "public"."auditor_course_records" ("sis_batch_id");
CREATE INDEX "index_auditor_course_records_on_user_id" ON "public"."auditor_course_records" ("user_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."auditor_course_records" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."auditor_course_records" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."auditor_feature_flag_records" ("id" bigserial primary key, "uuid" character varying NOT NULL, "feature_flag_id" bigint NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_398a7e63f8" REFERENCES "public"."accounts" ("id"), "context_type" character varying, "context_id" bigint, "feature_name" character varying, "event_type" character varying NOT NULL, "state_before" character varying NOT NULL, "state_after" character varying NOT NULL, "request_id" character varying NOT NULL, "user_id" bigint CONSTRAINT "fk_rails_dbff8d102b" REFERENCES "public"."users" ("id"), "created_at" timestamp NOT NULL);
CREATE INDEX "index_auditor_feature_flag_records_on_uuid" ON "public"."auditor_feature_flag_records" ("uuid");
CREATE INDEX "index_auditor_feature_flag_records_on_feature_flag_id" ON "public"."auditor_feature_flag_records" ("feature_flag_id");
CREATE INDEX "index_auditor_feature_flag_records_on_root_account_id" ON "public"."auditor_feature_flag_records" ("root_account_id");
CREATE INDEX "index_auditor_feature_flag_records_on_user_id" ON "public"."auditor_feature_flag_records" ("user_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."auditor_feature_flag_records" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."auditor_feature_flag_records" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."auditor_grade_change_records" ("id" bigserial primary key, "uuid" character varying NOT NULL, "account_id" bigint NOT NULL CONSTRAINT "fk_rails_5f24c0ee2c" REFERENCES "public"."accounts" ("id"), "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_ccf8f33d5e" REFERENCES "public"."accounts" ("id"), "assignment_id" bigint CONSTRAINT "fk_rails_797cff9335" REFERENCES "public"."assignments" ("id"), "context_id" bigint NOT NULL, "context_type" character varying NOT NULL, "event_type" character varying NOT NULL, "excused_after" boolean NOT NULL, "excused_before" boolean NOT NULL, "grade_after" character varying, "grade_before" character varying, "graded_anonymously" boolean, "grader_id" bigint CONSTRAINT "fk_rails_bd9b58c417" REFERENCES "public"."users" ("id"), "points_possible_after" float, "points_possible_before" float, "request_id" character varying NOT NULL, "score_after" float, "score_before" float, "student_id" bigint NOT NULL CONSTRAINT "fk_rails_fe6334e6a1" REFERENCES "public"."users" ("id"), "submission_id" bigint, "submission_version_number" integer, "created_at" timestamp NOT NULL, "grading_period_id" bigint);
CREATE UNIQUE INDEX "index_grade_audits_on_unique_uuid" ON "public"."auditor_grade_change_records" ("uuid");
CREATE INDEX "index_auditor_grade_change_records_on_account_id" ON "public"."auditor_grade_change_records" ("account_id");
CREATE INDEX "index_auditor_grade_change_records_on_assignment_id" ON "public"."auditor_grade_change_records" ("assignment_id");
CREATE INDEX "index_auditor_grade_change_records_on_grader_id" ON "public"."auditor_grade_change_records" ("grader_id");
CREATE INDEX "index_auditor_grade_change_records_on_student_id" ON "public"."auditor_grade_change_records" ("student_id");
CREATE INDEX "index_auditor_grade_change_records_on_submission_id" ON "public"."auditor_grade_change_records" ("submission_id");
CREATE INDEX "index_auditor_grade_change_records_on_grading_period_id" ON "public"."auditor_grade_change_records" ("grading_period_id") WHERE grading_period_id IS NOT NULL;
CREATE INDEX "index_auditor_grades_by_course_and_assignment" ON "public"."auditor_grade_change_records" ("context_type", "context_id", "assignment_id");
CREATE INDEX "index_auditor_grades_by_account_and_grader" ON "public"."auditor_grade_change_records" ("root_account_id", "grader_id");
CREATE INDEX "index_auditor_grades_by_account_and_student" ON "public"."auditor_grade_change_records" ("root_account_id", "student_id");
CREATE INDEX "index_auditor_grades_by_course_and_grader" ON "public"."auditor_grade_change_records" ("context_type", "context_id", "grader_id");
CREATE INDEX "index_auditor_grades_by_course_and_student" ON "public"."auditor_grade_change_records" ("context_type", "context_id", "student_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."auditor_grade_change_records" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."auditor_grade_change_records" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."auditor_pseudonym_records" ("id" bigserial primary key, "pseudonym_id" bigint NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_6a675aa6f8" REFERENCES "public"."accounts" ("id"), "performing_user_id" bigint NOT NULL, "action" character varying NOT NULL, "hostname" character varying NOT NULL, "pid" character varying NOT NULL, "uuid" character varying NOT NULL, "event_type" character varying NOT NULL, "request_id" character varying, "created_at" timestamp NOT NULL);
CREATE INDEX "index_auditor_pseudonym_records_on_pseudonym_id" ON "public"."auditor_pseudonym_records" ("pseudonym_id");
CREATE INDEX "index_auditor_pseudonym_records_on_root_account_id" ON "public"."auditor_pseudonym_records" ("root_account_id");
CREATE INDEX "index_auditor_pseudonym_records_on_uuid" ON "public"."auditor_pseudonym_records" ("uuid");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."auditor_pseudonym_records" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."auditor_pseudonym_records" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."authentication_providers" ("id" bigserial primary key, "account_id" bigint NOT NULL CONSTRAINT "fk_rails_2cd97ede08" REFERENCES "public"."accounts" ("id"), "auth_port" integer, "auth_host" character varying(255), "auth_base" character varying(255), "auth_username" character varying(255), "auth_crypted_password" character varying(2048), "auth_password_salt" character varying(255), "auth_type" character varying(255), "auth_over_tls" character varying(255) DEFAULT 'start_tls', "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "log_in_url" character varying(255), "log_out_url" character varying(255), "identifier_format" character varying(255), "certificate_fingerprint" text, "entity_id" character varying(255), "auth_filter" text, "requested_authn_context" character varying(255), "last_timeout_failure" timestamp, "login_attribute" text, "idp_entity_id" character varying(255), "position" integer, "parent_registration" boolean DEFAULT FALSE NOT NULL, "workflow_state" character varying(255) DEFAULT 'active' NOT NULL, "jit_provisioning" boolean DEFAULT FALSE NOT NULL, "metadata_uri" character varying(255), "settings" jsonb DEFAULT '{}' NOT NULL, "internal_ca" text, "verify_tls_cert_opt_in" boolean DEFAULT FALSE NOT NULL);
CREATE INDEX "index_authentication_providers_on_account_id" ON "public"."authentication_providers" ("account_id");
CREATE INDEX "index_authentication_providers_on_workflow_state" ON "public"."authentication_providers" ("workflow_state");
CREATE INDEX "index_authentication_providers_on_metadata_uri" ON "public"."authentication_providers" ("metadata_uri") WHERE metadata_uri IS NOT NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."authentication_providers" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."authentication_providers" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."auto_grade_results" ("id" bigserial primary key, "submission_id" bigint NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_c5baa2ff99" REFERENCES "public"."accounts" ("id"), "attempt" integer NOT NULL, "grade_data" jsonb NOT NULL, "error_message" character varying(255) DEFAULT NULL, "grading_attempts" integer DEFAULT 0 NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL);
CREATE UNIQUE INDEX "index_auto_grade_results_replica_identity" ON "public"."auto_grade_results" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_auto_grade_results_on_submission_id_and_attempt" ON "public"."auto_grade_results" ("submission_id", "attempt");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."auto_grade_results" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."auto_grade_results" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."blackout_dates" ("id" bigserial primary key, "context_type" character varying NOT NULL, "context_id" bigint NOT NULL, "start_date" date NOT NULL, "end_date" date NOT NULL, "event_title" character varying(255) NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_519a52f507" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_blackout_dates_on_context_type_and_context_id" ON "public"."blackout_dates" ("context_type", "context_id");
CREATE UNIQUE INDEX "index_blackout_dates_replica_identity" ON "public"."blackout_dates" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."blackout_dates" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."blackout_dates" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."block_editors" ("id" bigserial primary key, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_bec365c139" REFERENCES "public"."accounts" ("id"), "context_type" character varying NOT NULL, "context_id" bigint NOT NULL, "time" bigint, "blocks" jsonb NOT NULL, "editor_version" character varying, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL);
CREATE INDEX "index_block_editors_on_context" ON "public"."block_editors" ("context_type", "context_id");
CREATE UNIQUE INDEX "index_block_editors_replica_identity" ON "public"."block_editors" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."block_editors" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."block_editors" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."block_editor_templates" ("id" bigserial primary key, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_9c18e513ab" REFERENCES "public"."accounts" ("id"), "context_type" character varying NOT NULL, "context_id" bigint NOT NULL, "name" character varying(255) NOT NULL, "description" character varying(255), "tags" character varying[] DEFAULT '{}' NOT NULL, "node_tree" jsonb NOT NULL, "editor_version" character varying(255) NOT NULL, "template_type" character varying(255) NOT NULL, "thumbnail" text, "workflow_state" character varying(255) NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL);
CREATE INDEX "index_block_editor_templates_on_context" ON "public"."block_editor_templates" ("context_type", "context_id");
CREATE UNIQUE INDEX "index_block_editor_templates_replica_identity" ON "public"."block_editor_templates" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_block_editor_templates_on_id_and_type" ON "public"."block_editor_templates" ("id", "root_account_id", "template_type");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."block_editor_templates" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."block_editor_templates" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."bookmarks_bookmarks" ("id" bigserial primary key, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_1c845e4204" REFERENCES "public"."users" ("id"), "name" text NOT NULL, "url" text NOT NULL, "position" integer, "json" text);
CREATE INDEX "index_bookmarks_bookmarks_on_user_id" ON "public"."bookmarks_bookmarks" ("user_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."bookmarks_bookmarks" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."bookmarks_bookmarks" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."brand_configs" ("md5" character varying(32) NOT NULL, "variables" text, "share" boolean DEFAULT FALSE NOT NULL, "name" character varying(255), "created_at" timestamp NOT NULL, "js_overrides" text, "css_overrides" text, "mobile_js_overrides" text, "mobile_css_overrides" text, "parent_md5" character varying(255), PRIMARY KEY ("md5"));
CREATE INDEX "index_brand_configs_on_share" ON "public"."brand_configs" ("share");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."brand_configs" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."brand_configs" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."calendar_events" ("id" bigserial primary key, "title" character varying(255), "description" text, "location_name" text, "location_address" text, "start_at" timestamp, "end_at" timestamp, "context_id" bigint NOT NULL, "context_type" character varying(255) NOT NULL, "workflow_state" character varying(255) NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "user_id" bigint CONSTRAINT "fk_rails_930e3c0bf4" REFERENCES "public"."users" ("id"), "all_day" boolean, "all_day_date" date, "deleted_at" timestamp, "cloned_item_id" bigint CONSTRAINT "fk_rails_75957d2da8" REFERENCES "public"."cloned_items" ("id"), "context_code" character varying(255), "migration_id" character varying(255), "time_zone_edited" character varying(255), "parent_calendar_event_id" bigint CONSTRAINT "fk_rails_0e82f26e3c" REFERENCES "public"."calendar_events" ("id"), "effective_context_code" character varying(255), "participants_per_appointment" integer, "override_participants_per_appointment" boolean, "comments" text, "timetable_code" character varying(255), "web_conference_id" bigint, "root_account_id" bigint CONSTRAINT "fk_rails_2069d7cd39" REFERENCES "public"."accounts" ("id"), "important_dates" boolean DEFAULT FALSE NOT NULL, "rrule" character varying(255), "series_uuid" uuid, "series_head" boolean, "blackout_date" boolean DEFAULT FALSE NOT NULL);
CREATE INDEX "index_calendar_events_on_start_at" ON "public"."calendar_events" ("start_at") WHERE workflow_state<>'deleted';
CREATE INDEX "index_calendar_events_on_user_id" ON "public"."calendar_events" ("user_id");
CREATE INDEX "index_calendar_events_on_cloned_item_id" ON "public"."calendar_events" ("cloned_item_id") WHERE cloned_item_id IS NOT NULL;
CREATE INDEX "index_calendar_events_on_context_code" ON "public"."calendar_events" ("context_code");
CREATE INDEX "index_calendar_events_on_parent_calendar_event_id" ON "public"."calendar_events" ("parent_calendar_event_id");
CREATE INDEX "index_calendar_events_on_effective_context_code" ON "public"."calendar_events" ("effective_context_code") WHERE effective_context_code IS NOT NULL;
CREATE INDEX "index_calendar_events_on_web_conference_id" ON "public"."calendar_events" ("web_conference_id") WHERE web_conference_id IS NOT NULL;
CREATE INDEX "index_calendar_events_on_root_account_id" ON "public"."calendar_events" ("root_account_id");
CREATE INDEX "index_calendar_events_on_important_dates" ON "public"."calendar_events" ("important_dates") WHERE "important_dates";
CREATE INDEX "index_calendar_events_on_series_uuid" ON "public"."calendar_events" ("series_uuid");
CREATE INDEX "index_calendar_events_on_context_id_and_context_type" ON "public"."calendar_events" ("context_id", "context_type");
CREATE UNIQUE INDEX "index_calendar_events_on_context_and_timetable_code" ON "public"."calendar_events" ("context_id", "context_type", "timetable_code") WHERE timetable_code IS NOT NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."calendar_events" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."calendar_events" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."canvadocs" ("id" bigserial primary key, "document_id" character varying(255), "process_state" character varying(255), "attachment_id" bigint NOT NULL CONSTRAINT "fk_rails_0e9b385b60" REFERENCES "public"."attachments" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "has_annotations" boolean);
CREATE UNIQUE INDEX "index_canvadocs_on_document_id" ON "public"."canvadocs" ("document_id");
CREATE INDEX "index_canvadocs_on_attachment_id" ON "public"."canvadocs" ("attachment_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."canvadocs" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."canvadocs" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."canvadocs_annotation_contexts" ("id" bigserial primary key, "attachment_id" bigint NOT NULL CONSTRAINT "fk_rails_e80a1d9a96" REFERENCES "public"."attachments" ("id"), "submission_id" bigint NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_acf2663758" REFERENCES "public"."accounts" ("id"), "launch_id" character varying NOT NULL, "submission_attempt" integer, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE INDEX "index_canvadocs_annotation_contexts_on_submission_id" ON "public"."canvadocs_annotation_contexts" ("submission_id");
CREATE INDEX "index_canvadocs_annotation_contexts_on_root_account_id" ON "public"."canvadocs_annotation_contexts" ("root_account_id");
CREATE UNIQUE INDEX "index_attachment_attempt_submission" ON "public"."canvadocs_annotation_contexts" ("attachment_id", "submission_attempt", "submission_id");
CREATE UNIQUE INDEX "index_attachment_submission" ON "public"."canvadocs_annotation_contexts" ("attachment_id", "submission_id") WHERE submission_attempt IS NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."canvadocs_annotation_contexts" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."canvadocs_annotation_contexts" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."canvadocs_submissions" ("id" bigserial primary key, "canvadoc_id" bigint, "submission_id" bigint NOT NULL);
CREATE INDEX "index_canvadocs_submissions_on_canvadoc_id" ON "public"."canvadocs_submissions" ("canvadoc_id");
CREATE INDEX "index_canvadocs_submissions_on_submission_id" ON "public"."canvadocs_submissions" ("submission_id");
CREATE UNIQUE INDEX "unique_submissions_and_canvadocs" ON "public"."canvadocs_submissions" ("submission_id", "canvadoc_id") WHERE canvadoc_id IS NOT NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."canvadocs_submissions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."canvadocs_submissions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."canvas_metadata" ("id" bigserial primary key, "key" character varying NOT NULL, "payload" jsonb NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE UNIQUE INDEX "index_canvas_metadata_on_key" ON "public"."canvas_metadata" ("key");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."canvas_metadata" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."canvas_metadata" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."collaborations" ("id" bigserial primary key, "collaboration_type" character varying(255), "document_id" character varying(255), "user_id" bigint CONSTRAINT "fk_rails_3e8ae0af8a" REFERENCES "public"."users" ("id"), "context_id" bigint, "context_type" character varying(255), "url" character varying(255), "uuid" character varying(255), "data" text, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "description" text, "title" character varying(255) NOT NULL, "workflow_state" character varying(255) DEFAULT 'active' NOT NULL, "deleted_at" timestamp, "context_code" character varying(255), "type" character varying(255), "resource_link_lookup_uuid" uuid, "root_account_id" bigint CONSTRAINT "fk_rails_f5bce15519" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_collaborations_on_user_id" ON "public"."collaborations" ("user_id");
CREATE INDEX "index_collaborations_on_root_account_id" ON "public"."collaborations" ("root_account_id");
CREATE INDEX "index_collaborations_on_context_id_and_context_type" ON "public"."collaborations" ("context_id", "context_type");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."collaborations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."collaborations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."collaborators" ("id" bigserial primary key, "user_id" bigint CONSTRAINT "fk_rails_3d4aaacbb1" REFERENCES "public"."users" ("id"), "collaboration_id" bigint CONSTRAINT "fk_rails_02c23caf02" REFERENCES "public"."collaborations" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "authorized_service_user_id" character varying(255), "group_id" bigint);
CREATE INDEX "index_collaborators_on_user_id" ON "public"."collaborators" ("user_id");
CREATE INDEX "index_collaborators_on_collaboration_id" ON "public"."collaborators" ("collaboration_id");
CREATE INDEX "index_collaborators_on_group_id" ON "public"."collaborators" ("group_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."collaborators" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."collaborators" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."comment_bank_items" ("id" bigserial primary key, "course_id" bigint NOT NULL CONSTRAINT "fk_rails_054ffaf73d" REFERENCES "public"."courses" ("id"), "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_adf174e129" REFERENCES "public"."accounts" ("id"), "user_id" bigint NOT NULL CONSTRAINT "fk_rails_406668e8c1" REFERENCES "public"."users" ("id"), "comment" text NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, "workflow_state" character varying DEFAULT 'active' NOT NULL, "assignment_id" bigint CONSTRAINT "fk_rails_f3cde4d863" REFERENCES "public"."assignments" ("id"));
CREATE INDEX "index_comment_bank_items_on_course_id" ON "public"."comment_bank_items" ("course_id");
CREATE INDEX "index_comment_bank_items_on_user_id" ON "public"."comment_bank_items" ("user_id");
CREATE INDEX "index_comment_bank_items_on_assignment_id" ON "public"."comment_bank_items" ("assignment_id");
CREATE INDEX "index_active_comment_bank_items_on_user" ON "public"."comment_bank_items" ("user_id") WHERE workflow_state <> 'deleted';
CREATE UNIQUE INDEX "index_comment_bank_items_replica_identity" ON "public"."comment_bank_items" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."comment_bank_items" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."comment_bank_items" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."communication_channels" ("id" bigserial primary key, "path" character varying(255) NOT NULL, "path_type" character varying(255) DEFAULT 'email' NOT NULL, "position" integer, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_cd70d006a2" REFERENCES "public"."users" ("id"), "pseudonym_id" bigint, "bounce_count" integer DEFAULT 0, "workflow_state" character varying(255) NOT NULL, "confirmation_code" character varying(255), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "build_pseudonym_on_confirm" boolean, "last_bounce_at" timestamp, "last_bounce_details" text, "last_suppression_bounce_at" timestamp, "last_transient_bounce_at" timestamp, "last_transient_bounce_details" text, "confirmation_code_expires_at" timestamp, "confirmation_sent_count" integer DEFAULT 0 NOT NULL, "root_account_ids" bigint[], "confirmation_redirect" character varying);
CREATE INDEX "index_communication_channels_on_confirmation_code" ON "public"."communication_channels" ("confirmation_code");
CREATE INDEX "index_communication_channels_on_last_bounce_at" ON "public"."communication_channels" ("last_bounce_at") WHERE bounce_count > 0;
CREATE INDEX "index_communication_channels_on_pseudonym_id_and_position" ON "public"."communication_channels" ("pseudonym_id", "position");
CREATE INDEX "index_communication_channels_on_user_id_and_position" ON "public"."communication_channels" ("user_id", "position");
CREATE INDEX "index_communication_channels_on_path_and_path_type" ON "public"."communication_channels" (LOWER(path), path_type);
CREATE INDEX "index_gin_trgm_communication_channels_path" ON "public"."communication_channels" USING gin (lower(path) public.gin_trgm_ops);
CREATE UNIQUE INDEX "index_communication_channels_on_user_id_and_path_and_path_type" ON "public"."communication_channels" (user_id, LOWER(path), path_type);
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."communication_channels" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."communication_channels" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."conditional_release_rules" ("id" bigserial primary key, "course_id" bigint CONSTRAINT "fk_rails_8acbb32e82" REFERENCES "public"."courses" ("id"), "trigger_assignment_id" bigint CONSTRAINT "fk_rails_b40260f69d" REFERENCES "public"."assignments" ("id"), "deleted_at" timestamp, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_63aa2864f6" REFERENCES "public"."accounts" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE INDEX "index_conditional_release_rules_on_course_id" ON "public"."conditional_release_rules" ("course_id");
CREATE INDEX "index_conditional_release_rules_on_trigger_assignment_id" ON "public"."conditional_release_rules" ("trigger_assignment_id");
CREATE INDEX "index_cr_rules_on_root_account_id" ON "public"."conditional_release_rules" ("root_account_id");
CREATE INDEX "index_cr_rules_on_account_and_course" ON "public"."conditional_release_rules" ("root_account_id", "course_id") WHERE deleted_at IS NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."conditional_release_rules" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."conditional_release_rules" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."conditional_release_scoring_ranges" ("id" bigserial primary key, "rule_id" bigint NOT NULL CONSTRAINT "fk_rails_465cc7ee68" REFERENCES "public"."conditional_release_rules" ("id"), "lower_bound" decimal, "upper_bound" decimal, "position" integer, "deleted_at" timestamp, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_1e01dde724" REFERENCES "public"."accounts" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE INDEX "index_cr_scoring_ranges_on_rule_id" ON "public"."conditional_release_scoring_ranges" ("rule_id") WHERE deleted_at IS NULL;
CREATE INDEX "index_cr_scoring_ranges_on_root_account_id" ON "public"."conditional_release_scoring_ranges" ("root_account_id");
CREATE INDEX "index_conditional_release_scoring_ranges_on_rule_id" ON "public"."conditional_release_scoring_ranges" ("rule_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."conditional_release_scoring_ranges" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."conditional_release_scoring_ranges" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."conditional_release_assignment_sets" ("id" bigserial primary key, "scoring_range_id" bigint NOT NULL CONSTRAINT "fk_rails_0c8dc99f75" REFERENCES "public"."conditional_release_scoring_ranges" ("id"), "position" integer, "deleted_at" timestamp, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_e074bec622" REFERENCES "public"."accounts" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE INDEX "index_cr_assignment_sets_on_scoring_range_id" ON "public"."conditional_release_assignment_sets" ("scoring_range_id") WHERE deleted_at IS NULL;
CREATE INDEX "index_cr_assignment_sets_on_root_account_id" ON "public"."conditional_release_assignment_sets" ("root_account_id");
CREATE INDEX "index_conditional_release_assignment_sets_on_scoring_range_id" ON "public"."conditional_release_assignment_sets" ("scoring_range_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."conditional_release_assignment_sets" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."conditional_release_assignment_sets" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."conditional_release_assignment_set_associations" ("id" bigserial primary key, "assignment_set_id" bigint CONSTRAINT "fk_rails_5eb00a6e83" REFERENCES "public"."conditional_release_assignment_sets" ("id"), "assignment_id" bigint CONSTRAINT "fk_rails_1ef1909e3b" REFERENCES "public"."assignments" ("id"), "position" integer, "deleted_at" timestamp, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_3ec0562eca" REFERENCES "public"."accounts" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE INDEX "index_crasa_on_assignment_set_id" ON "public"."conditional_release_assignment_set_associations" ("assignment_set_id") WHERE assignment_set_id IS NOT NULL;
CREATE INDEX "index_cr_assignment_set_associations_on_set" ON "public"."conditional_release_assignment_set_associations" ("assignment_id") WHERE deleted_at IS NULL;
CREATE INDEX "index_cr_assignment_set_associations_on_root_account_id" ON "public"."conditional_release_assignment_set_associations" ("root_account_id");
CREATE UNIQUE INDEX "index_cr_assignment_set_associations_on_assignment_and_set" ON "public"."conditional_release_assignment_set_associations" ("assignment_id", "assignment_set_id") WHERE deleted_at IS NULL;
CREATE INDEX "index_crasa_on_assignment_id" ON "public"."conditional_release_assignment_set_associations" ("assignment_id") WHERE assignment_id IS NOT NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."conditional_release_assignment_set_associations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."conditional_release_assignment_set_associations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."conditional_release_assignment_set_actions" ("id" bigserial primary key, "action" character varying NOT NULL, "source" character varying NOT NULL, "student_id" bigint NOT NULL, "actor_id" bigint NOT NULL, "assignment_set_id" bigint, "deleted_at" timestamp, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_941f76f503" REFERENCES "public"."accounts" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE INDEX "index_cr_assignment_set_actions_on_root_account_id" ON "public"."conditional_release_assignment_set_actions" ("root_account_id");
CREATE INDEX "index_cr_assignment_set_actions_on_assignment_set_id" ON "public"."conditional_release_assignment_set_actions" ("assignment_set_id") WHERE deleted_at IS NULL;
CREATE INDEX "index_cr_assignment_set_actions_on_set_and_student" ON "public"."conditional_release_assignment_set_actions" ("assignment_set_id", "student_id", "created_at" DESC) WHERE deleted_at IS NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."conditional_release_assignment_set_actions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."conditional_release_assignment_set_actions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."content_exports" ("id" bigserial primary key, "user_id" bigint CONSTRAINT "fk_rails_6364a4a05e" REFERENCES "public"."users" ("id"), "attachment_id" bigint CONSTRAINT "fk_rails_08b467f95d" REFERENCES "public"."attachments" ("id"), "export_type" character varying(255), "settings" text, "progress" float, "workflow_state" character varying(255) NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "content_migration_id" bigint, "context_type" character varying(255), "context_id" bigint, "global_identifiers" boolean DEFAULT FALSE NOT NULL);
CREATE INDEX "index_content_exports_on_user_id" ON "public"."content_exports" ("user_id") WHERE user_id IS NOT NULL;
CREATE INDEX "index_content_exports_on_attachment_id" ON "public"."content_exports" ("attachment_id");
CREATE INDEX "index_content_exports_on_content_migration_id" ON "public"."content_exports" ("content_migration_id");
CREATE INDEX "index_content_exports_on_context_id_and_context_type" ON "public"."content_exports" ("context_id", "context_type");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."content_exports" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."content_exports" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."content_migrations" ("id" bigserial primary key, "context_id" bigint NOT NULL, "user_id" bigint CONSTRAINT "fk_rails_c8d17d44ae" REFERENCES "public"."users" ("id"), "workflow_state" character varying(255) NOT NULL, "migration_settings" text, "started_at" timestamp, "finished_at" timestamp, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "progress" float, "context_type" character varying(255), "attachment_id" bigint, "overview_attachment_id" bigint CONSTRAINT "fk_rails_471c20026b" REFERENCES "public"."attachments" ("id"), "exported_attachment_id" bigint CONSTRAINT "fk_rails_c1bf6cc5e9" REFERENCES "public"."attachments" ("id"), "source_course_id" bigint, "migration_type" character varying(255), "child_subscription_id" bigint, "root_account_id" bigint CONSTRAINT "fk_rails_27f5fdeb82" REFERENCES "public"."accounts" ("id"), "asset_map_attachment_id" bigint CONSTRAINT "fk_rails_4ec369896b" REFERENCES "public"."attachments" ("id"));
CREATE INDEX "index_content_migrations_on_user_id" ON "public"."content_migrations" ("user_id") WHERE user_id IS NOT NULL;
CREATE INDEX "index_content_migrations_on_attachment_id" ON "public"."content_migrations" ("attachment_id") WHERE attachment_id IS NOT NULL;
CREATE INDEX "index_content_migrations_on_overview_attachment_id" ON "public"."content_migrations" ("overview_attachment_id") WHERE overview_attachment_id IS NOT NULL;
CREATE INDEX "index_content_migrations_on_exported_attachment_id" ON "public"."content_migrations" ("exported_attachment_id") WHERE exported_attachment_id IS NOT NULL;
CREATE INDEX "index_content_migrations_on_source_course_id" ON "public"."content_migrations" ("source_course_id") WHERE source_course_id IS NOT NULL;
CREATE INDEX "index_content_migrations_on_child_subscription_id" ON "public"."content_migrations" ("child_subscription_id") WHERE child_subscription_id IS NOT NULL;
CREATE INDEX "index_content_migrations_on_root_account_id" ON "public"."content_migrations" ("root_account_id");
CREATE INDEX "index_content_migrations_on_asset_map_attachment_id" ON "public"."content_migrations" ("asset_map_attachment_id") WHERE asset_map_attachment_id IS NOT NULL;
CREATE INDEX "index_content_migrations_on_context_id_and_id_no_clause" ON "public"."content_migrations" ("context_id", "id");
CREATE INDEX "index_content_migrations_on_context_id_and_id" ON "public"."content_migrations" ("context_id", "id") WHERE workflow_state='queued';
CREATE INDEX "index_content_migrations_blocked_migrations" ON "public"."content_migrations" ("context_id", "started_at") WHERE started_at IS NOT NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."content_migrations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."content_migrations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."content_participations" ("id" bigserial primary key, "content_type" character varying(255) NOT NULL, "content_id" bigint NOT NULL, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_a223bf6cde" REFERENCES "public"."users" ("id"), "workflow_state" character varying(255) NOT NULL, "root_account_id" bigint CONSTRAINT "fk_rails_8513d41810" REFERENCES "public"."accounts" ("id"), "content_item" character varying DEFAULT 'grade' NOT NULL, "created_at" timestamp(6) DEFAULT now() NOT NULL, "updated_at" timestamp(6) DEFAULT now() NOT NULL);
CREATE INDEX "index_content_participations_on_user_id" ON "public"."content_participations" ("user_id");
CREATE INDEX "index_content_participations_on_root_account_id" ON "public"."content_participations" ("root_account_id");
CREATE UNIQUE INDEX "index_content_participations_by_type_uniquely" ON "public"."content_participations" ("content_id", "content_type", "user_id", "content_item");
CREATE INDEX "index_content_participations_on_user_id_unread" ON "public"."content_participations" ("user_id") WHERE workflow_state = 'unread';
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."content_participations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."content_participations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."content_participation_counts" ("id" bigserial primary key, "content_type" character varying(255), "context_type" character varying(255), "context_id" bigint, "user_id" bigint, "unread_count" integer DEFAULT 0, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "root_account_id" bigint CONSTRAINT "fk_rails_d62b914b96" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_content_participation_counts_on_user_id" ON "public"."content_participation_counts" ("user_id") WHERE user_id IS NOT NULL;
CREATE INDEX "index_content_participation_counts_on_root_account_id" ON "public"."content_participation_counts" ("root_account_id");
CREATE UNIQUE INDEX "index_content_participation_counts_uniquely" ON "public"."content_participation_counts" ("context_id", "context_type", "user_id", "content_type");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."content_participation_counts" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."content_participation_counts" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."content_shares" ("id" bigserial primary key, "name" text NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_16c705c4c6" REFERENCES "public"."users" ("id"), "content_export_id" bigint NOT NULL, "sender_id" bigint CONSTRAINT "fk_rails_ba88218dc2" REFERENCES "public"."users" ("id"), "read_state" character varying(255) NOT NULL, "type" character varying(255) NOT NULL, "root_account_id" bigint);
CREATE INDEX "index_content_shares_on_content_export_id" ON "public"."content_shares" ("content_export_id");
CREATE INDEX "index_content_shares_on_sender_id" ON "public"."content_shares" ("sender_id") WHERE sender_id IS NOT NULL;
CREATE INDEX "index_content_shares_on_root_account_id" ON "public"."content_shares" ("root_account_id");
CREATE UNIQUE INDEX "index_content_shares_on_user_and_content_export_and_sender_ids" ON "public"."content_shares" ("user_id", "content_export_id", "sender_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."content_shares" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."content_shares" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."content_tags" ("id" bigserial primary key, "content_id" bigint, "content_type" character varying(255), "context_id" bigint NOT NULL, "context_type" character varying(255) NOT NULL, "title" text, "tag" character varying(255), "url" text, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "comments" text, "tag_type" character varying(255) DEFAULT 'default', "context_module_id" bigint, "position" integer, "indent" integer, "migration_id" character varying(255), "learning_outcome_id" bigint, "context_code" character varying(255), "mastery_score" float, "rubric_association_id" bigint, "workflow_state" character varying(255) DEFAULT 'active' NOT NULL, "cloned_item_id" bigint CONSTRAINT "fk_rails_7376a606b8" REFERENCES "public"."cloned_items" ("id"), "associated_asset_id" bigint, "associated_asset_type" character varying(255), "new_tab" boolean, "link_settings" jsonb, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_d8dc8497a2" REFERENCES "public"."accounts" ("id"), "external_data" jsonb);
CREATE INDEX "index_content_tags_on_context_module_id" ON "public"."content_tags" ("context_module_id");
CREATE INDEX "index_content_tags_on_learning_outcome_id" ON "public"."content_tags" ("learning_outcome_id") WHERE learning_outcome_id IS NOT NULL;
CREATE INDEX "index_content_tags_on_cloned_item_id" ON "public"."content_tags" ("cloned_item_id") WHERE cloned_item_id IS NOT NULL;
CREATE UNIQUE INDEX "index_content_tags_replica_identity" ON "public"."content_tags" ("root_account_id", "id");
CREATE INDEX "index_content_tags_on_content_id_and_content_type" ON "public"."content_tags" ("content_id", "content_type");
CREATE INDEX "index_content_tags_on_context_id_and_context_type" ON "public"."content_tags" ("context_id", "context_type");
CREATE INDEX "index_content_tags_on_associated_asset" ON "public"."content_tags" ("associated_asset_id", "associated_asset_type");
CREATE INDEX "index_content_tags_on_context_when_active" ON "public"."content_tags" ("context_id", "context_type", "content_type") WHERE workflow_state = 'active';
CREATE INDEX "index_content_tags_for_due_date_cacher" ON "public"."content_tags" ("content_type", "context_type", "context_id") WHERE workflow_state<>'deleted';
CREATE INDEX "index_content_tags_on_context_id_and_content_id_for_accounts" ON "public"."content_tags" ("context_id", "content_id") WHERE context_type = 'Account';
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."content_tags" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."content_tags" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."context_external_tools" ("id" bigserial primary key, "context_id" bigint, "context_type" character varying(255), "domain" character varying(255), "url" character varying(4096), "shared_secret" text NOT NULL, "consumer_key" text NOT NULL, "name" character varying(255) NOT NULL, "description" text, "settings" text, "workflow_state" character varying(255) NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "migration_id" character varying(255), "cloned_item_id" bigint CONSTRAINT "fk_rails_27d8c7c29b" REFERENCES "public"."cloned_items" ("id"), "tool_id" character varying(255), "not_selectable" boolean DEFAULT FALSE NOT NULL, "app_center_id" character varying(255), "allow_membership_service_access" boolean DEFAULT FALSE NOT NULL, "developer_key_id" bigint, "root_account_id" bigint NOT NULL, "is_rce_favorite" boolean DEFAULT FALSE NOT NULL, "identity_hash" character varying(64), "lti_version" character varying(8) DEFAULT '1.1' NOT NULL, "unified_tool_id" character varying(255), "unified_tool_id_needs_update" boolean DEFAULT FALSE NOT NULL, "unified_tool_id_last_updated_at" timestamp(6), "lti_registration_id" bigint, "asset_processor_eula_required" boolean);
CREATE INDEX "index_context_external_tools_on_consumer_key" ON "public"."context_external_tools" ("consumer_key");
CREATE INDEX "index_context_external_tools_on_cloned_item_id" ON "public"."context_external_tools" ("cloned_item_id") WHERE cloned_item_id IS NOT NULL;
CREATE INDEX "index_context_external_tools_on_tool_id" ON "public"."context_external_tools" ("tool_id");
CREATE INDEX "index_context_external_tools_on_developer_key_id" ON "public"."context_external_tools" ("developer_key_id");
CREATE INDEX "index_context_external_tools_on_identity_hash" ON "public"."context_external_tools" ("identity_hash") WHERE identity_hash <> 'duplicate';
CREATE INDEX "index_context_external_tools_on_lti_registration_id" ON "public"."context_external_tools" ("lti_registration_id") WHERE lti_registration_id IS NOT NULL;
CREATE UNIQUE INDEX "index_context_external_tools_replica_identity" ON "public"."context_external_tools" ("root_account_id", "id");
CREATE INDEX "index_context_external_tools_on_context_id_and_context_type" ON "public"."context_external_tools" ("context_id", "context_type");
CREATE INDEX "index_external_tools_on_context_and_migration_id" ON "public"."context_external_tools" ("context_id", "context_type", "migration_id") WHERE migration_id IS NOT NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."context_external_tools" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."context_external_tools" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."context_external_tool_placements" ("id" bigserial primary key, "placement_type" character varying(255), "context_external_tool_id" bigint NOT NULL CONSTRAINT "fk_rails_dbbdbf40e7" REFERENCES "public"."context_external_tools" ("id"));
CREATE INDEX "external_tool_placements_tool_id" ON "public"."context_external_tool_placements" ("context_external_tool_id");
CREATE UNIQUE INDEX "external_tool_placements_type_and_tool_id" ON "public"."context_external_tool_placements" ("placement_type", "context_external_tool_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."context_external_tool_placements" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."context_external_tool_placements" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."context_modules" ("id" bigserial primary key, "context_id" bigint NOT NULL, "context_type" character varying(255) NOT NULL, "name" text, "position" integer, "prerequisites" text, "completion_requirements" text, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "workflow_state" character varying(255) DEFAULT 'active' NOT NULL, "deleted_at" timestamp, "unlock_at" timestamp, "migration_id" character varying(255), "require_sequential_progress" boolean, "cloned_item_id" bigint CONSTRAINT "fk_rails_03f6fc5c38" REFERENCES "public"."cloned_items" ("id"), "completion_events" text, "requirement_count" integer, "root_account_id" bigint CONSTRAINT "fk_rails_f4c873d758" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_context_modules_on_cloned_item_id" ON "public"."context_modules" ("cloned_item_id") WHERE cloned_item_id IS NOT NULL;
CREATE INDEX "index_context_modules_on_root_account_id" ON "public"."context_modules" ("root_account_id");
CREATE INDEX "index_context_modules_on_context_id_and_context_type" ON "public"."context_modules" ("context_id", "context_type");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."context_modules" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."context_modules" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."context_module_progressions" ("id" bigserial primary key, "context_module_id" bigint CONSTRAINT "fk_rails_9cc1157b30" REFERENCES "public"."context_modules" ("id"), "user_id" bigint CONSTRAINT "fk_rails_736970326a" REFERENCES "public"."users" ("id"), "requirements_met" text, "workflow_state" character varying(255) NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "collapsed" boolean, "current_position" integer, "completed_at" timestamp, "current" boolean, "lock_version" integer DEFAULT 0 NOT NULL, "evaluated_at" timestamp, "incomplete_requirements" text, "root_account_id" bigint CONSTRAINT "fk_rails_786d10d2ce" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_context_module_progressions_on_context_module_id" ON "public"."context_module_progressions" ("context_module_id");
CREATE INDEX "index_context_module_progressions_on_root_account_id" ON "public"."context_module_progressions" ("root_account_id");
CREATE UNIQUE INDEX "index_cmp_on_user_id_and_module_id" ON "public"."context_module_progressions" ("user_id", "context_module_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."context_module_progressions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."context_module_progressions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."conversations" ("id" bigserial primary key, "private_hash" character varying(255), "has_attachments" boolean DEFAULT FALSE NOT NULL, "has_media_objects" boolean DEFAULT FALSE NOT NULL, "tags" text, "root_account_ids" text, "subject" character varying(255), "context_type" character varying(255), "context_id" bigint, "updated_at" timestamp);
CREATE UNIQUE INDEX "index_conversations_on_private_hash" ON "public"."conversations" ("private_hash");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."conversations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."conversations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."conversation_batches" ("id" bigserial primary key, "workflow_state" character varying(255) NOT NULL, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_d068cb6c53" REFERENCES "public"."users" ("id"), "recipient_ids" text, "root_conversation_message_id" bigint NOT NULL, "conversation_message_ids" text, "tags" text, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "context_type" character varying(255), "context_id" bigint, "subject" character varying(255), "group" boolean);
CREATE INDEX "index_conversation_batches_on_root_conversation_message_id" ON "public"."conversation_batches" ("root_conversation_message_id");
CREATE INDEX "index_conversation_batches_on_user_id_and_workflow_state" ON "public"."conversation_batches" ("user_id", "workflow_state");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."conversation_batches" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."conversation_batches" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."conversation_messages" ("id" bigserial primary key, "conversation_id" bigint CONSTRAINT "fk_rails_c3c322d882" REFERENCES "public"."conversations" ("id"), "author_id" bigint, "created_at" timestamp, "generated" boolean, "body" text, "forwarded_message_ids" text, "media_comment_id" character varying(255), "media_comment_type" character varying(255), "context_id" bigint, "context_type" character varying(255), "asset_id" bigint, "asset_type" character varying(255), "attachment_ids" text, "has_attachments" boolean, "has_media_objects" boolean, "root_account_ids" text, "automated" boolean DEFAULT FALSE NOT NULL, "inbox_settings_ooo_hash" text, "updated_at" timestamp(6) DEFAULT now() NOT NULL);
CREATE INDEX "index_conversation_messages_on_author_id" ON "public"."conversation_messages" ("author_id");
CREATE INDEX "index_conversation_messages_on_conversation_id_and_created_at" ON "public"."conversation_messages" ("conversation_id", "created_at");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."conversation_messages" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."conversation_messages" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."conversation_message_participants" ("id" bigserial primary key, "conversation_message_id" bigint CONSTRAINT "fk_rails_992a8b9e13" REFERENCES "public"."conversation_messages" ("id"), "conversation_participant_id" bigint, "tags" text, "user_id" bigint, "workflow_state" character varying(255), "deleted_at" timestamp, "root_account_ids" text, "created_at" timestamp(6) DEFAULT now() NOT NULL, "updated_at" timestamp(6) DEFAULT now() NOT NULL);
CREATE INDEX "index_conversation_message_participants_on_message_id" ON "public"."conversation_message_participants" ("conversation_message_id");
CREATE INDEX "index_conversation_message_participants_on_deleted_at" ON "public"."conversation_message_participants" ("deleted_at");
CREATE INDEX "index_cmp_on_cpi_and_cmi" ON "public"."conversation_message_participants" ("conversation_participant_id", "conversation_message_id");
CREATE UNIQUE INDEX "index_conversation_message_participants_on_uid_and_message_id" ON "public"."conversation_message_participants" ("user_id", "conversation_message_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."conversation_message_participants" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."conversation_message_participants" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."conversation_participants" ("id" bigserial primary key, "conversation_id" bigint NOT NULL, "user_id" bigint NOT NULL, "last_message_at" timestamp, "subscribed" boolean DEFAULT TRUE, "workflow_state" character varying(255) NOT NULL, "last_authored_at" timestamp, "has_attachments" boolean DEFAULT FALSE NOT NULL, "has_media_objects" boolean DEFAULT FALSE NOT NULL, "message_count" integer DEFAULT 0, "label" character varying(255), "tags" text, "visible_last_authored_at" timestamp, "root_account_ids" text, "private_hash" character varying(255), "updated_at" timestamp);
CREATE INDEX "index_conversation_participants_unread_on_user_id" ON "public"."conversation_participants" ("user_id") WHERE workflow_state = 'unread';
CREATE INDEX "index_conversation_participants_on_user_id_and_last_message_at" ON "public"."conversation_participants" ("user_id", "last_message_at");
CREATE UNIQUE INDEX "index_conversation_participants_on_conversation_id_and_user_id" ON "public"."conversation_participants" ("conversation_id", "user_id");
CREATE UNIQUE INDEX "index_conversation_participants_on_private_hash_and_user_id" ON "public"."conversation_participants" ("private_hash", "user_id") WHERE private_hash IS NOT NULL;
CREATE INDEX "index_conversation_participants_on_visible_last_authored_at" ON "public"."conversation_participants" ("visible_last_authored_at");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."conversation_participants" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."conversation_participants" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."course_account_associations" ("id" bigserial primary key, "course_id" bigint NOT NULL CONSTRAINT "fk_rails_4e21d15465" REFERENCES "public"."courses" ("id"), "account_id" bigint NOT NULL CONSTRAINT "fk_rails_7d50d15200" REFERENCES "public"."accounts" ("id"), "depth" integer NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "course_section_id" bigint, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_83b1438238" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_course_account_associations_on_course_section_id" ON "public"."course_account_associations" ("course_section_id");
CREATE UNIQUE INDEX "index_course_account_associations_replica_identity" ON "public"."course_account_associations" ("root_account_id", "id");
CREATE INDEX "index_course_account_associations_on_account_id_and_depth_id" ON "public"."course_account_associations" ("account_id", "depth");
CREATE UNIQUE INDEX "index_caa_on_course_id_and_section_id_and_account_id" ON "public"."course_account_associations" ("course_id", "course_section_id", "account_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."course_account_associations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."course_account_associations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."course_paces" ("id" bigserial primary key, "course_id" bigint NOT NULL CONSTRAINT "fk_rails_2f83a182a8" REFERENCES "public"."courses" ("id"), "course_section_id" bigint, "user_id" bigint, "workflow_state" character varying(255) DEFAULT 'unpublished' NOT NULL, "end_date" date, "exclude_weekends" boolean DEFAULT TRUE NOT NULL, "hard_end_dates" boolean DEFAULT FALSE NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, "published_at" timestamp, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_12fc8e8331" REFERENCES "public"."accounts" ("id"), "migration_id" character varying, "selected_days_to_skip" character varying[] DEFAULT '{sat,sun}' NOT NULL, "assignments_weighting" text, "time_to_complete_calendar_days" integer);
CREATE INDEX "index_course_paces_on_course_id" ON "public"."course_paces" ("course_id");
CREATE UNIQUE INDEX "index_course_paces_replica_identity" ON "public"."course_paces" ("root_account_id", "id");
CREATE UNIQUE INDEX "course_paces_unique_primary_plan_index" ON "public"."course_paces" ("course_id") WHERE course_section_id IS NULL AND user_id IS NULL AND workflow_state='active';
CREATE UNIQUE INDEX "index_course_paces_on_course_section_id" ON "public"."course_paces" ("course_section_id") WHERE workflow_state='active';
CREATE UNIQUE INDEX "index_course_paces_on_course_id_and_user_id" ON "public"."course_paces" ("course_id", "user_id") WHERE workflow_state='active';
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."course_paces" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."course_paces" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."course_pace_module_items" ("id" bigserial primary key, "course_pace_id" bigint CONSTRAINT "fk_rails_5b2f18ae32" REFERENCES "public"."course_paces" ("id"), "duration" integer DEFAULT 0 NOT NULL, "module_item_id" bigint CONSTRAINT "fk_rails_ee4fdfc40d" REFERENCES "public"."content_tags" ("id"), "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_4ca1736ec9" REFERENCES "public"."accounts" ("id"), "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, "migration_id" character varying);
CREATE INDEX "index_course_pace_module_items_on_course_pace_id" ON "public"."course_pace_module_items" ("course_pace_id");
CREATE INDEX "index_course_pace_module_items_on_module_item_id" ON "public"."course_pace_module_items" ("module_item_id");
CREATE UNIQUE INDEX "index_course_pace_module_items_replica_identity" ON "public"."course_pace_module_items" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."course_pace_module_items" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."course_pace_module_items" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."course_score_statistics" ("id" bigserial primary key, "course_id" bigint NOT NULL CONSTRAINT "fk_rails_b90138cf50" REFERENCES "public"."courses" ("id"), "average" decimal(8,2) NOT NULL, "score_count" integer NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE UNIQUE INDEX "index_course_score_statistics_on_course_id" ON "public"."course_score_statistics" ("course_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."course_score_statistics" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."course_score_statistics" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."course_sections" ("id" bigserial primary key, "sis_source_id" character varying(255), "sis_batch_id" bigint CONSTRAINT "fk_rails_e050b590bb" REFERENCES "public"."sis_batches" ("id"), "course_id" bigint NOT NULL CONSTRAINT "fk_rails_616bd9cbd0" REFERENCES "public"."courses" ("id"), "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_4a0eb6ebbb" REFERENCES "public"."accounts" ("id"), "enrollment_term_id" bigint, "name" character varying(255) NOT NULL, "default_section" boolean, "accepting_enrollments" boolean, "can_manually_enroll" boolean, "start_at" timestamp, "end_at" timestamp, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "workflow_state" character varying(255) DEFAULT 'active' NOT NULL, "restrict_enrollments_to_section_dates" boolean, "nonxlist_course_id" bigint CONSTRAINT "fk_rails_e0676f34c7" REFERENCES "public"."courses" ("id"), "stuck_sis_fields" text, "integration_id" character varying(255));
CREATE INDEX "index_course_sections_on_sis_batch_id" ON "public"."course_sections" ("sis_batch_id") WHERE sis_batch_id IS NOT NULL;
CREATE INDEX "index_course_sections_on_course_id" ON "public"."course_sections" ("course_id");
CREATE INDEX "index_course_sections_on_enrollment_term_id" ON "public"."course_sections" ("enrollment_term_id");
CREATE INDEX "index_course_sections_on_nonxlist_course" ON "public"."course_sections" ("nonxlist_course_id") WHERE nonxlist_course_id IS NOT NULL;
CREATE UNIQUE INDEX "index_course_sections_replica_identity" ON "public"."course_sections" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_course_sections_on_sis_source_id_and_root_account_id" ON "public"."course_sections" ("sis_source_id", "root_account_id") WHERE sis_source_id IS NOT NULL;
CREATE UNIQUE INDEX "index_sections_on_integration_id" ON "public"."course_sections" ("integration_id", "root_account_id") WHERE integration_id IS NOT NULL;
CREATE UNIQUE INDEX "index_course_sections_unique_default_section" ON "public"."course_sections" ("course_id") WHERE default_section = 't' AND workflow_state <> 'deleted';
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."course_sections" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."course_sections" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."csp_domains" ("id" bigserial primary key, "account_id" bigint NOT NULL CONSTRAINT "fk_rails_c597b23595" REFERENCES "public"."accounts" ("id"), "domain" character varying(255) NOT NULL, "workflow_state" character varying(255) NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE UNIQUE INDEX "index_csp_domains_on_account_id_and_domain" ON "public"."csp_domains" ("account_id", "domain");
CREATE INDEX "index_csp_domains_on_account_id_and_workflow_state" ON "public"."csp_domains" ("account_id", "workflow_state");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."csp_domains" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."csp_domains" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."custom_data" ("id" bigserial primary key, "namespace" character varying(255), "user_id" bigint, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "data_json" jsonb DEFAULT '{}' NOT NULL);
CREATE UNIQUE INDEX "index_custom_data_on_user_id_and_namespace" ON "public"."custom_data" ("user_id", "namespace");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."custom_data" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."custom_data" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."custom_grade_statuses" ("id" bigserial primary key, "color" character varying(7) NOT NULL, "name" character varying(14) NOT NULL, "workflow_state" character varying(255) DEFAULT 'active' NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_722fec664d" REFERENCES "public"."accounts" ("id"), "created_by_id" bigint NOT NULL CONSTRAINT "fk_rails_241d38373b" REFERENCES "public"."users" ("id"), "deleted_by_id" bigint CONSTRAINT "fk_rails_a3d1fcbecd" REFERENCES "public"."users" ("id"), "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, "applies_to_submissions" boolean DEFAULT TRUE NOT NULL, "applies_to_final_grade" boolean DEFAULT TRUE NOT NULL, "allow_final_grade_value" boolean DEFAULT TRUE NOT NULL);
CREATE INDEX "index_custom_grade_statuses_on_created_by_id" ON "public"."custom_grade_statuses" ("created_by_id");
CREATE INDEX "index_custom_grade_statuses_on_deleted_by_id" ON "public"."custom_grade_statuses" ("deleted_by_id");
CREATE UNIQUE INDEX "index_custom_grade_statuses_replica_identity" ON "public"."custom_grade_statuses" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."custom_grade_statuses" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."custom_grade_statuses" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."custom_gradebook_columns" ("id" bigserial primary key, "title" character varying(255) NOT NULL, "position" integer NOT NULL, "workflow_state" character varying(255) DEFAULT 'active' NOT NULL, "course_id" bigint NOT NULL CONSTRAINT "fk_rails_571a48e40d" REFERENCES "public"."courses" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "teacher_notes" boolean DEFAULT FALSE NOT NULL, "read_only" boolean DEFAULT FALSE NOT NULL, "root_account_id" bigint CONSTRAINT "fk_rails_b72c4423d7" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_custom_gradebook_columns_on_course_id" ON "public"."custom_gradebook_columns" ("course_id");
CREATE INDEX "index_custom_gradebook_columns_on_root_account_id" ON "public"."custom_gradebook_columns" ("root_account_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."custom_gradebook_columns" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."custom_gradebook_columns" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."custom_gradebook_column_data" ("id" bigserial primary key, "content" character varying(255) NOT NULL, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_bc039f962e" REFERENCES "public"."users" ("id"), "custom_gradebook_column_id" bigint NOT NULL CONSTRAINT "fk_rails_b2d446b0b0" REFERENCES "public"."custom_gradebook_columns" ("id"), "root_account_id" bigint CONSTRAINT "fk_rails_a6263ab6ab" REFERENCES "public"."accounts" ("id"), "created_at" timestamp(6) DEFAULT now() NOT NULL, "updated_at" timestamp(6) DEFAULT now() NOT NULL);
CREATE INDEX "index_custom_gradebook_column_data_on_user_id" ON "public"."custom_gradebook_column_data" ("user_id");
CREATE INDEX "index_custom_gradebook_column_data_on_root_account_id" ON "public"."custom_gradebook_column_data" ("root_account_id");
CREATE UNIQUE INDEX "index_custom_gradebook_column_data_unique_column_and_user" ON "public"."custom_gradebook_column_data" ("custom_gradebook_column_id", "user_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."custom_gradebook_column_data" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."custom_gradebook_column_data" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."delayed_messages" ("id" bigserial primary key, "notification_id" bigint, "notification_policy_id" bigint, "context_id" bigint, "context_type" character varying(255), "communication_channel_id" bigint CONSTRAINT "fk_rails_3d428ac9f1" REFERENCES "public"."communication_channels" ("id"), "frequency" character varying(255), "workflow_state" character varying(255), "batched_at" timestamp, "created_at" timestamp, "updated_at" timestamp, "send_at" timestamp, "link" text, "name_of_topic" text, "summary" text, "root_account_id" bigint, "notification_policy_override_id" bigint);
CREATE INDEX "index_delayed_messages_on_notification_policy_id" ON "public"."delayed_messages" ("notification_policy_id");
CREATE INDEX "by_sent_at" ON "public"."delayed_messages" ("send_at");
CREATE INDEX "index_delayed_messages_on_notification_policy_override_id" ON "public"."delayed_messages" ("notification_policy_override_id") WHERE notification_policy_override_id IS NOT NULL;
CREATE INDEX "ws_sa" ON "public"."delayed_messages" ("workflow_state", "send_at");
CREATE INDEX "ccid_raid_ws_sa" ON "public"."delayed_messages" ("communication_channel_id", "root_account_id", "workflow_state", "send_at");
CREATE INDEX "index_delayed_messages_pending" ON "public"."delayed_messages" ("send_at") WHERE workflow_state = 'pending';
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."delayed_messages" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."delayed_messages" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."delayed_notifications" ("id" bigserial primary key, "notification_id" bigint NOT NULL, "asset_id" bigint NOT NULL, "asset_type" character varying(255) NOT NULL, "recipient_keys" text, "workflow_state" character varying(255) NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."delayed_notifications" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."delayed_notifications" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."developer_keys" ("id" bigserial primary key, "api_key" character varying(255), "email" character varying(255), "user_name" character varying(255), "account_id" bigint, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "user_id" bigint, "name" character varying(255), "redirect_uri" character varying(255), "icon_url" character varying(255), "sns_arn" character varying(255), "trusted" boolean, "force_token_reuse" boolean, "workflow_state" character varying(255) DEFAULT 'active' NOT NULL, "replace_tokens" boolean, "auto_expire_tokens" boolean DEFAULT FALSE NOT NULL, "redirect_uris" character varying(4096)[] DEFAULT '{}' NOT NULL, "notes" text, "access_token_count" integer DEFAULT 0 NOT NULL, "vendor_code" character varying, "visible" boolean DEFAULT FALSE NOT NULL, "scopes" text, "require_scopes" boolean DEFAULT FALSE NOT NULL, "test_cluster_only" boolean DEFAULT FALSE NOT NULL, "public_jwk" jsonb, "internal_service" boolean DEFAULT FALSE NOT NULL, "oidc_initiation_url" text, "public_jwk_url" character varying, "is_lti_key" boolean DEFAULT FALSE NOT NULL, "allow_includes" boolean DEFAULT FALSE NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_777bedfd18" REFERENCES "public"."accounts" ("id"), "client_credentials_audience" character varying, "service_user_id" bigint CONSTRAINT "fk_rails_5e370c2560" REFERENCES "public"."users" ("id"), "lti_registration_id" bigint, "client_type" character varying DEFAULT 'confidential' NOT NULL, "allowed_audiences" character varying(4096)[] DEFAULT '{}' NOT NULL, "authorized_flows" character varying(255)[] DEFAULT '{}' NOT NULL, "unified_tool_id" character varying(255), CONSTRAINT chk_authorized_flows_enum CHECK (authorized_flows <@ ARRAY['service_user_client_credentials']::varchar[]));
CREATE INDEX "index_developer_keys_on_vendor_code" ON "public"."developer_keys" ("vendor_code");
CREATE INDEX "index_developer_keys_on_service_user_id" ON "public"."developer_keys" ("service_user_id") WHERE service_user_id IS NOT NULL;
CREATE INDEX "index_developer_keys_on_lti_registration_id" ON "public"."developer_keys" ("lti_registration_id") WHERE lti_registration_id IS NOT NULL;
CREATE UNIQUE INDEX "index_developer_keys_replica_identity" ON "public"."developer_keys" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."developer_keys" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."developer_keys" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."developer_key_account_bindings" ("id" bigserial primary key, "account_id" bigint NOT NULL CONSTRAINT "fk_rails_8435015b54" REFERENCES "public"."accounts" ("id"), "developer_key_id" bigint NOT NULL, "workflow_state" character varying DEFAULT 'off' NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_f8286c83f0" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_developer_key_account_bindings_on_developer_key_id" ON "public"."developer_key_account_bindings" ("developer_key_id");
CREATE UNIQUE INDEX "index_developer_key_account_bindings_replica_identity" ON "public"."developer_key_account_bindings" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_dev_key_bindings_on_account_id_and_developer_key_id" ON "public"."developer_key_account_bindings" ("account_id", "developer_key_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."developer_key_account_bindings" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."developer_key_account_bindings" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."discussion_entries" ("id" bigserial primary key, "message" text, "discussion_topic_id" bigint, "user_id" bigint CONSTRAINT "fk_rails_9b275b5da7" REFERENCES "public"."users" ("id"), "parent_id" bigint CONSTRAINT "fk_rails_8a7187368b" REFERENCES "public"."discussion_entries" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "attachment_id" bigint, "workflow_state" character varying(255) DEFAULT 'active', "deleted_at" timestamp, "migration_id" character varying(255), "editor_id" bigint CONSTRAINT "fk_rails_846fecac98" REFERENCES "public"."users" ("id"), "root_entry_id" bigint CONSTRAINT "fk_rails_2a02569030" REFERENCES "public"."discussion_entries" ("id"), "depth" integer, "rating_count" integer, "rating_sum" integer, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_70b05820ac" REFERENCES "public"."accounts" ("id"), "legacy" boolean DEFAULT TRUE NOT NULL, "include_reply_preview" boolean DEFAULT FALSE NOT NULL, "is_anonymous_author" boolean DEFAULT FALSE NOT NULL, "quoted_entry_id" bigint CONSTRAINT "fk_rails_68ae881f28" REFERENCES "public"."discussion_entries" ("id"), "edited_at" timestamp(6), "pin_type" character varying, "pinned_by_id" bigint CONSTRAINT "fk_rails_650c22d01a" REFERENCES "public"."users" ("id"), "lti_id" character varying(255));
CREATE INDEX "index_discussion_entries_on_user_id" ON "public"."discussion_entries" ("user_id");
CREATE INDEX "index_discussion_entries_on_parent_id" ON "public"."discussion_entries" ("parent_id");
CREATE INDEX "index_discussion_entries_on_editor_id" ON "public"."discussion_entries" ("editor_id") WHERE editor_id IS NOT NULL;
CREATE INDEX "index_discussion_entries_on_quoted_entry_id" ON "public"."discussion_entries" ("quoted_entry_id");
CREATE INDEX "index_discussion_entries_on_pinned_by_id" ON "public"."discussion_entries" ("pinned_by_id");
CREATE UNIQUE INDEX "index_discussion_entries_replica_identity" ON "public"."discussion_entries" ("root_account_id", "id");
CREATE INDEX "index_discussion_entries_root_entry" ON "public"."discussion_entries" ("root_entry_id", "workflow_state", "created_at");
CREATE INDEX "index_discussion_entries_for_topic" ON "public"."discussion_entries" ("discussion_topic_id", "updated_at", "created_at");
CREATE INDEX "index_discussion_entries_active_on_user_id_and_topic" ON "public"."discussion_entries" ("user_id", "discussion_topic_id") WHERE workflow_state <> 'deleted';
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."discussion_entries" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."discussion_entries" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."discussion_entry_participants" ("id" bigserial primary key, "discussion_entry_id" bigint NOT NULL CONSTRAINT "fk_rails_86a01cf993" REFERENCES "public"."discussion_entries" ("id"), "user_id" bigint NOT NULL CONSTRAINT "fk_rails_c376b0a4c9" REFERENCES "public"."users" ("id"), "workflow_state" character varying(255) NOT NULL, "forced_read_state" boolean, "rating" integer, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_ef55fe937a" REFERENCES "public"."accounts" ("id"), "report_type" character varying(255), "read_at" timestamp, "created_at" timestamp(6) DEFAULT now() NOT NULL, "updated_at" timestamp(6) DEFAULT now() NOT NULL);
CREATE INDEX "index_discussion_entry_participants_on_user_id" ON "public"."discussion_entry_participants" ("user_id");
CREATE UNIQUE INDEX "index_discussion_entry_participants_replica_identity" ON "public"."discussion_entry_participants" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_entry_participant_on_entry_id_and_user_id" ON "public"."discussion_entry_participants" ("discussion_entry_id", "user_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."discussion_entry_participants" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."discussion_entry_participants" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."discussion_entry_versions" ("id" bigserial primary key, "discussion_entry_id" bigint NOT NULL CONSTRAINT "fk_rails_edbaa1d580" REFERENCES "public"."discussion_entries" ("id"), "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_4cf3ce0354" REFERENCES "public"."accounts" ("id"), "user_id" bigint CONSTRAINT "fk_rails_c4676280b0" REFERENCES "public"."users" ("id"), "version" bigint, "message" text, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL);
CREATE INDEX "index_discussion_entry_versions_on_discussion_entry_id" ON "public"."discussion_entry_versions" ("discussion_entry_id");
CREATE INDEX "index_discussion_entry_versions_on_user_id" ON "public"."discussion_entry_versions" ("user_id");
CREATE UNIQUE INDEX "index_discussion_entry_versions_replica_identity" ON "public"."discussion_entry_versions" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."discussion_entry_versions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."discussion_entry_versions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."discussion_topics" ("id" bigserial primary key, "title" character varying(255), "message" text, "context_id" bigint NOT NULL, "context_type" character varying(255) NOT NULL, "type" character varying(255), "user_id" bigint CONSTRAINT "fk_rails_99a031cbb1" REFERENCES "public"."users" ("id"), "workflow_state" character varying(255) NOT NULL, "last_reply_at" timestamp, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "delayed_post_at" timestamp, "posted_at" timestamp, "assignment_id" bigint CONSTRAINT "fk_rails_98edc2f77e" REFERENCES "public"."assignments" ("id"), "attachment_id" bigint CONSTRAINT "fk_rails_9b3acbc3f8" REFERENCES "public"."attachments" ("id"), "deleted_at" timestamp, "root_topic_id" bigint CONSTRAINT "fk_rails_4aac5d137c" REFERENCES "public"."discussion_topics" ("id"), "could_be_locked" boolean DEFAULT FALSE NOT NULL, "cloned_item_id" bigint CONSTRAINT "fk_rails_da3248778d" REFERENCES "public"."cloned_items" ("id"), "context_code" character varying(255), "position" integer, "migration_id" character varying(255), "old_assignment_id" bigint CONSTRAINT "fk_rails_6791d1877c" REFERENCES "public"."assignments" ("id"), "subtopics_refreshed_at" timestamp, "last_assignment_id" bigint, "external_feed_id" bigint, "editor_id" bigint CONSTRAINT "fk_rails_ef64949942" REFERENCES "public"."users" ("id"), "podcast_enabled" boolean DEFAULT FALSE NOT NULL, "podcast_has_student_posts" boolean DEFAULT FALSE NOT NULL, "require_initial_post" boolean DEFAULT FALSE NOT NULL, "discussion_type" character varying(255), "lock_at" timestamp, "pinned" boolean DEFAULT FALSE NOT NULL, "locked" boolean DEFAULT FALSE NOT NULL, "group_category_id" bigint, "allow_rating" boolean DEFAULT FALSE NOT NULL, "only_graders_can_rate" boolean DEFAULT FALSE NOT NULL, "sort_by_rating" boolean DEFAULT FALSE NOT NULL, "todo_date" timestamp, "is_section_specific" boolean DEFAULT FALSE NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_ecbbce6901" REFERENCES "public"."accounts" ("id"), "anonymous_state" character varying(255), "is_anonymous_author" boolean DEFAULT FALSE NOT NULL, "reply_to_entry_required_count" integer DEFAULT 0 NOT NULL, "unlock_at" timestamp(6), "only_visible_to_overrides" boolean DEFAULT FALSE NOT NULL, "summary_enabled" boolean DEFAULT FALSE NOT NULL, "edited_at" timestamp(6), "sort_order" character varying DEFAULT 'desc' NOT NULL, "sort_order_locked" boolean DEFAULT FALSE NOT NULL, "expanded" boolean DEFAULT FALSE NOT NULL, "expanded_locked" boolean DEFAULT FALSE NOT NULL, "ordered_pinned_posts" integer[] DEFAULT '{}');
CREATE INDEX "index_discussion_topics_on_user_id" ON "public"."discussion_topics" ("user_id");
CREATE INDEX "index_discussion_topics_on_workflow_state" ON "public"."discussion_topics" ("workflow_state");
CREATE INDEX "index_discussion_topics_on_assignment_id" ON "public"."discussion_topics" ("assignment_id");
CREATE INDEX "index_discussion_topics_on_attachment_id" ON "public"."discussion_topics" ("attachment_id") WHERE attachment_id IS NOT NULL;
CREATE INDEX "index_discussion_topics_on_root_topic_id" ON "public"."discussion_topics" ("root_topic_id");
CREATE INDEX "index_discussion_topics_on_cloned_item_id" ON "public"."discussion_topics" ("cloned_item_id") WHERE cloned_item_id IS NOT NULL;
CREATE INDEX "index_discussion_topics_on_old_assignment_id" ON "public"."discussion_topics" ("old_assignment_id") WHERE old_assignment_id IS NOT NULL;
CREATE INDEX "index_discussion_topics_on_external_feed_id" ON "public"."discussion_topics" ("external_feed_id") WHERE external_feed_id IS NOT NULL;
CREATE INDEX "index_discussion_topics_on_editor_id" ON "public"."discussion_topics" ("editor_id") WHERE editor_id IS NOT NULL;
CREATE INDEX "index_discussion_topics_on_group_category_id" ON "public"."discussion_topics" ("group_category_id") WHERE group_category_id IS NOT NULL;
CREATE UNIQUE INDEX "index_discussion_topics_replica_identity" ON "public"."discussion_topics" ("root_account_id", "id");
CREATE INDEX "index_discussion_topics_on_context_id_and_position" ON "public"."discussion_topics" ("context_id", "position");
CREATE INDEX "index_discussion_topics_on_id_and_type" ON "public"."discussion_topics" ("id", "type");
CREATE UNIQUE INDEX "index_discussion_topics_unique_subtopic_per_context" ON "public"."discussion_topics" ("context_id", "context_type", "root_topic_id");
CREATE INDEX "index_discussion_topics_on_context_and_last_reply_at" ON "public"."discussion_topics" ("context_id", "last_reply_at");
CREATE INDEX "index_gin_trgm_discussion_topics_title" ON "public"."discussion_topics" USING gin (LOWER(title) public.gin_trgm_ops);
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."discussion_topics" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."discussion_topics" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."discussion_topic_insights" ("id" bigserial primary key, "discussion_topic_id" bigint NOT NULL CONSTRAINT "fk_rails_69806d415c" REFERENCES "public"."discussion_topics" ("id"), "user_id" bigint NOT NULL CONSTRAINT "fk_rails_f3bf5646a6" REFERENCES "public"."users" ("id"), "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_853250237a" REFERENCES "public"."accounts" ("id"), "workflow_state" character varying DEFAULT 'created' NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL);
CREATE INDEX "index_discussion_topic_insights_on_user_id" ON "public"."discussion_topic_insights" ("user_id");
CREATE UNIQUE INDEX "index_discussion_topic_insights_replica_identity" ON "public"."discussion_topic_insights" ("root_account_id", "id");
CREATE INDEX "index_discussion_topic_insights_latest" ON "public"."discussion_topic_insights" ("discussion_topic_id", "created_at" DESC);
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."discussion_topic_insights" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."discussion_topic_insights" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."discussion_topic_insight_entries" ("id" bigserial primary key, "discussion_topic_insight_id" bigint NOT NULL CONSTRAINT "fk_rails_4a593d40dc" REFERENCES "public"."discussion_topic_insights" ("id"), "discussion_topic_id" bigint NOT NULL CONSTRAINT "fk_rails_b91a125b1b" REFERENCES "public"."discussion_topics" ("id"), "discussion_entry_id" bigint NOT NULL CONSTRAINT "fk_rails_466a6ba20b" REFERENCES "public"."discussion_entries" ("id"), "discussion_entry_version_id" bigint NOT NULL CONSTRAINT "fk_rails_c215c13cdd" REFERENCES "public"."discussion_entry_versions" ("id"), "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_b5edc6d69a" REFERENCES "public"."accounts" ("id"), "locale" character varying(255) NOT NULL, "dynamic_content_hash" character varying(64) NOT NULL, "ai_evaluation" jsonb DEFAULT '{}' NOT NULL, "ai_evaluation_human_reviewer_id" bigint CONSTRAINT "fk_rails_ad16755b2b" REFERENCES "public"."users" ("id"), "ai_evaluation_human_feedback_liked" boolean DEFAULT FALSE NOT NULL, "ai_evaluation_human_feedback_disliked" boolean DEFAULT FALSE NOT NULL, "ai_evaluation_human_feedback_notes" character varying(1024) DEFAULT '' NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL);
CREATE INDEX "idx_on_discussion_topic_insight_id_d7375ce0ba" ON "public"."discussion_topic_insight_entries" ("discussion_topic_insight_id");
CREATE INDEX "index_discussion_topic_insight_entries_on_discussion_entry_id" ON "public"."discussion_topic_insight_entries" ("discussion_entry_id");
CREATE INDEX "idx_on_discussion_entry_version_id_7c6cf01a1b" ON "public"."discussion_topic_insight_entries" ("discussion_entry_version_id");
CREATE INDEX "idx_on_ai_evaluation_human_reviewer_id_51e74ff825" ON "public"."discussion_topic_insight_entries" ("ai_evaluation_human_reviewer_id");
CREATE UNIQUE INDEX "index_discussion_topic_insight_entries_replica_identity" ON "public"."discussion_topic_insight_entries" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_discussion_topic_insight_entries_lookup" ON "public"."discussion_topic_insight_entries" ("discussion_topic_id", "discussion_entry_id", "dynamic_content_hash");
CREATE INDEX "index_discussion_topic_insight_entries_latest" ON "public"."discussion_topic_insight_entries" ("discussion_topic_id", "locale", "discussion_entry_id", "created_at" DESC);
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."discussion_topic_insight_entries" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."discussion_topic_insight_entries" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."discussion_topic_materialized_views" ("discussion_topic_id" bigint NOT NULL CONSTRAINT "fk_rails_34dd2d679a" REFERENCES "public"."discussion_topics" ("id"), "json_structure" text, "participants_array" text, "entry_ids_array" text, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "generation_started_at" timestamp, PRIMARY KEY ("discussion_topic_id"));
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."discussion_topic_materialized_views" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."discussion_topic_materialized_views" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."discussion_topic_participants" ("id" bigserial primary key, "discussion_topic_id" bigint NOT NULL CONSTRAINT "fk_rails_fb902be971" REFERENCES "public"."discussion_topics" ("id"), "user_id" bigint NOT NULL CONSTRAINT "fk_rails_3b8c3c44d8" REFERENCES "public"."users" ("id"), "unread_entry_count" integer DEFAULT 0 NOT NULL, "workflow_state" character varying(255) NOT NULL, "subscribed" boolean, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_7ec1da0578" REFERENCES "public"."accounts" ("id"), "created_at" timestamp(6) DEFAULT now() NOT NULL, "updated_at" timestamp(6) DEFAULT now() NOT NULL, "sort_order" character varying DEFAULT 'inherit' NOT NULL, "expanded" boolean, "summary_enabled" boolean DEFAULT FALSE NOT NULL, "preferred_language" character varying, "show_pinned_entries" boolean DEFAULT TRUE NOT NULL, "has_unread_pinned_entry" boolean DEFAULT FALSE NOT NULL);
CREATE INDEX "index_discussion_topic_participants_on_user_id" ON "public"."discussion_topic_participants" ("user_id");
CREATE UNIQUE INDEX "index_discussion_topic_participants_replica_identity" ON "public"."discussion_topic_participants" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_topic_participant_on_topic_id_and_user_id" ON "public"."discussion_topic_participants" ("discussion_topic_id", "user_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."discussion_topic_participants" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."discussion_topic_participants" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."discussion_topic_section_visibilities" ("id" bigserial primary key, "discussion_topic_id" bigint NOT NULL CONSTRAINT "fk_rails_2456b918f5" REFERENCES "public"."discussion_topics" ("id"), "course_section_id" bigint NOT NULL CONSTRAINT "fk_rails_e0c6be759a" REFERENCES "public"."course_sections" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "workflow_state" character varying(255) NOT NULL);
CREATE INDEX "idx_discussion_topic_section_visibility_on_topic" ON "public"."discussion_topic_section_visibilities" ("discussion_topic_id");
CREATE INDEX "idx_discussion_topic_section_visibility_on_section" ON "public"."discussion_topic_section_visibilities" ("course_section_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."discussion_topic_section_visibilities" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."discussion_topic_section_visibilities" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."discussion_topic_summaries" ("id" bigserial primary key, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_5ee96fc8af" REFERENCES "public"."accounts" ("id"), "discussion_topic_id" bigint NOT NULL CONSTRAINT "fk_rails_b3ae1157cd" REFERENCES "public"."discussion_topics" ("id"), "llm_config_version" character varying(255) NOT NULL, "dynamic_content_hash" character varying(255) NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, "summary" text, "input_tokens" integer, "output_tokens" integer, "generation_time" float, "parent_id" bigint CONSTRAINT "fk_rails_f1aa07bb85" REFERENCES "public"."discussion_topic_summaries" ("id"), "locale" character varying, "user_id" bigint CONSTRAINT "fk_rails_53c5c3ad18" REFERENCES "public"."users" ("id"), "user_input" character varying(255));
CREATE UNIQUE INDEX "index_discussion_topic_summaries_replica_identity" ON "public"."discussion_topic_summaries" ("root_account_id", "id");
CREATE INDEX "index_summaries_on_topic_id" ON "public"."discussion_topic_summaries" ("discussion_topic_id");
CREATE INDEX "index_discussion_topic_summaries_on_parent_id" ON "public"."discussion_topic_summaries" ("parent_id");
CREATE INDEX "index_discussion_topic_summaries_on_user_id" ON "public"."discussion_topic_summaries" ("user_id");
CREATE INDEX "index_summaries_for_lookup" ON "public"."discussion_topic_summaries" ("discussion_topic_id", "llm_config_version", "dynamic_content_hash", "parent_id", "created_at" DESC);
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."discussion_topic_summaries" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."discussion_topic_summaries" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."discussion_topic_summary_feedback" ("id" bigserial primary key, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_02f469b5c4" REFERENCES "public"."accounts" ("id"), "discussion_topic_summary_id" bigint NOT NULL CONSTRAINT "fk_rails_955c7ec223" REFERENCES "public"."discussion_topic_summaries" ("id"), "user_id" bigint NOT NULL CONSTRAINT "fk_rails_1de1c7f202" REFERENCES "public"."users" ("id"), "liked" boolean DEFAULT FALSE NOT NULL, "disliked" boolean DEFAULT FALSE NOT NULL, "summary_disabled" boolean DEFAULT FALSE NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, CONSTRAINT chk_liked_disliked_disjunction CHECK (NOT (liked AND disliked)));
CREATE UNIQUE INDEX "index_discussion_topic_summary_feedback_replica_identity" ON "public"."discussion_topic_summary_feedback" ("root_account_id", "id");
CREATE INDEX "index_discussion_topic_summary_feedback_on_user_id" ON "public"."discussion_topic_summary_feedback" ("user_id");
CREATE UNIQUE INDEX "index_feedback_on_summary_id_and_user_id" ON "public"."discussion_topic_summary_feedback" ("discussion_topic_summary_id", "user_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."discussion_topic_summary_feedback" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."discussion_topic_summary_feedback" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."enrollment_dates_overrides" ("id" bigserial primary key, "enrollment_term_id" bigint, "enrollment_type" character varying(255), "context_id" bigint NOT NULL, "context_type" character varying(255), "start_at" timestamp, "end_at" timestamp, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "root_account_id" bigint CONSTRAINT "fk_rails_b6e1788535" REFERENCES "public"."accounts" ("id"), "stuck_sis_fields" text);
CREATE INDEX "index_enrollment_dates_overrides_on_enrollment_term_id" ON "public"."enrollment_dates_overrides" ("enrollment_term_id");
CREATE INDEX "index_enrollment_dates_overrides_on_root_account_id" ON "public"."enrollment_dates_overrides" ("root_account_id");
CREATE UNIQUE INDEX "index_enrollment_dates_overrides_replica_identity" ON "public"."enrollment_dates_overrides" ("context_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."enrollment_dates_overrides" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."enrollment_dates_overrides" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."enrollment_states" ("enrollment_id" bigint NOT NULL, "state" character varying(255), "state_is_current" boolean DEFAULT FALSE NOT NULL, "state_started_at" timestamp, "state_valid_until" timestamp, "restricted_access" boolean DEFAULT FALSE NOT NULL, "access_is_current" boolean DEFAULT FALSE NOT NULL, "lock_version" integer DEFAULT 0 NOT NULL, "updated_at" timestamp, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_343745d2d7" REFERENCES "public"."accounts" ("id"), PRIMARY KEY ("enrollment_id"));
CREATE INDEX "index_enrollment_states_on_state" ON "public"."enrollment_states" ("state");
CREATE INDEX "index_enrollment_states_on_state_valid_until" ON "public"."enrollment_states" ("state_valid_until");
CREATE UNIQUE INDEX "index_enrollment_states_replica_identity" ON "public"."enrollment_states" ("root_account_id", "enrollment_id");
CREATE INDEX "index_enrollment_states_on_currents" ON "public"."enrollment_states" ("state_is_current", "access_is_current");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."enrollment_states" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."enrollment_states" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."enrollment_terms" ("id" bigserial primary key, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_e182f18b93" REFERENCES "public"."accounts" ("id"), "name" character varying(255), "term_code" character varying(255), "sis_source_id" character varying(255), "sis_batch_id" bigint CONSTRAINT "fk_rails_cb0782c2d2" REFERENCES "public"."sis_batches" ("id"), "start_at" timestamp, "end_at" timestamp, "accepting_enrollments" boolean, "can_manually_enroll" boolean, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "workflow_state" character varying(255) DEFAULT 'active' NOT NULL, "stuck_sis_fields" text, "integration_id" character varying(255), "grading_period_group_id" bigint);
CREATE INDEX "index_enrollment_terms_on_sis_batch_id" ON "public"."enrollment_terms" ("sis_batch_id") WHERE sis_batch_id IS NOT NULL;
CREATE INDEX "index_enrollment_terms_on_grading_period_group_id" ON "public"."enrollment_terms" ("grading_period_group_id");
CREATE UNIQUE INDEX "index_enrollment_terms_replica_identity" ON "public"."enrollment_terms" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_enrollment_terms_on_sis_source_id_and_root_account_id" ON "public"."enrollment_terms" ("sis_source_id", "root_account_id") WHERE sis_source_id IS NOT NULL;
CREATE UNIQUE INDEX "index_terms_on_integration_id" ON "public"."enrollment_terms" ("integration_id", "root_account_id") WHERE integration_id IS NOT NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."enrollment_terms" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."enrollment_terms" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."enrollments" ("id" bigserial primary key, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_e860e0e46b" REFERENCES "public"."users" ("id"), "course_id" bigint NOT NULL CONSTRAINT "fk_rails_2e119501f4" REFERENCES "public"."courses" ("id"), "type" character varying(255) NOT NULL, "uuid" character varying(255), "workflow_state" character varying(255) NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "associated_user_id" bigint CONSTRAINT "fk_rails_6359366b63" REFERENCES "public"."users" ("id"), "sis_batch_id" bigint CONSTRAINT "fk_rails_56c4ec50d6" REFERENCES "public"."sis_batches" ("id"), "start_at" timestamp, "end_at" timestamp, "course_section_id" bigint NOT NULL CONSTRAINT "fk_rails_bbf3738e95" REFERENCES "public"."course_sections" ("id"), "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_df257dd853" REFERENCES "public"."accounts" ("id"), "completed_at" timestamp, "self_enrolled" boolean, "grade_publishing_status" character varying(255) DEFAULT 'unpublished', "last_publish_attempt_at" timestamp, "stuck_sis_fields" text, "grade_publishing_message" text, "limit_privileges_to_course_section" boolean DEFAULT FALSE NOT NULL, "last_activity_at" timestamp, "total_activity_time" integer, "role_id" bigint NOT NULL, "sis_pseudonym_id" bigint, "last_attended_at" timestamp, "temporary_enrollment_source_user_id" bigint CONSTRAINT "fk_rails_3508166a21" REFERENCES "public"."users" ("id"), "temporary_enrollment_pairing_id" bigint, "archived_at" timestamp(6));
CREATE INDEX "index_enrollments_on_user_id" ON "public"."enrollments" ("user_id");
CREATE INDEX "index_enrollments_on_course_when_active" ON "public"."enrollments" ("course_id") WHERE workflow_state = 'active';
CREATE INDEX "index_enrollments_on_uuid" ON "public"."enrollments" ("uuid");
CREATE INDEX "index_enrollments_on_workflow_state" ON "public"."enrollments" ("workflow_state");
CREATE INDEX "index_enrollments_on_associated_user_id" ON "public"."enrollments" ("associated_user_id") WHERE associated_user_id IS NOT NULL;
CREATE INDEX "index_enrollments_on_sis_batch_id" ON "public"."enrollments" ("sis_batch_id") WHERE sis_batch_id IS NOT NULL;
CREATE INDEX "index_enrollments_on_sis_pseudonym_id" ON "public"."enrollments" ("sis_pseudonym_id");
CREATE INDEX "index_enrollments_on_temporary_enrollment_pairing_id" ON "public"."enrollments" ("temporary_enrollment_pairing_id") WHERE temporary_enrollment_pairing_id IS NOT NULL;
CREATE UNIQUE INDEX "index_enrollments_replica_identity" ON "public"."enrollments" ("root_account_id", "id");
CREATE INDEX "index_enrollments_on_course_id_and_workflow_state" ON "public"."enrollments" ("course_id", "workflow_state");
CREATE INDEX "index_enrollments_on_root_account_id_and_course_id" ON "public"."enrollments" ("root_account_id", "course_id");
CREATE UNIQUE INDEX "index_enrollments_on_user_type_role_section_associated_user" ON "public"."enrollments" ("user_id", "type", "role_id", "course_section_id", "associated_user_id") WHERE associated_user_id IS NOT NULL;
CREATE UNIQUE INDEX "index_enrollments_on_user_type_role_section" ON "public"."enrollments" ("user_id", "type", "role_id", "course_section_id") WHERE associated_user_id IS NULL;
CREATE INDEX "index_enrollments_on_course_id_and_user_id" ON "public"."enrollments" ("course_id", "user_id");
CREATE INDEX "index_enrollments_on_role_id_and_user_id" ON "public"."enrollments" ("role_id", "user_id");
CREATE INDEX "index_enrollments_on_course_section_id_and_id" ON "public"."enrollments" ("course_section_id", "id");
CREATE INDEX "index_enrollments_on_course_id_and_id" ON "public"."enrollments" ("course_id", "id");
CREATE UNIQUE INDEX "index_enrollments_on_temp_enrollment_user_type_role_section" ON "public"."enrollments" ("temporary_enrollment_source_user_id", "user_id", "type", "role_id", "course_section_id") WHERE temporary_enrollment_source_user_id IS NOT NULL;
CREATE INDEX "index_on_user_id_and_course_section_id" ON "public"."enrollments" ("user_id", "course_section_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."enrollments" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."enrollments" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."eportfolios" ("id" bigserial primary key, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_4c2dbd440f" REFERENCES "public"."users" ("id"), "name" character varying(255), "public" boolean, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "uuid" character varying(255), "workflow_state" character varying(255) DEFAULT 'active' NOT NULL, "deleted_at" timestamp, "spam_status" character varying);
CREATE INDEX "index_eportfolios_on_user_id" ON "public"."eportfolios" ("user_id");
CREATE INDEX "index_eportfolios_on_spam_status" ON "public"."eportfolios" ("spam_status");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."eportfolios" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."eportfolios" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."eportfolio_categories" ("id" bigserial primary key, "eportfolio_id" bigint NOT NULL CONSTRAINT "fk_rails_ab14eddd76" REFERENCES "public"."eportfolios" ("id"), "name" character varying(255), "position" integer, "slug" character varying(255), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE INDEX "index_eportfolio_categories_on_eportfolio_id" ON "public"."eportfolio_categories" ("eportfolio_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."eportfolio_categories" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."eportfolio_categories" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."eportfolio_entries" ("id" bigserial primary key, "eportfolio_id" bigint NOT NULL CONSTRAINT "fk_rails_a3aa9184de" REFERENCES "public"."eportfolios" ("id"), "eportfolio_category_id" bigint NOT NULL CONSTRAINT "fk_rails_482dbada33" REFERENCES "public"."eportfolio_categories" ("id"), "position" integer, "name" character varying(255), "allow_comments" boolean, "show_comments" boolean, "slug" character varying(255), "content" text, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE INDEX "index_eportfolio_entries_on_eportfolio_id" ON "public"."eportfolio_entries" ("eportfolio_id");
CREATE INDEX "index_eportfolio_entries_on_eportfolio_category_id" ON "public"."eportfolio_entries" ("eportfolio_category_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."eportfolio_entries" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."eportfolio_entries" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."epub_exports" ("id" bigserial primary key, "content_export_id" bigint CONSTRAINT "fk_rails_7b64484d53" REFERENCES "public"."content_exports" ("id"), "course_id" bigint CONSTRAINT "fk_rails_8229c54d0d" REFERENCES "public"."courses" ("id"), "user_id" bigint CONSTRAINT "fk_rails_3c608dd796" REFERENCES "public"."users" ("id"), "workflow_state" character varying(255) DEFAULT 'created', "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "type" character varying(255));
CREATE INDEX "index_epub_exports_on_content_export_id" ON "public"."epub_exports" ("content_export_id");
CREATE INDEX "index_epub_exports_on_course_id" ON "public"."epub_exports" ("course_id");
CREATE INDEX "index_epub_exports_on_user_id" ON "public"."epub_exports" ("user_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."epub_exports" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."epub_exports" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."error_reports" ("id" bigserial primary key, "backtrace" text, "url" text, "message" text, "comments" text, "user_id" bigint, "created_at" timestamp, "updated_at" timestamp, "email" character varying(255), "during_tests" boolean DEFAULT FALSE, "user_agent" text, "request_method" character varying(255), "http_env" text, "subject" text, "request_context_id" character varying(255), "account_id" bigint, "zendesk_ticket_id" bigint, "data" text, "category" character varying(255));
CREATE INDEX "index_error_reports_on_user_id" ON "public"."error_reports" ("user_id") WHERE user_id IS NOT NULL;
CREATE INDEX "index_error_reports_on_category" ON "public"."error_reports" ("category");
CREATE INDEX "error_reports_created_at" ON "public"."error_reports" ("created_at");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."error_reports" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."error_reports" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."estimated_durations" ("id" bigserial primary key, "duration" interval, "discussion_topic_id" bigint CONSTRAINT "fk_rails_f069f61af9" REFERENCES "public"."discussion_topics" ("id"), "assignment_id" bigint CONSTRAINT "fk_rails_4e7311eded" REFERENCES "public"."assignments" ("id"), "attachment_id" bigint CONSTRAINT "fk_rails_c090b89048" REFERENCES "public"."attachments" ("id"), "quiz_id" bigint, "wiki_page_id" bigint, "content_tag_id" bigint CONSTRAINT "fk_rails_6f6926fdaf" REFERENCES "public"."content_tags" ("id"), "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_1592f07ac0" REFERENCES "public"."accounts" ("id"), "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, "external_tool_id" bigint CONSTRAINT "fk_rails_9aaf71a564" REFERENCES "public"."context_external_tools" ("id"), CONSTRAINT chk_require_context CHECK (((assignment_id IS NOT NULL)::int + (attachment_id IS NOT NULL)::int + (content_tag_id IS NOT NULL)::int + (discussion_topic_id IS NOT NULL)::int + (wiki_page_id IS NOT NULL)::int + (quiz_id IS NOT NULL)::int + (external_tool_id IS NOT NULL)::int) = 1));
CREATE UNIQUE INDEX "index_estimated_durations_on_discussion_topic_id" ON "public"."estimated_durations" ("discussion_topic_id") WHERE discussion_topic_id IS NOT NULL;
CREATE UNIQUE INDEX "index_estimated_durations_on_assignment_id" ON "public"."estimated_durations" ("assignment_id") WHERE assignment_id IS NOT NULL;
CREATE UNIQUE INDEX "index_estimated_durations_on_attachment_id" ON "public"."estimated_durations" ("attachment_id") WHERE attachment_id IS NOT NULL;
CREATE UNIQUE INDEX "index_estimated_durations_on_quiz_id" ON "public"."estimated_durations" ("quiz_id") WHERE quiz_id IS NOT NULL;
CREATE UNIQUE INDEX "index_estimated_durations_on_wiki_page_id" ON "public"."estimated_durations" ("wiki_page_id") WHERE wiki_page_id IS NOT NULL;
CREATE UNIQUE INDEX "index_estimated_durations_on_content_tag_id" ON "public"."estimated_durations" ("content_tag_id") WHERE content_tag_id IS NOT NULL;
CREATE UNIQUE INDEX "index_estimated_durations_on_external_tool_id" ON "public"."estimated_durations" ("external_tool_id") WHERE external_tool_id IS NOT NULL;
CREATE UNIQUE INDEX "index_estimated_durations_replica_identity" ON "public"."estimated_durations" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."estimated_durations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."estimated_durations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."event_stream_failures" ("id" bigserial primary key, "operation" character varying(255) NOT NULL, "event_stream" character varying(255) NOT NULL, "record_id" character varying(255) NOT NULL, "payload" text NOT NULL, "exception" text, "backtrace" text, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."event_stream_failures" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."event_stream_failures" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."external_feeds" ("id" bigserial primary key, "user_id" bigint CONSTRAINT "fk_rails_7727e39b38" REFERENCES "public"."users" ("id"), "context_id" bigint NOT NULL, "context_type" character varying(255) NOT NULL, "consecutive_failures" integer, "failures" integer, "refresh_at" timestamp, "title" character varying(255), "url" character varying(255) NOT NULL, "header_match" character varying(255), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "verbosity" character varying(255), "migration_id" character varying(255));
CREATE INDEX "index_external_feeds_on_user_id" ON "public"."external_feeds" ("user_id") WHERE user_id IS NOT NULL;
CREATE INDEX "index_external_feeds_on_context_id_and_context_type" ON "public"."external_feeds" ("context_id", "context_type");
CREATE UNIQUE INDEX "index_external_feeds_uniquely_1" ON "public"."external_feeds" ("context_id", "context_type", "url", "verbosity") WHERE header_match IS NULL;
CREATE UNIQUE INDEX "index_external_feeds_uniquely_2" ON "public"."external_feeds" ("context_id", "context_type", "url", "header_match", "verbosity") WHERE header_match IS NOT NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."external_feeds" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."external_feeds" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."external_feed_entries" ("id" bigserial primary key, "user_id" bigint CONSTRAINT "fk_rails_e0397e1d17" REFERENCES "public"."users" ("id"), "external_feed_id" bigint NOT NULL CONSTRAINT "fk_rails_c8030518e8" REFERENCES "public"."external_feeds" ("id"), "title" text, "message" text, "source_name" character varying(255), "source_url" text, "posted_at" timestamp, "workflow_state" character varying(255) NOT NULL, "url" text, "asset_id" bigint, "asset_type" character varying(255), "uuid" character varying(255), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE INDEX "index_external_feed_entries_on_user_id" ON "public"."external_feed_entries" ("user_id") WHERE user_id IS NOT NULL;
CREATE INDEX "index_external_feed_entries_on_external_feed_id" ON "public"."external_feed_entries" ("external_feed_id");
CREATE INDEX "index_external_feed_entries_on_url" ON "public"."external_feed_entries" ("url");
CREATE INDEX "index_external_feed_entries_on_uuid" ON "public"."external_feed_entries" ("uuid");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."external_feed_entries" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."external_feed_entries" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."external_integration_keys" ("id" bigserial primary key, "context_id" bigint NOT NULL, "context_type" character varying(255) NOT NULL, "key_value" character varying(255) NOT NULL, "key_type" character varying(255) NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE UNIQUE INDEX "index_external_integration_keys_unique" ON "public"."external_integration_keys" ("context_id", "context_type", "key_type");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."external_integration_keys" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."external_integration_keys" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."favorites" ("id" bigserial primary key, "user_id" bigint CONSTRAINT "fk_rails_d15744e438" REFERENCES "public"."users" ("id"), "context_id" bigint, "context_type" character varying(255), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "root_account_id" bigint NOT NULL);
CREATE UNIQUE INDEX "index_favorites_replica_identity" ON "public"."favorites" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_favorites_unique_user_object" ON "public"."favorites" ("user_id", "context_id", "context_type");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."favorites" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."favorites" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."feature_flags" ("id" bigserial primary key, "context_id" bigint NOT NULL, "context_type" character varying(255) NOT NULL, "feature" character varying(255) NOT NULL, "state" character varying(255) DEFAULT 'allowed' NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "root_account_ids" bigint[] DEFAULT '{}' NOT NULL, CONSTRAINT chk_context_type_enum CHECK (context_type IN ('Account', 'User', 'Course')));
CREATE UNIQUE INDEX "index_feature_flags_on_context_and_feature" ON "public"."feature_flags" ("context_id", "context_type", "feature");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."feature_flags" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."feature_flags" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."folders" ("id" bigserial primary key, "name" character varying(255), "full_name" text, "context_id" bigint NOT NULL, "context_type" character varying(255) NOT NULL, "parent_folder_id" bigint CONSTRAINT "fk_rails_9f43470a04" REFERENCES "public"."folders" ("id"), "workflow_state" character varying(255) NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "deleted_at" timestamp, "locked" boolean, "lock_at" timestamp, "unlock_at" timestamp, "cloned_item_id" bigint, "position" integer, "submission_context_code" character varying(255), "unique_type" character varying, "root_account_id" bigint NOT NULL);
CREATE INDEX "index_folders_on_parent_folder_id" ON "public"."folders" ("parent_folder_id");
CREATE INDEX "index_folders_on_cloned_item_id" ON "public"."folders" ("cloned_item_id");
CREATE UNIQUE INDEX "index_folders_replica_identity" ON "public"."folders" ("root_account_id", "id");
CREATE INDEX "index_folders_on_context_id_and_context_type" ON "public"."folders" ("context_id", "context_type");
CREATE UNIQUE INDEX "index_folders_on_context_id_and_context_type_for_root_folders" ON "public"."folders" ("context_id", "context_type") WHERE parent_folder_id IS NULL AND workflow_state<>'deleted';
CREATE UNIQUE INDEX "index_folders_on_submission_context_code_and_parent_folder_id" ON "public"."folders" ("submission_context_code", "parent_folder_id");
CREATE UNIQUE INDEX "index_folders_on_unique_type_and_context_id_and_context_type" ON "public"."folders" ("unique_type", "context_id", "context_type") WHERE unique_type IS NOT NULL AND workflow_state <> 'deleted';
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."folders" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."folders" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE FUNCTION "public"."folder_before_insert_verify_active_parent_folder__tr_fn" () RETURNS trigger AS $$
DECLARE
  parent_state text;
BEGIN
  SELECT workflow_state INTO parent_state FROM folders WHERE folders.id = NEW.parent_folder_id FOR SHARE;
  if parent_state = 'deleted' then
    RAISE EXCEPTION 'Cannot create sub-folders in deleted folders --> %', NEW.parent_folder_id;
  end if;
  RETURN NEW;
END;
$$ LANGUAGE plpgsql;
ALTER FUNCTION "public"."folder_before_insert_verify_active_parent_folder__tr_fn"()
              SET search_path TO public;
CREATE TRIGGER folder_before_insert_verify_active_parent_folder__tr BEFORE INSERT ON "public"."folders" FOR EACH ROW EXECUTE PROCEDURE "public"."folder_before_insert_verify_active_parent_folder__tr_fn"();
CREATE TABLE "public"."gradebook_csvs" ("id" bigserial primary key, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_b4531da5e9" REFERENCES "public"."users" ("id"), "attachment_id" bigint NOT NULL, "progress_id" bigint NOT NULL, "course_id" bigint NOT NULL CONSTRAINT "fk_rails_60f1713674" REFERENCES "public"."courses" ("id"));
CREATE INDEX "index_gradebook_csvs_on_progress_id" ON "public"."gradebook_csvs" ("progress_id");
CREATE INDEX "index_gradebook_csvs_on_course_id" ON "public"."gradebook_csvs" ("course_id");
CREATE INDEX "index_gradebook_csvs_on_user_id_and_course_id" ON "public"."gradebook_csvs" ("user_id", "course_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."gradebook_csvs" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."gradebook_csvs" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."gradebook_filters" ("id" bigserial primary key, "course_id" bigint NOT NULL CONSTRAINT "fk_rails_0a7dce7c80" REFERENCES "public"."courses" ("id"), "user_id" bigint NOT NULL CONSTRAINT "fk_rails_70149216e6" REFERENCES "public"."users" ("id"), "name" character varying(255) NOT NULL, "payload" jsonb DEFAULT '{}' NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL);
CREATE INDEX "index_gradebook_filters_on_user_id" ON "public"."gradebook_filters" ("user_id");
CREATE INDEX "index_gradebook_filters_on_course_id_and_user_id" ON "public"."gradebook_filters" ("course_id", "user_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."gradebook_filters" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."gradebook_filters" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."gradebook_uploads" ("id" bigserial primary key, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "course_id" bigint NOT NULL CONSTRAINT "fk_rails_d6c567f720" REFERENCES "public"."courses" ("id"), "user_id" bigint NOT NULL CONSTRAINT "fk_rails_e845504309" REFERENCES "public"."users" ("id"), "progress_id" bigint NOT NULL, "gradebook" text);
CREATE INDEX "index_gradebook_uploads_on_user_id" ON "public"."gradebook_uploads" ("user_id");
CREATE INDEX "index_gradebook_uploads_on_progress_id" ON "public"."gradebook_uploads" ("progress_id");
CREATE UNIQUE INDEX "index_gradebook_uploads_on_course_id_and_user_id" ON "public"."gradebook_uploads" ("course_id", "user_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."gradebook_uploads" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."gradebook_uploads" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."grading_period_groups" ("id" bigserial primary key, "course_id" bigint CONSTRAINT "fk_rails_b4ea3168bc" REFERENCES "public"."courses" ("id"), "account_id" bigint CONSTRAINT "fk_rails_712c487e43" REFERENCES "public"."accounts" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "workflow_state" character varying(255) DEFAULT 'active' NOT NULL, "title" character varying(255), "weighted" boolean, "display_totals_for_all_grading_periods" boolean DEFAULT FALSE NOT NULL, "root_account_id" bigint CONSTRAINT "fk_rails_74c3fa7800" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_grading_period_groups_on_course_id" ON "public"."grading_period_groups" ("course_id");
CREATE INDEX "index_grading_period_groups_on_account_id" ON "public"."grading_period_groups" ("account_id");
CREATE INDEX "index_grading_period_groups_on_workflow_state" ON "public"."grading_period_groups" ("workflow_state");
CREATE INDEX "index_grading_period_groups_on_root_account_id" ON "public"."grading_period_groups" ("root_account_id") WHERE root_account_id IS NOT NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."grading_period_groups" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."grading_period_groups" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."grading_periods" ("id" bigserial primary key, "weight" float, "start_date" timestamp NOT NULL, "end_date" timestamp NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "title" character varying(255), "workflow_state" character varying(255) DEFAULT 'active' NOT NULL, "grading_period_group_id" bigint NOT NULL CONSTRAINT "fk_rails_9cc118401a" REFERENCES "public"."grading_period_groups" ("id"), "close_date" timestamp, "root_account_id" bigint CONSTRAINT "fk_rails_a296a175eb" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_grading_periods_on_workflow_state" ON "public"."grading_periods" ("workflow_state");
CREATE INDEX "index_grading_periods_on_grading_period_group_id" ON "public"."grading_periods" ("grading_period_group_id");
CREATE INDEX "index_grading_periods_on_root_account_id" ON "public"."grading_periods" ("root_account_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."grading_periods" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."grading_periods" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."grading_standards" ("id" bigserial primary key, "title" character varying(255), "data" text, "context_id" bigint NOT NULL, "context_type" character varying(255) NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "user_id" bigint CONSTRAINT "fk_rails_38b90db7a8" REFERENCES "public"."users" ("id"), "usage_count" integer, "context_code" character varying(255), "workflow_state" character varying(255) NOT NULL, "migration_id" character varying(255), "version" integer, "root_account_id" bigint CONSTRAINT "fk_rails_a4e604bbd9" REFERENCES "public"."accounts" ("id"), "points_based" boolean DEFAULT FALSE NOT NULL, "scaling_factor" decimal(5,2) DEFAULT 1.0 NOT NULL);
CREATE INDEX "index_grading_standards_on_user_id" ON "public"."grading_standards" ("user_id") WHERE user_id IS NOT NULL;
CREATE INDEX "index_grading_standards_on_context_code" ON "public"."grading_standards" ("context_code");
CREATE INDEX "index_grading_standards_on_root_account_id" ON "public"."grading_standards" ("root_account_id");
CREATE INDEX "index_grading_standards_on_context_id_and_context_type" ON "public"."grading_standards" ("context_id", "context_type");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."grading_standards" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."grading_standards" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."group_categories" ("id" bigserial primary key, "context_id" bigint, "context_type" character varying(255), "name" character varying(255), "role" character varying(255), "deleted_at" timestamp, "self_signup" character varying(255), "group_limit" integer, "auto_leader" character varying(255), "created_at" timestamp, "updated_at" timestamp, "sis_source_id" character varying, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_0297915259" REFERENCES "public"."accounts" ("id"), "sis_batch_id" bigint CONSTRAINT "fk_rails_5c1dc542a5" REFERENCES "public"."sis_batches" ("id"), "non_collaborative" boolean DEFAULT FALSE NOT NULL, "self_signup_end_at" timestamp(6));
CREATE INDEX "index_group_categories_on_role" ON "public"."group_categories" ("role");
CREATE INDEX "index_group_categories_on_sis_batch_id" ON "public"."group_categories" ("sis_batch_id");
CREATE UNIQUE INDEX "index_group_categories_replica_identity" ON "public"."group_categories" ("root_account_id", "id");
CREATE INDEX "index_group_categories_on_context" ON "public"."group_categories" ("context_id", "context_type");
CREATE UNIQUE INDEX "index_group_categories_on_root_account_id_and_sis_source_id" ON "public"."group_categories" ("root_account_id", "sis_source_id") WHERE sis_source_id IS NOT NULL;
CREATE INDEX "index_group_categories_on_non_collaborative" ON "public"."group_categories" ("non_collaborative");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."group_categories" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."group_categories" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."groups" ("id" bigserial primary key, "name" character varying(255), "workflow_state" character varying(255) NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "context_id" bigint NOT NULL, "context_type" character varying(255) NOT NULL, "max_membership" integer, "is_public" boolean, "account_id" bigint NOT NULL CONSTRAINT "fk_rails_ed4ff9a299" REFERENCES "public"."accounts" ("id"), "wiki_id" bigint, "deleted_at" timestamp, "join_level" character varying(255), "default_view" character varying(255) DEFAULT 'feed', "migration_id" character varying(255), "storage_quota" bigint, "uuid" character varying(255) NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_7d60528287" REFERENCES "public"."accounts" ("id"), "sis_source_id" character varying(255), "sis_batch_id" bigint CONSTRAINT "fk_rails_61d69a1dcf" REFERENCES "public"."sis_batches" ("id"), "stuck_sis_fields" text, "group_category_id" bigint CONSTRAINT "fk_rails_d2e3c28a2f" REFERENCES "public"."group_categories" ("id"), "description" text, "avatar_attachment_id" bigint, "leader_id" bigint CONSTRAINT "fk_rails_3c368b24c7" REFERENCES "public"."users" ("id"), "lti_context_id" character varying(255), "non_collaborative" boolean DEFAULT FALSE NOT NULL);
CREATE INDEX "index_groups_on_account_id" ON "public"."groups" ("account_id");
CREATE INDEX "index_groups_on_wiki_id" ON "public"."groups" ("wiki_id") WHERE wiki_id IS NOT NULL;
CREATE UNIQUE INDEX "index_groups_on_uuid" ON "public"."groups" ("uuid");
CREATE INDEX "index_groups_on_sis_batch_id" ON "public"."groups" ("sis_batch_id") WHERE sis_batch_id IS NOT NULL;
CREATE INDEX "index_groups_on_group_category_id" ON "public"."groups" ("group_category_id");
CREATE INDEX "index_groups_on_leader_id" ON "public"."groups" ("leader_id") WHERE leader_id IS NOT NULL;
CREATE UNIQUE INDEX "index_groups_replica_identity" ON "public"."groups" ("root_account_id", "id");
CREATE INDEX "index_groups_on_context_id_and_context_type" ON "public"."groups" ("context_id", "context_type");
CREATE UNIQUE INDEX "index_groups_on_sis_source_id_and_root_account_id" ON "public"."groups" ("sis_source_id", "root_account_id") WHERE sis_source_id IS NOT NULL;
CREATE INDEX "index_groups_on_non_collaborative" ON "public"."groups" ("non_collaborative");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."groups" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."groups" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."group_memberships" ("id" bigserial primary key, "group_id" bigint NOT NULL CONSTRAINT "fk_rails_d05778f88b" REFERENCES "public"."groups" ("id"), "workflow_state" character varying(255) NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_14271168a1" REFERENCES "public"."users" ("id"), "uuid" character varying(255) NOT NULL, "sis_batch_id" bigint CONSTRAINT "fk_rails_1208c3cc2d" REFERENCES "public"."sis_batches" ("id"), "moderator" boolean, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_dddd8ff810" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_group_memberships_on_group_id" ON "public"."group_memberships" ("group_id");
CREATE INDEX "index_group_memberships_on_workflow_state" ON "public"."group_memberships" ("workflow_state");
CREATE INDEX "index_group_memberships_on_user_id" ON "public"."group_memberships" ("user_id");
CREATE UNIQUE INDEX "index_group_memberships_on_uuid" ON "public"."group_memberships" ("uuid");
CREATE INDEX "index_group_memberships_on_sis_batch_id" ON "public"."group_memberships" ("sis_batch_id") WHERE sis_batch_id IS NOT NULL;
CREATE UNIQUE INDEX "index_group_memberships_replica_identity" ON "public"."group_memberships" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_group_memberships_on_group_id_and_user_id" ON "public"."group_memberships" ("group_id", "user_id") WHERE workflow_state <> 'deleted';
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."group_memberships" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."group_memberships" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."group_and_membership_importers" ("id" bigserial primary key, "group_category_id" bigint CONSTRAINT "fk_rails_a56724128d" REFERENCES "public"."group_categories" ("id"), "attachment_id" bigint CONSTRAINT "fk_rails_6a813cdffb" REFERENCES "public"."attachments" ("id"), "workflow_state" character varying DEFAULT 'active' NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "course_id" bigint CONSTRAINT "fk_rails_fdad10ea8a" REFERENCES "public"."courses" ("id"));
CREATE INDEX "index_group_and_membership_importers_on_group_category_id" ON "public"."group_and_membership_importers" ("group_category_id");
CREATE INDEX "index_group_and_membership_importers_on_attachment_id" ON "public"."group_and_membership_importers" ("attachment_id") WHERE attachment_id IS NOT NULL;
CREATE INDEX "index_group_and_membership_importers_on_course_id" ON "public"."group_and_membership_importers" ("course_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."group_and_membership_importers" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."group_and_membership_importers" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."inbox_settings" ("id" bigserial primary key, "user_id" character varying NOT NULL, "use_signature" boolean DEFAULT FALSE NOT NULL, "signature" character varying(255), "use_out_of_office" boolean DEFAULT FALSE NOT NULL, "out_of_office_first_date" timestamp(6), "out_of_office_last_date" timestamp(6), "out_of_office_subject" character varying(255), "out_of_office_message" character varying(255), "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_babb40d1e3" REFERENCES "public"."accounts" ("id"), "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL);
CREATE INDEX "index_inbox_settings_on_user_id" ON "public"."inbox_settings" ("user_id");
CREATE UNIQUE INDEX "index_inbox_settings_replica_identity" ON "public"."inbox_settings" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."inbox_settings" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."inbox_settings" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."ignores" ("id" bigserial primary key, "asset_type" character varying(255) NOT NULL, "asset_id" bigint NOT NULL, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_9089e0c809" REFERENCES "public"."users" ("id"), "purpose" character varying(255) NOT NULL, "permanent" boolean DEFAULT FALSE NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE INDEX "index_ignores_on_user_id" ON "public"."ignores" ("user_id");
CREATE UNIQUE INDEX "index_ignores_on_asset_and_user_id_and_purpose" ON "public"."ignores" ("asset_id", "asset_type", "user_id", "purpose");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."ignores" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."ignores" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."late_policies" ("id" bigserial primary key, "course_id" bigint NOT NULL CONSTRAINT "fk_rails_eb4f0c93ce" REFERENCES "public"."courses" ("id"), "missing_submission_deduction_enabled" boolean DEFAULT FALSE NOT NULL, "missing_submission_deduction" decimal(5,2) DEFAULT 100.0 NOT NULL, "late_submission_deduction_enabled" boolean DEFAULT FALSE NOT NULL, "late_submission_deduction" decimal(5,2) DEFAULT 0.0 NOT NULL, "late_submission_interval" character varying(16) DEFAULT 'day' NOT NULL, "late_submission_minimum_percent_enabled" boolean DEFAULT FALSE NOT NULL, "late_submission_minimum_percent" decimal(5,2) DEFAULT 0.0 NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "root_account_id" bigint CONSTRAINT "fk_rails_09f671532d" REFERENCES "public"."accounts" ("id"));
CREATE UNIQUE INDEX "index_late_policies_on_course_id" ON "public"."late_policies" ("course_id");
CREATE INDEX "index_late_policies_on_root_account_id" ON "public"."late_policies" ("root_account_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."late_policies" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."late_policies" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."learning_outcomes" ("id" bigserial primary key, "context_id" bigint, "context_type" character varying(255), "short_description" character varying(255) NOT NULL, "context_code" character varying(255), "description" text, "data" text, "workflow_state" character varying(255) NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "migration_id" character varying(255), "vendor_guid" character varying(255), "low_grade" character varying(255), "high_grade" character varying(255), "display_name" character varying(255), "calculation_method" character varying(255), "calculation_int" smallint, "vendor_guid_2" character varying(255), "migration_id_2" character varying(255), "outcome_import_id" bigint, "root_account_ids" bigint[], "copied_from_outcome_id" bigint, "archived_at" timestamp(6) DEFAULT NULL);
CREATE INDEX "index_learning_outcomes_on_vendor_guid" ON "public"."learning_outcomes" ("vendor_guid");
CREATE INDEX "index_learning_outcomes_on_vendor_guid_2" ON "public"."learning_outcomes" ("vendor_guid_2");
CREATE INDEX "index_learning_outcomes_on_copied_from_outcome_id" ON "public"."learning_outcomes" ("copied_from_outcome_id") WHERE copied_from_outcome_id IS NOT NULL;
CREATE INDEX "index_learning_outcomes_on_context_id_and_context_type" ON "public"."learning_outcomes" ("context_id", "context_type");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."learning_outcomes" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."learning_outcomes" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."learning_outcome_groups" ("id" bigserial primary key, "context_id" bigint, "context_type" character varying(255), "title" character varying(255) NOT NULL, "learning_outcome_group_id" bigint CONSTRAINT "fk_rails_34f901d115" REFERENCES "public"."learning_outcome_groups" ("id"), "root_learning_outcome_group_id" bigint CONSTRAINT "fk_rails_2359cb17b0" REFERENCES "public"."learning_outcome_groups" ("id"), "workflow_state" character varying(255) NOT NULL, "description" text, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "migration_id" character varying(255), "vendor_guid" character varying(255), "low_grade" character varying(255), "high_grade" character varying(255), "vendor_guid_2" character varying(255), "migration_id_2" character varying(255), "outcome_import_id" bigint, "root_account_id" bigint CONSTRAINT "fk_rails_2630b3657a" REFERENCES "public"."accounts" ("id"), "source_outcome_group_id" bigint CONSTRAINT "fk_rails_ea5968ad1a" REFERENCES "public"."learning_outcome_groups" ("id"), "archived_at" timestamp(6) DEFAULT NULL);
CREATE INDEX "index_learning_outcome_groups_on_learning_outcome_group_id" ON "public"."learning_outcome_groups" ("learning_outcome_group_id") WHERE learning_outcome_group_id IS NOT NULL;
CREATE INDEX "index_learning_outcome_groups_on_root_learning_outcome_group_id" ON "public"."learning_outcome_groups" ("root_learning_outcome_group_id") WHERE root_learning_outcome_group_id IS NOT NULL;
CREATE INDEX "index_learning_outcome_groups_on_vendor_guid" ON "public"."learning_outcome_groups" ("vendor_guid");
CREATE INDEX "index_learning_outcome_groups_on_root_account_id" ON "public"."learning_outcome_groups" ("root_account_id");
CREATE INDEX "index_learning_outcome_groups_on_source_outcome_group_id" ON "public"."learning_outcome_groups" ("source_outcome_group_id") WHERE source_outcome_group_id IS NOT NULL;
CREATE INDEX "index_learning_outcome_groups_on_context_id_and_context_type" ON "public"."learning_outcome_groups" ("context_id", "context_type");
CREATE INDEX "index_learning_outcome_groups_on_context_and_vendor_guid" ON "public"."learning_outcome_groups" ("context_type", "context_id", "vendor_guid_2");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."learning_outcome_groups" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."learning_outcome_groups" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."learning_outcome_question_results" ("id" bigserial primary key, "learning_outcome_result_id" bigint, "learning_outcome_id" bigint, "associated_asset_id" bigint, "associated_asset_type" character varying(255), "score" float, "possible" float, "mastery" boolean, "percent" float, "attempt" integer, "title" text, "original_score" float, "original_possible" float, "original_mastery" boolean, "assessed_at" timestamp, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "submitted_at" timestamp, "root_account_id" bigint CONSTRAINT "fk_rails_3d9b550248" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_LOQR_on_learning_outcome_result_id" ON "public"."learning_outcome_question_results" ("learning_outcome_result_id");
CREATE INDEX "index_learning_outcome_question_results_on_root_account_id" ON "public"."learning_outcome_question_results" ("root_account_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."learning_outcome_question_results" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."learning_outcome_question_results" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."learning_outcome_results" ("id" bigserial primary key, "context_id" bigint, "context_type" character varying(255), "context_code" character varying(255), "association_id" bigint, "association_type" character varying(255), "content_tag_id" bigint CONSTRAINT "fk_rails_c7ade34f0a" REFERENCES "public"."content_tags" ("id"), "learning_outcome_id" bigint CONSTRAINT "fk_rails_a093f5ae6a" REFERENCES "public"."learning_outcomes" ("id"), "mastery" boolean, "user_id" bigint CONSTRAINT "fk_rails_453d9421c4" REFERENCES "public"."users" ("id"), "score" float, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "attempt" integer, "possible" float, "original_score" float, "original_possible" float, "original_mastery" boolean, "artifact_id" bigint, "artifact_type" character varying(255), "assessed_at" timestamp, "title" character varying(255), "percent" float, "associated_asset_id" bigint, "associated_asset_type" character varying(255), "submitted_at" timestamp, "hide_points" boolean DEFAULT FALSE NOT NULL, "hidden" boolean DEFAULT FALSE NOT NULL, "user_uuid" character varying(255), "root_account_id" bigint CONSTRAINT "fk_rails_10267bb129" REFERENCES "public"."accounts" ("id"), "workflow_state" character varying DEFAULT 'active' NOT NULL);
CREATE INDEX "index_learning_outcome_results_on_content_tag_id" ON "public"."learning_outcome_results" ("content_tag_id");
CREATE INDEX "index_learning_outcome_results_on_learning_outcome_id" ON "public"."learning_outcome_results" ("learning_outcome_id") WHERE learning_outcome_id IS NOT NULL;
CREATE INDEX "index_learning_outcome_results_on_root_account_id" ON "public"."learning_outcome_results" ("root_account_id");
CREATE UNIQUE INDEX "index_learning_outcome_results_association" ON "public"."learning_outcome_results" ("user_id", "content_tag_id", "association_id", "association_type", "associated_asset_id", "associated_asset_type");
CREATE INDEX "lor_artifact_id_idx" ON "public"."learning_outcome_results" ("artifact_id", "artifact_type");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."learning_outcome_results" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."learning_outcome_results" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."live_assessments_assessments" ("id" bigserial primary key, "key" character varying(255) NOT NULL, "title" character varying(255) NOT NULL, "context_id" bigint NOT NULL, "context_type" character varying(255) NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE UNIQUE INDEX "index_live_assessments" ON "public"."live_assessments_assessments" ("context_id", "context_type", "key");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."live_assessments_assessments" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."live_assessments_assessments" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."live_assessments_results" ("id" bigserial primary key, "user_id" bigint NOT NULL, "assessor_id" bigint NOT NULL CONSTRAINT "fk_rails_768405ee04" REFERENCES "public"."users" ("id"), "assessment_id" bigint NOT NULL CONSTRAINT "fk_rails_61dcfeb426" REFERENCES "public"."live_assessments_assessments" ("id"), "passed" boolean NOT NULL, "assessed_at" timestamp NOT NULL);
CREATE INDEX "index_live_assessments_results_on_user_id" ON "public"."live_assessments_results" ("user_id");
CREATE INDEX "index_live_assessments_results_on_assessor_id" ON "public"."live_assessments_results" ("assessor_id");
CREATE INDEX "index_live_assessments_results_on_assessment_id_and_user_id" ON "public"."live_assessments_results" ("assessment_id", "user_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."live_assessments_results" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."live_assessments_results" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."live_assessments_submissions" ("id" bigserial primary key, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_924ff0872d" REFERENCES "public"."users" ("id"), "assessment_id" bigint NOT NULL CONSTRAINT "fk_rails_e9f0498f2a" REFERENCES "public"."live_assessments_assessments" ("id"), "possible" float, "score" float, "assessed_at" timestamp, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE INDEX "index_live_assessments_submissions_on_user_id" ON "public"."live_assessments_submissions" ("user_id");
CREATE UNIQUE INDEX "index_live_assessments_submissions_on_assessment_id_and_user_id" ON "public"."live_assessments_submissions" ("assessment_id", "user_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."live_assessments_submissions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."live_assessments_submissions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."llm_responses" ("id" bigserial primary key, "associated_assignment_id" bigint NOT NULL CONSTRAINT "fk_rails_aa456ec6fd" REFERENCES "public"."assignments" ("id"), "user_id" bigint NOT NULL CONSTRAINT "fk_rails_6c1b8464ec" REFERENCES "public"."users" ("id"), "prompt_name" character varying(255) NOT NULL, "prompt_model_id" character varying(255) NOT NULL, "prompt_dynamic_content" jsonb, "raw_response" text NOT NULL, "input_tokens" integer NOT NULL, "output_tokens" integer NOT NULL, "response_time" float NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_662c250e6f" REFERENCES "public"."accounts" ("id"), "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL);
CREATE INDEX "index_llm_responses_on_associated_assignment_id" ON "public"."llm_responses" ("associated_assignment_id");
CREATE INDEX "index_llm_responses_on_user_id" ON "public"."llm_responses" ("user_id");
CREATE UNIQUE INDEX "index_llm_responses_replica_identity" ON "public"."llm_responses" ("root_account_id", "id");
CREATE INDEX "index_llm_responses_on_prompt_name_and_prompt_model_id" ON "public"."llm_responses" ("prompt_name", "prompt_model_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."llm_responses" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."llm_responses" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."lti_assets" ("id" bigserial primary key, "uuid" uuid NOT NULL, "attachment_id" bigint, "submission_id" bigint, "workflow_state" character varying(255) DEFAULT 'active' NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_c09e274821" REFERENCES "public"."accounts" ("id"), "sha256_checksum" character varying(64), "submission_attempt" integer, "discussion_entry_version_id" bigint CONSTRAINT "fk_rails_487f336576" REFERENCES "public"."discussion_entry_versions" ("id") ON DELETE SET NULL, CONSTRAINT chk_one_asset_locator_present CHECK (( (attachment_id IS NOT NULL)::int + (submission_attempt IS NOT NULL)::int + (discussion_entry_version_id IS NOT NULL)::int ) <= 1));
CREATE UNIQUE INDEX "index_lti_assets_on_uuid" ON "public"."lti_assets" ("uuid");
CREATE INDEX "index_lti_assets_on_attachment_id" ON "public"."lti_assets" ("attachment_id");
CREATE INDEX "index_lti_assets_on_submission_id" ON "public"."lti_assets" ("submission_id");
CREATE UNIQUE INDEX "index_lti_assets_unique_discussion_entry_version_id" ON "public"."lti_assets" ("discussion_entry_version_id") WHERE discussion_entry_version_id IS NOT NULL;
CREATE UNIQUE INDEX "index_lti_assets_replica_identity" ON "public"."lti_assets" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_lti_assets_unique_submission_id_and_attachment_id" ON "public"."lti_assets" ("submission_id", "attachment_id") WHERE submission_id IS NOT NULL and attachment_id IS NOT NULL;
CREATE UNIQUE INDEX "index_lti_assets_unique_submission_id_and_submission_attempt" ON "public"."lti_assets" ("submission_id", "submission_attempt") WHERE submission_id IS NOT NULL and submission_attempt IS NOT NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."lti_assets" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."lti_assets" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."lti_asset_processors" ("id" bigserial primary key, "url" character varying(4096), "title" character varying(255), "text" character varying(255), "custom" jsonb, "icon" jsonb, "window" jsonb, "iframe" jsonb, "report" jsonb, "assignment_id" bigint NOT NULL CONSTRAINT "fk_rails_60c588ad5a" REFERENCES "public"."assignments" ("id"), "context_external_tool_id" bigint NOT NULL CONSTRAINT "fk_rails_737af05c62" REFERENCES "public"."context_external_tools" ("id"), "workflow_state" character varying(255) NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_a6005ea7d9" REFERENCES "public"."accounts" ("id"), "migration_id" character varying(255));
CREATE INDEX "index_lti_asset_processors_on_assignment_id" ON "public"."lti_asset_processors" ("assignment_id");
CREATE INDEX "index_lti_asset_processors_on_context_external_tool_id" ON "public"."lti_asset_processors" ("context_external_tool_id");
CREATE UNIQUE INDEX "index_lti_asset_processors_replica_identity" ON "public"."lti_asset_processors" ("root_account_id", "id");
CREATE INDEX "index_lti_asset_processors_on_assignment_and_migration_id" ON "public"."lti_asset_processors" ("assignment_id", "migration_id") WHERE (migration_id IS NOT NULL);
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."lti_asset_processors" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."lti_asset_processors" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."lti_asset_processor_eula_acceptances" ("id" bigserial primary key, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_6bdc9ee5d0" REFERENCES "public"."users" ("id"), "accepted" boolean DEFAULT FALSE NOT NULL, "timestamp" timestamp NOT NULL, "context_external_tool_id" bigint NOT NULL CONSTRAINT "fk_rails_81729317fb" REFERENCES "public"."context_external_tools" ("id"), "workflow_state" character varying(255) DEFAULT 'active' NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_ad62a6fa49" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_lti_asset_processor_eula_acceptances_on_user_id" ON "public"."lti_asset_processor_eula_acceptances" ("user_id");
CREATE INDEX "idx_on_context_external_tool_id_236cb0425a" ON "public"."lti_asset_processor_eula_acceptances" ("context_external_tool_id");
CREATE UNIQUE INDEX "index_lti_asset_processor_eula_acceptances_replica_identity" ON "public"."lti_asset_processor_eula_acceptances" ("root_account_id", "id");
CREATE INDEX "idx_on_user_id_context_external_tool_id_bee0622bb7" ON "public"."lti_asset_processor_eula_acceptances" ("user_id", "context_external_tool_id") WHERE workflow_state = 'active';
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."lti_asset_processor_eula_acceptances" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."lti_asset_processor_eula_acceptances" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."lti_asset_reports" ("id" bigserial primary key, "report_type" character varying NOT NULL, "timestamp" timestamp NOT NULL, "title" character varying, "comment" character varying, "indication_color" character varying(255), "indication_alt" character varying(255), "processing_progress" character varying NOT NULL, "error_code" character varying, "priority" integer NOT NULL, "extensions" jsonb DEFAULT '{}' NOT NULL, "lti_asset_id" bigint NOT NULL CONSTRAINT "fk_rails_cae0659be4" REFERENCES "public"."lti_assets" ("id"), "lti_asset_processor_id" bigint NOT NULL CONSTRAINT "fk_rails_7e36e7dd39" REFERENCES "public"."lti_asset_processors" ("id"), "workflow_state" character varying(255) NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_f35e7e3925" REFERENCES "public"."accounts" ("id"), "result" character varying(255) DEFAULT NULL, "visible_to_owner" boolean DEFAULT FALSE NOT NULL);
CREATE INDEX "index_lti_asset_reports_on_lti_asset_id" ON "public"."lti_asset_reports" ("lti_asset_id");
CREATE INDEX "index_lti_asset_reports_on_lti_asset_processor_id" ON "public"."lti_asset_reports" ("lti_asset_processor_id");
CREATE UNIQUE INDEX "index_lti_asset_reports_replica_identity" ON "public"."lti_asset_reports" ("root_account_id", "id");
CREATE UNIQUE INDEX "idx_on_lti_asset_id_lti_asset_processor_id_report_t_a649bf83c5" ON "public"."lti_asset_reports" ("lti_asset_id", "lti_asset_processor_id", "report_type") WHERE workflow_state = 'active';
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."lti_asset_reports" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."lti_asset_reports" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."lti_context_controls" ("id" bigserial primary key, "available" boolean DEFAULT TRUE NOT NULL, "path" character varying(4096) NOT NULL, "deployment_id" bigint NOT NULL CONSTRAINT "fk_rails_ffe88d056f" REFERENCES "public"."context_external_tools" ("id"), "registration_id" bigint NOT NULL, "account_id" bigint CONSTRAINT "fk_rails_3a6ffd5a5c" REFERENCES "public"."accounts" ("id"), "course_id" bigint CONSTRAINT "fk_rails_31ae419386" REFERENCES "public"."courses" ("id"), "created_by_id" bigint CONSTRAINT "fk_rails_8ac8da3bb0" REFERENCES "public"."users" ("id"), "updated_by_id" bigint CONSTRAINT "fk_rails_c17d81d059" REFERENCES "public"."users" ("id"), "workflow_state" character varying(48) DEFAULT 'active' NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_b58189274b" REFERENCES "public"."accounts" ("id"), CONSTRAINT chk_require_context CHECK (((account_id IS NOT NULL)::int + (course_id IS NOT NULL)::int) = 1));
CREATE INDEX "index_lti_context_controls_on_path" ON "public"."lti_context_controls" ("path");
CREATE INDEX "index_lti_context_controls_on_deployment_id" ON "public"."lti_context_controls" ("deployment_id");
CREATE INDEX "index_lti_context_controls_on_registration_id" ON "public"."lti_context_controls" ("registration_id");
CREATE INDEX "index_lti_context_controls_on_account_id" ON "public"."lti_context_controls" ("account_id") WHERE account_id IS NOT NULL;
CREATE INDEX "index_lti_context_controls_on_course_id" ON "public"."lti_context_controls" ("course_id") WHERE course_id IS NOT NULL;
CREATE INDEX "index_lti_context_controls_on_created_by_id" ON "public"."lti_context_controls" ("created_by_id") WHERE created_by_id IS NOT NULL;
CREATE INDEX "index_lti_context_controls_on_updated_by_id" ON "public"."lti_context_controls" ("updated_by_id") WHERE updated_by_id IS NOT NULL;
CREATE UNIQUE INDEX "index_lti_context_controls_replica_identity" ON "public"."lti_context_controls" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_lti_context_controls_on_account_and_deployment" ON "public"."lti_context_controls" ("account_id", "deployment_id") WHERE account_id IS NOT NULL;
CREATE UNIQUE INDEX "index_lti_context_controls_on_course_and_deployment" ON "public"."lti_context_controls" ("course_id", "deployment_id") WHERE course_id IS NOT NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."lti_context_controls" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."lti_context_controls" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."lti_import_histories" ("id" bigserial primary key, "target_lti_id" character varying(255) NOT NULL, "source_lti_id" character varying(255) NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_ac59e13f68" REFERENCES "public"."accounts" ("id"));
CREATE UNIQUE INDEX "index_lti_import_histories_replica_identity" ON "public"."lti_import_histories" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_lti_import_histories_on_target_source" ON "public"."lti_import_histories" ("target_lti_id", "source_lti_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."lti_import_histories" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."lti_import_histories" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."lti_ims_registrations" ("id" bigserial primary key, "lti_tool_configuration" jsonb NOT NULL, "developer_key_id" bigint NOT NULL CONSTRAINT "fk_rails_cabc9c0468" REFERENCES "public"."developer_keys" ("id"), "redirect_uris" text[] DEFAULT '{}' NOT NULL, "initiate_login_uri" text NOT NULL, "client_name" character varying NOT NULL, "jwks_uri" text NOT NULL, "logo_uri" text, "contacts" character varying(255)[] DEFAULT '{}' NOT NULL, "client_uri" text, "policy_uri" text, "tos_uri" text, "scopes" text[] DEFAULT '{}' NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_0a76a6183d" REFERENCES "public"."accounts" ("id"), "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, "guid" character varying, "registration_overlay" jsonb DEFAULT '{}', "lti_registration_id" bigint, "workflow_state" character varying(255) DEFAULT 'active', "unified_tool_id" character varying(255), "registration_url" character varying(4096));
CREATE INDEX "index_lti_ims_registrations_on_developer_key_id" ON "public"."lti_ims_registrations" ("developer_key_id");
CREATE INDEX "index_lti_ims_registrations_on_lti_registration_id" ON "public"."lti_ims_registrations" ("lti_registration_id") WHERE lti_registration_id IS NOT NULL;
CREATE UNIQUE INDEX "index_lti_ims_registrations_replica_identity" ON "public"."lti_ims_registrations" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."lti_ims_registrations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."lti_ims_registrations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."lti_line_items" ("id" bigserial primary key, "score_maximum" float NOT NULL, "label" character varying NOT NULL, "resource_id" character varying, "tag" character varying, "lti_resource_link_id" bigint, "assignment_id" bigint NOT NULL CONSTRAINT "fk_rails_5389b967c4" REFERENCES "public"."assignments" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "client_id" bigint NOT NULL, "workflow_state" character varying DEFAULT 'active' NOT NULL, "extensions" jsonb DEFAULT '{}', "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_2983f6e038" REFERENCES "public"."accounts" ("id"), "coupled" boolean DEFAULT TRUE NOT NULL, "end_date_time" timestamp, "start_date_time" timestamp(6));
CREATE INDEX "index_lti_line_items_on_resource_id" ON "public"."lti_line_items" ("resource_id");
CREATE INDEX "index_lti_line_items_on_tag" ON "public"."lti_line_items" ("tag");
CREATE INDEX "index_lti_line_items_on_lti_resource_link_id" ON "public"."lti_line_items" ("lti_resource_link_id");
CREATE INDEX "index_lti_line_items_on_assignment_id" ON "public"."lti_line_items" ("assignment_id");
CREATE INDEX "index_lti_line_items_on_client_id" ON "public"."lti_line_items" ("client_id");
CREATE INDEX "index_lti_line_items_on_workflow_state" ON "public"."lti_line_items" ("workflow_state");
CREATE UNIQUE INDEX "index_lti_line_items_replica_identity" ON "public"."lti_line_items" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."lti_line_items" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."lti_line_items" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."lti_links" ("id" bigserial primary key, "resource_link_id" character varying NOT NULL, "vendor_code" character varying NOT NULL, "product_code" character varying NOT NULL, "resource_type_code" character varying NOT NULL, "linkable_id" bigint, "linkable_type" character varying, "custom_parameters" text, "resource_url" text, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE UNIQUE INDEX "index_lti_links_on_resource_link_id" ON "public"."lti_links" ("resource_link_id");
CREATE INDEX "index_lti_links_on_linkable_id_and_linkable_type" ON "public"."lti_links" ("linkable_id", "linkable_type");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."lti_links" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."lti_links" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."lti_message_handlers" ("id" bigserial primary key, "message_type" character varying(255) NOT NULL, "launch_path" character varying(255) NOT NULL, "capabilities" text, "parameters" text, "resource_handler_id" bigint NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "tool_proxy_id" bigint);
CREATE INDEX "index_lti_message_handlers_on_tool_proxy_id" ON "public"."lti_message_handlers" ("tool_proxy_id");
CREATE UNIQUE INDEX "index_lti_message_handlers_on_resource_handler_and_type" ON "public"."lti_message_handlers" ("resource_handler_id", "message_type");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."lti_message_handlers" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."lti_message_handlers" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."lti_notice_handlers" ("id" bigserial primary key, "account_id" bigint NOT NULL CONSTRAINT "fk_rails_cab12f9215" REFERENCES "public"."accounts" ("id"), "notice_type" character varying(255) NOT NULL, "url" character varying(4096) NOT NULL, "workflow_state" character varying(255) DEFAULT 'active' NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_2c0adcf075" REFERENCES "public"."accounts" ("id"), "context_external_tool_id" bigint NOT NULL CONSTRAINT "fk_rails_21faa4ecc2" REFERENCES "public"."context_external_tools" ("id"), "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, "max_batch_size" integer);
CREATE INDEX "index_lti_notice_handlers_on_context_external_tool_id" ON "public"."lti_notice_handlers" ("context_external_tool_id");
CREATE UNIQUE INDEX "index_lti_notice_handlers_replica_identity" ON "public"."lti_notice_handlers" ("root_account_id", "id");
CREATE INDEX "idx_on_account_id_context_external_tool_id_6c0590594f" ON "public"."lti_notice_handlers" ("account_id", "context_external_tool_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."lti_notice_handlers" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."lti_notice_handlers" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."lti_overlays" ("id" bigserial primary key, "registration_id" bigint NOT NULL, "account_id" bigint NOT NULL CONSTRAINT "fk_rails_02f98b924f" REFERENCES "public"."accounts" ("id"), "updated_by_id" bigint CONSTRAINT "fk_rails_91ca953a19" REFERENCES "public"."users" ("id"), "workflow_state" character varying(255) DEFAULT 'active' NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_fecae78c31" REFERENCES "public"."accounts" ("id"), "data" jsonb DEFAULT '{}' NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL);
CREATE INDEX "index_lti_overlays_on_registration_id" ON "public"."lti_overlays" ("registration_id");
CREATE INDEX "index_lti_overlays_on_updated_by_id" ON "public"."lti_overlays" ("updated_by_id");
CREATE UNIQUE INDEX "index_lti_overlays_replica_identity" ON "public"."lti_overlays" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_lti_overlays_on_account_id_and_registration_id" ON "public"."lti_overlays" ("account_id", "registration_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."lti_overlays" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."lti_overlays" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."lti_overlay_versions" ("id" bigserial primary key, "account_id" bigint NOT NULL CONSTRAINT "fk_rails_8cab195f5b" REFERENCES "public"."accounts" ("id"), "lti_overlay_id" bigint NOT NULL CONSTRAINT "fk_rails_78f8568317" REFERENCES "public"."lti_overlays" ("id"), "created_by_id" bigint CONSTRAINT "fk_rails_4cc3a9cb5f" REFERENCES "public"."users" ("id"), "diff" jsonb NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_6e211bc7a2" REFERENCES "public"."accounts" ("id"), "caused_by_reset" boolean DEFAULT FALSE NOT NULL);
CREATE INDEX "index_lti_overlay_versions_on_account_id" ON "public"."lti_overlay_versions" ("account_id");
CREATE INDEX "index_lti_overlay_versions_on_lti_overlay_id" ON "public"."lti_overlay_versions" ("lti_overlay_id");
CREATE INDEX "index_lti_overlay_versions_on_created_by_id" ON "public"."lti_overlay_versions" ("created_by_id");
CREATE UNIQUE INDEX "index_lti_overlay_versions_replica_identity" ON "public"."lti_overlay_versions" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."lti_overlay_versions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."lti_overlay_versions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."lti_product_families" ("id" bigserial primary key, "vendor_code" character varying(255) NOT NULL, "product_code" character varying(255) NOT NULL, "vendor_name" character varying(255) NOT NULL, "vendor_description" text, "website" character varying(255), "vendor_email" character varying(255), "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_e64cbae7bd" REFERENCES "public"."accounts" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "developer_key_id" bigint);
CREATE INDEX "index_lti_product_families_on_root_account_id" ON "public"."lti_product_families" ("root_account_id");
CREATE UNIQUE INDEX "product_family_uniqueness" ON "public"."lti_product_families" ("product_code", "vendor_code", "root_account_id", "developer_key_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."lti_product_families" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."lti_product_families" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE IF NOT EXISTS "public"."lti_registrations" ("id" bigserial primary key, "internal_service" boolean DEFAULT FALSE NOT NULL, "account_id" bigint NOT NULL CONSTRAINT "fk_rails_c03fa4ac47" REFERENCES "public"."accounts" ("id"), "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_c2f1419942" REFERENCES "public"."accounts" ("id"), "created_by_id" bigint CONSTRAINT "fk_rails_e80e3edd2f" REFERENCES "public"."users" ("id"), "updated_by_id" bigint CONSTRAINT "fk_rails_a004d15639" REFERENCES "public"."users" ("id"), "name" character varying(255) NOT NULL, "admin_nickname" character varying(255), "vendor" character varying(255), "workflow_state" character varying(255) DEFAULT 'active' NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, "description" character varying(2048) DEFAULT NULL, "template_registration_id" bigint);
CREATE INDEX IF NOT EXISTS "index_lti_registrations_on_account_id" ON "public"."lti_registrations" ("account_id");
CREATE INDEX IF NOT EXISTS "index_lti_registrations_on_created_by_id" ON "public"."lti_registrations" ("created_by_id");
CREATE INDEX IF NOT EXISTS "index_lti_registrations_on_updated_by_id" ON "public"."lti_registrations" ("updated_by_id");
CREATE INDEX IF NOT EXISTS "index_lti_registrations_on_name" ON "public"."lti_registrations" ("name");
CREATE INDEX IF NOT EXISTS "index_lti_registrations_on_template_registration_id" ON "public"."lti_registrations" ("template_registration_id") WHERE template_registration_id IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS "index_lti_registrations_replica_identity" ON "public"."lti_registrations" ("root_account_id", "id");
CREATE OR REPLACE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."lti_registrations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE OR REPLACE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."lti_registrations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."lti_registration_account_bindings" ("id" bigserial primary key, "registration_id" bigint NOT NULL, "account_id" bigint NOT NULL CONSTRAINT "fk_rails_5da86d27e7" REFERENCES "public"."accounts" ("id"), "created_by_id" bigint CONSTRAINT "fk_rails_04769c1694" REFERENCES "public"."users" ("id"), "updated_by_id" bigint CONSTRAINT "fk_rails_33913e36c8" REFERENCES "public"."users" ("id"), "workflow_state" character varying DEFAULT 'off' NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_168d2288c8" REFERENCES "public"."accounts" ("id"), "developer_key_account_binding_id" bigint CONSTRAINT "fk_rails_b319875671" REFERENCES "public"."developer_key_account_bindings" ("id"), "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL);
CREATE INDEX "index_lti_registration_account_bindings_on_registration_id" ON "public"."lti_registration_account_bindings" ("registration_id");
CREATE INDEX "index_lti_registration_account_bindings_on_account_id" ON "public"."lti_registration_account_bindings" ("account_id");
CREATE INDEX "index_lti_registration_account_bindings_on_created_by_id" ON "public"."lti_registration_account_bindings" ("created_by_id");
CREATE INDEX "index_lti_registration_account_bindings_on_updated_by_id" ON "public"."lti_registration_account_bindings" ("updated_by_id");
CREATE INDEX "index_lrab_on_developer_key_account_binding_id" ON "public"."lti_registration_account_bindings" ("developer_key_account_binding_id");
CREATE UNIQUE INDEX "index_lti_registration_account_bindings_replica_identity" ON "public"."lti_registration_account_bindings" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_lti_reg_bindings_on_account_id_and_registration_id" ON "public"."lti_registration_account_bindings" ("account_id", "registration_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."lti_registration_account_bindings" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."lti_registration_account_bindings" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."lti_registration_history_entries" ("id" bigserial primary key, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_ed1cfbbebc" REFERENCES "public"."accounts" ("id"), "lti_registration_id" bigint NOT NULL, "created_by_id" bigint CONSTRAINT "fk_rails_78d705c9ca" REFERENCES "public"."users" ("id"), "diff" jsonb NOT NULL, "update_type" text NOT NULL, "comment" text, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, "old_configuration" jsonb, "new_configuration" jsonb, "old_context_controls" jsonb, "new_context_controls" jsonb);
CREATE INDEX "index_lti_registration_history_entries_on_lti_registration_id" ON "public"."lti_registration_history_entries" ("lti_registration_id");
CREATE INDEX "index_lti_registration_history_entries_on_created_by_id" ON "public"."lti_registration_history_entries" ("created_by_id");
CREATE UNIQUE INDEX "index_lti_registration_history_entries_replica_identity" ON "public"."lti_registration_history_entries" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."lti_registration_history_entries" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."lti_registration_history_entries" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."lti_registration_update_requests" ("id" bigserial primary key, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_e014a24544" REFERENCES "public"."accounts" ("id"), "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, "uuid" uuid, "lti_registration_id" bigint NOT NULL, "lti_ims_registration" jsonb, "canvas_lti_configuration" jsonb, "created_by_id" bigint CONSTRAINT "fk_rails_c9de54d4fe" REFERENCES "public"."users" ("id"), "updated_by_id" bigint CONSTRAINT "fk_rails_bbb76f9ecb" REFERENCES "public"."users" ("id"), "accepted_at" date, "rejected_at" date, "reinstall" boolean DEFAULT FALSE NOT NULL, "tool_initiated" boolean DEFAULT FALSE NOT NULL, "comment" character varying(500), CONSTRAINT registration_config_mutually_exclusive CHECK ((lti_ims_registration IS NOT NULL AND canvas_lti_configuration IS NULL) OR (lti_ims_registration IS NULL AND canvas_lti_configuration IS NOT NULL)));
CREATE INDEX "index_lti_registration_update_requests_on_lti_registration_id" ON "public"."lti_registration_update_requests" ("lti_registration_id");
CREATE INDEX "index_lti_registration_update_requests_on_created_by_id" ON "public"."lti_registration_update_requests" ("created_by_id");
CREATE INDEX "index_lti_registration_update_requests_on_updated_by_id" ON "public"."lti_registration_update_requests" ("updated_by_id");
CREATE UNIQUE INDEX "index_lti_registration_update_requests_replica_identity" ON "public"."lti_registration_update_requests" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."lti_registration_update_requests" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."lti_registration_update_requests" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."lti_resource_handlers" ("id" bigserial primary key, "resource_type_code" character varying(255) NOT NULL, "placements" character varying(255), "name" character varying(255) NOT NULL, "description" text, "icon_info" text, "tool_proxy_id" bigint NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE UNIQUE INDEX "index_lti_resource_handlers_on_tool_proxy_and_type_code" ON "public"."lti_resource_handlers" ("tool_proxy_id", "resource_type_code");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."lti_resource_handlers" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."lti_resource_handlers" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."lti_resource_links" ("id" bigserial primary key, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "context_external_tool_id" bigint NOT NULL CONSTRAINT "fk_rails_3107ae7bc7" REFERENCES "public"."context_external_tools" ("id"), "workflow_state" character varying DEFAULT 'active' NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_7c8c6fa928" REFERENCES "public"."accounts" ("id"), "context_id" bigint NOT NULL, "context_type" character varying(255) NOT NULL, "custom" jsonb, "lookup_uuid" uuid NOT NULL, "resource_link_uuid" uuid NOT NULL, "url" character varying, "lti_1_1_id" character varying, "title" character varying);
CREATE INDEX "index_lti_resource_links_on_context_external_tool_id" ON "public"."lti_resource_links" ("context_external_tool_id");
CREATE INDEX "index_lti_resource_links_on_workflow_state" ON "public"."lti_resource_links" ("workflow_state");
CREATE UNIQUE INDEX "index_lti_resource_links_on_resource_link_uuid" ON "public"."lti_resource_links" ("resource_link_uuid");
CREATE UNIQUE INDEX "index_lti_resource_links_replica_identity" ON "public"."lti_resource_links" ("root_account_id", "id");
CREATE INDEX "index_lti_resource_links_by_context_id_context_type" ON "public"."lti_resource_links" ("context_id", "context_type");
CREATE UNIQUE INDEX "index_lti_resource_links_unique_lookup_uuid_on_context" ON "public"."lti_resource_links" ("lookup_uuid", "context_id", "context_type");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."lti_resource_links" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."lti_resource_links" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."lti_resource_placements" ("id" bigserial primary key, "placement" character varying(255) NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "message_handler_id" bigint CONSTRAINT "fk_rails_fc443660f6" REFERENCES "public"."lti_message_handlers" ("id"));
CREATE INDEX "index_lti_resource_placements_on_message_handler_id" ON "public"."lti_resource_placements" ("message_handler_id") WHERE message_handler_id IS NOT NULL;
CREATE UNIQUE INDEX "index_resource_placements_on_placement_and_message_handler" ON "public"."lti_resource_placements" ("placement", "message_handler_id") WHERE message_handler_id IS NOT NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."lti_resource_placements" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."lti_resource_placements" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."lti_results" ("id" bigserial primary key, "result_score" float, "result_maximum" float, "comment" text, "activity_progress" character varying, "grading_progress" character varying, "lti_line_item_id" bigint NOT NULL CONSTRAINT "fk_rails_d80f7ad5f3" REFERENCES "public"."lti_line_items" ("id"), "submission_id" bigint, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_222c701887" REFERENCES "public"."users" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "workflow_state" character varying DEFAULT 'active' NOT NULL, "extensions" jsonb DEFAULT '{}', "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_dd0f128d6f" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_lti_results_on_lti_line_item_id" ON "public"."lti_results" ("lti_line_item_id");
CREATE INDEX "index_lti_results_on_submission_id" ON "public"."lti_results" ("submission_id");
CREATE INDEX "index_lti_results_on_user_id" ON "public"."lti_results" ("user_id");
CREATE INDEX "index_lti_results_on_workflow_state" ON "public"."lti_results" ("workflow_state");
CREATE UNIQUE INDEX "index_lti_results_replica_identity" ON "public"."lti_results" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_lti_results_on_lti_line_item_id_and_user_id" ON "public"."lti_results" ("lti_line_item_id", "user_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."lti_results" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."lti_results" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."lti_tool_configurations" ("id" bigserial primary key, "developer_key_id" bigint NOT NULL CONSTRAINT "fk_rails_e1026baa2d" REFERENCES "public"."developer_keys" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "disabled_placements" character varying[] DEFAULT '{}', "privacy_level" character varying, "unified_tool_id" character varying(255), "lti_registration_id" bigint CONSTRAINT "fk_rails_c7c498520f" REFERENCES "public"."lti_registrations" ("id"), "title" character varying(255), "description" character varying(4000), "target_link_uri" character varying(4000), "domain" character varying(4000), "tool_id" character varying(255), "public_jwk_url" character varying(4000), "oidc_initiation_url" character varying(4000), "oidc_initiation_urls" jsonb DEFAULT '{}' NOT NULL, "custom_fields" jsonb DEFAULT '{}' NOT NULL, "launch_settings" jsonb DEFAULT '{}' NOT NULL, "placements" jsonb DEFAULT '[]' NOT NULL, "public_jwk" jsonb, "scopes" text[] DEFAULT '{}' NOT NULL, "redirect_uris" text[] DEFAULT '{}' NOT NULL);
CREATE UNIQUE INDEX "index_lti_tool_configurations_on_developer_key_id" ON "public"."lti_tool_configurations" ("developer_key_id");
CREATE INDEX "index_lti_tool_configurations_on_lti_registration_id" ON "public"."lti_tool_configurations" ("lti_registration_id") WHERE lti_registration_id IS NOT NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."lti_tool_configurations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."lti_tool_configurations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."lti_tool_consumer_profiles" ("id" bigserial primary key, "services" text, "capabilities" text, "uuid" character varying NOT NULL, "developer_key_id" bigint NOT NULL CONSTRAINT "fk_rails_acb13d57c3" REFERENCES "public"."developer_keys" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE UNIQUE INDEX "index_lti_tool_consumer_profiles_on_uuid" ON "public"."lti_tool_consumer_profiles" ("uuid");
CREATE UNIQUE INDEX "index_lti_tool_consumer_profiles_on_developer_key_id" ON "public"."lti_tool_consumer_profiles" ("developer_key_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."lti_tool_consumer_profiles" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."lti_tool_consumer_profiles" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."lti_tool_proxies" ("id" bigserial primary key, "shared_secret" text NOT NULL, "guid" character varying(255) NOT NULL, "product_version" character varying(255) NOT NULL, "lti_version" character varying(255) NOT NULL, "product_family_id" bigint NOT NULL CONSTRAINT "fk_rails_57f8b9857d" REFERENCES "public"."lti_product_families" ("id"), "context_id" bigint NOT NULL, "workflow_state" character varying(255) NOT NULL, "raw_data" text NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "context_type" character varying(255) DEFAULT 'Account' NOT NULL, "name" character varying(255), "description" text, "update_payload" text, "registration_url" text, "subscription_id" character varying, "migrated_to_context_external_tool_id" bigint CONSTRAINT "fk_rails_0d6bffc09b" REFERENCES "public"."context_external_tools" ("id") ON DELETE SET NULL);
CREATE INDEX "index_lti_tool_proxies_on_guid" ON "public"."lti_tool_proxies" ("guid");
CREATE INDEX "index_lti_tool_proxies_on_product_family_id" ON "public"."lti_tool_proxies" ("product_family_id");
CREATE INDEX "index_lti_tool_proxies_on_migrated_to_context_external_tool_id" ON "public"."lti_tool_proxies" ("migrated_to_context_external_tool_id") WHERE migrated_to_context_external_tool_id IS NOT NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."lti_tool_proxies" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."lti_tool_proxies" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."lti_tool_proxy_bindings" ("id" bigserial primary key, "context_id" bigint NOT NULL, "context_type" character varying(255) NOT NULL, "tool_proxy_id" bigint NOT NULL CONSTRAINT "fk_rails_9b5d93b5c3" REFERENCES "public"."lti_tool_proxies" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "enabled" boolean DEFAULT TRUE NOT NULL);
CREATE INDEX "index_lti_tool_proxy_bindings_on_tool_proxy_id" ON "public"."lti_tool_proxy_bindings" ("tool_proxy_id");
CREATE UNIQUE INDEX "index_lti_tool_proxy_bindings_on_context_and_tool_proxy" ON "public"."lti_tool_proxy_bindings" ("context_id", "context_type", "tool_proxy_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."lti_tool_proxy_bindings" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."lti_tool_proxy_bindings" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."lti_tool_settings" ("id" bigserial primary key, "tool_proxy_id" bigint, "context_id" bigint, "context_type" character varying(255), "resource_link_id" text, "custom" text, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "product_code" character varying, "vendor_code" character varying, "resource_type_code" character varying, "custom_parameters" text, "resource_url" text);
CREATE UNIQUE INDEX "index_lti_tool_settings_on_link_context_and_tool_proxy" ON "public"."lti_tool_settings" ("resource_link_id", "context_type", "context_id", "tool_proxy_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."lti_tool_settings" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."lti_tool_settings" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."master_courses_child_content_tags" ("id" bigserial primary key, "child_subscription_id" bigint NOT NULL, "content_type" character varying(255) NOT NULL, "content_id" bigint NOT NULL, "downstream_changes" text, "migration_id" character varying, "root_account_id" bigint CONSTRAINT "fk_rails_f756e6025d" REFERENCES "public"."accounts" ("id"), "created_at" timestamp(6) DEFAULT now() NOT NULL, "updated_at" timestamp(6) DEFAULT now() NOT NULL);
CREATE INDEX "index_child_content_tags_on_subscription" ON "public"."master_courses_child_content_tags" ("child_subscription_id");
CREATE UNIQUE INDEX "index_child_content_tags_on_content" ON "public"."master_courses_child_content_tags" ("content_type", "content_id");
CREATE INDEX "index_child_content_tags_on_migration_id" ON "public"."master_courses_child_content_tags" ("migration_id");
CREATE INDEX "index_master_courses_child_content_tags_on_root_account_id" ON "public"."master_courses_child_content_tags" ("root_account_id");
CREATE INDEX "index_mc_child_content_tags_on_sub_and_migration_id_pattern_ops" ON "public"."master_courses_child_content_tags" ("child_subscription_id", "migration_id" text_pattern_ops);
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."master_courses_child_content_tags" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."master_courses_child_content_tags" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."master_courses_child_subscriptions" ("id" bigserial primary key, "master_template_id" bigint NOT NULL, "child_course_id" bigint NOT NULL CONSTRAINT "fk_rails_95aad9cf8d" REFERENCES "public"."courses" ("id"), "workflow_state" character varying(255) NOT NULL, "use_selective_copy" boolean DEFAULT FALSE NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "root_account_id" bigint CONSTRAINT "fk_rails_c6c1412951" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_master_courses_child_subscriptions_on_master_template_id" ON "public"."master_courses_child_subscriptions" ("master_template_id");
CREATE INDEX "index_child_subscriptions_on_child_course_id" ON "public"."master_courses_child_subscriptions" ("child_course_id");
CREATE INDEX "index_master_courses_child_subscriptions_on_root_account_id" ON "public"."master_courses_child_subscriptions" ("root_account_id");
CREATE UNIQUE INDEX "index_mc_child_subscriptions_on_template_id_and_course_id" ON "public"."master_courses_child_subscriptions" ("master_template_id", "child_course_id") WHERE workflow_state <> 'deleted';
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."master_courses_child_subscriptions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."master_courses_child_subscriptions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."master_courses_master_content_tags" ("id" bigserial primary key, "master_template_id" bigint NOT NULL, "content_type" character varying(255) NOT NULL, "content_id" bigint NOT NULL, "current_migration_id" bigint, "restrictions" text, "migration_id" character varying, "use_default_restrictions" boolean DEFAULT FALSE NOT NULL, "root_account_id" bigint CONSTRAINT "fk_rails_b38295638b" REFERENCES "public"."accounts" ("id"), "created_at" timestamp(6) DEFAULT now() NOT NULL, "updated_at" timestamp(6) DEFAULT now() NOT NULL);
CREATE INDEX "index_master_courses_master_content_tags_on_master_template_id" ON "public"."master_courses_master_content_tags" ("master_template_id");
CREATE INDEX "index_master_content_tags_on_current_migration_id" ON "public"."master_courses_master_content_tags" ("current_migration_id") WHERE current_migration_id IS NOT NULL;
CREATE UNIQUE INDEX "index_master_content_tags_on_migration_id" ON "public"."master_courses_master_content_tags" ("migration_id");
CREATE INDEX "index_master_courses_master_content_tags_on_root_account_id" ON "public"."master_courses_master_content_tags" ("root_account_id");
CREATE UNIQUE INDEX "index_master_content_tags_on_template_id_and_content" ON "public"."master_courses_master_content_tags" ("master_template_id", "content_type", "content_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."master_courses_master_content_tags" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."master_courses_master_content_tags" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."master_courses_master_migrations" ("id" bigserial primary key, "master_template_id" bigint NOT NULL, "user_id" bigint, "export_results" text, "exports_started_at" timestamp, "imports_queued_at" timestamp, "workflow_state" character varying(255) NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "imports_completed_at" timestamp, "comment" text, "send_notification" boolean DEFAULT FALSE NOT NULL, "migration_settings" text, "root_account_id" bigint CONSTRAINT "fk_rails_e9ffc47433" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_master_courses_master_migrations_on_master_template_id" ON "public"."master_courses_master_migrations" ("master_template_id");
CREATE INDEX "index_master_courses_master_migrations_on_root_account_id" ON "public"."master_courses_master_migrations" ("root_account_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."master_courses_master_migrations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."master_courses_master_migrations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."master_courses_master_templates" ("id" bigserial primary key, "course_id" bigint NOT NULL CONSTRAINT "fk_rails_01b5db190c" REFERENCES "public"."courses" ("id"), "full_course" boolean DEFAULT TRUE NOT NULL, "workflow_state" character varying(255), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "active_migration_id" bigint CONSTRAINT "fk_rails_69a6430b11" REFERENCES "public"."master_courses_master_migrations" ("id"), "default_restrictions" text, "use_default_restrictions_by_type" boolean DEFAULT FALSE NOT NULL, "default_restrictions_by_type" text, "root_account_id" bigint CONSTRAINT "fk_rails_b6c30b9788" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_master_courses_master_templates_on_course_id" ON "public"."master_courses_master_templates" ("course_id");
CREATE INDEX "index_master_courses_master_templates_on_active_migration_id" ON "public"."master_courses_master_templates" ("active_migration_id") WHERE active_migration_id IS NOT NULL;
CREATE INDEX "index_master_courses_master_templates_on_root_account_id" ON "public"."master_courses_master_templates" ("root_account_id");
CREATE UNIQUE INDEX "index_master_templates_unique_on_course_and_full" ON "public"."master_courses_master_templates" ("course_id") WHERE full_course AND workflow_state <> 'deleted';
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."master_courses_master_templates" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."master_courses_master_templates" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."master_courses_migration_results" ("id" bigserial primary key, "master_migration_id" bigint NOT NULL CONSTRAINT "fk_rails_8a84ef8416" REFERENCES "public"."master_courses_master_migrations" ("id"), "content_migration_id" bigint NOT NULL CONSTRAINT "fk_rails_f94a4e9f5d" REFERENCES "public"."content_migrations" ("id"), "child_subscription_id" bigint NOT NULL CONSTRAINT "fk_rails_ba9413706c" REFERENCES "public"."master_courses_child_subscriptions" ("id"), "import_type" character varying NOT NULL, "state" character varying NOT NULL, "results" text, "root_account_id" bigint CONSTRAINT "fk_rails_3bc9928389" REFERENCES "public"."accounts" ("id"), "created_at" timestamp(6) DEFAULT now() NOT NULL, "updated_at" timestamp(6) DEFAULT now() NOT NULL);
CREATE INDEX "index_master_courses_migration_results_on_content_migration_id" ON "public"."master_courses_migration_results" ("content_migration_id");
CREATE INDEX "index_master_courses_migration_results_on_child_subscription_id" ON "public"."master_courses_migration_results" ("child_subscription_id");
CREATE INDEX "index_master_courses_migration_results_on_root_account_id" ON "public"."master_courses_migration_results" ("root_account_id");
CREATE INDEX "index_mc_migration_results_on_master_mig_id_and_state" ON "public"."master_courses_migration_results" ("master_migration_id", "state");
CREATE UNIQUE INDEX "index_mc_migration_results_on_master_and_content_migration_ids" ON "public"."master_courses_migration_results" ("master_migration_id", "content_migration_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."master_courses_migration_results" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."master_courses_migration_results" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."media_objects" ("id" bigserial primary key, "user_id" bigint CONSTRAINT "fk_rails_06a85e3af6" REFERENCES "public"."users" ("id"), "context_id" bigint, "context_type" character varying(255), "workflow_state" character varying(255) NOT NULL, "user_type" character varying(255), "title" character varying(255), "user_entered_title" character varying(255), "media_id" character varying(255) NOT NULL, "media_type" character varying(255), "duration" integer, "max_size" integer, "root_account_id" bigint CONSTRAINT "fk_rails_25b24c5e66" REFERENCES "public"."accounts" ("id"), "data" text, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "attachment_id" bigint, "total_size" integer, "old_media_id" character varying(255), "auto_caption_status" character varying(255), "auto_caption_media_id" character varying(255), CONSTRAINT chk_auto_caption_status_enum CHECK (auto_caption_status IN ('complete', 'processing', 'failed_initial_validation', 'failed_handoff', 'failed_request', 'non_english_captions', 'failed_captions', 'failed_to_pull')));
CREATE INDEX "index_media_objects_on_user_id" ON "public"."media_objects" ("user_id") WHERE user_id IS NOT NULL;
CREATE INDEX "index_media_objects_on_media_id" ON "public"."media_objects" ("media_id");
CREATE INDEX "index_media_objects_on_root_account_id" ON "public"."media_objects" ("root_account_id");
CREATE INDEX "index_media_objects_on_attachment_id" ON "public"."media_objects" ("attachment_id");
CREATE INDEX "index_media_objects_on_old_media_id" ON "public"."media_objects" ("old_media_id");
CREATE INDEX "index_media_objects_on_context_id_and_context_type" ON "public"."media_objects" ("context_id", "context_type");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."media_objects" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."media_objects" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."media_tracks" ("id" bigserial primary key, "user_id" bigint, "media_object_id" bigint NOT NULL, "kind" character varying(255) DEFAULT 'subtitles', "locale" character varying(255) DEFAULT 'en', "content" text NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "webvtt_content" text, "attachment_id" bigint);
CREATE INDEX "media_object_id_locale" ON "public"."media_tracks" ("media_object_id", "locale");
CREATE UNIQUE INDEX "index_media_tracks_on_attachment_id_and_locale" ON "public"."media_tracks" ("attachment_id", "locale") WHERE attachment_id IS NOT NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."media_tracks" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."media_tracks" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."mentions" ("id" bigserial primary key, "discussion_entry_id" bigint NOT NULL CONSTRAINT "fk_rails_ee320b195f" REFERENCES "public"."discussion_entries" ("id"), "user_id" bigint NOT NULL CONSTRAINT "fk_rails_1b711e94aa" REFERENCES "public"."users" ("id"), "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_342ac04d74" REFERENCES "public"."accounts" ("id"), "workflow_state" character varying(255) DEFAULT 'active' NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL);
CREATE INDEX "index_mentions_on_discussion_entry_id" ON "public"."mentions" ("discussion_entry_id");
CREATE INDEX "index_mentions_on_user_id" ON "public"."mentions" ("user_id");
CREATE UNIQUE INDEX "index_mentions_replica_identity" ON "public"."mentions" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."mentions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."mentions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."messages" ("id" bigserial primary key, "to" text, "from" text, "subject" text, "body" text, "delay_for" integer DEFAULT 120, "dispatch_at" timestamp, "sent_at" timestamp, "workflow_state" character varying(255), "transmission_errors" text, "is_bounced" boolean, "notification_id" bigint, "communication_channel_id" bigint, "context_id" bigint, "context_type" character varying(255), "user_id" bigint, "created_at" timestamp, "updated_at" timestamp, "notification_name" character varying(255), "url" text, "path_type" character varying(255), "from_name" text, "to_email" boolean, "html_body" text, "root_account_id" bigint, "reply_to_name" character varying(255));
CREATE INDEX "index_messages_on_sent_at" ON "public"."messages" ("sent_at") WHERE sent_at IS NOT NULL;
CREATE INDEX "index_messages_on_notification_id" ON "public"."messages" ("notification_id");
CREATE INDEX "index_messages_on_communication_channel_id" ON "public"."messages" ("communication_channel_id");
CREATE INDEX "index_messages_on_root_account_id" ON "public"."messages" ("root_account_id");
CREATE INDEX "existing_undispatched_message" ON "public"."messages" ("context_id", "context_type", "notification_name", "to", "user_id");
CREATE INDEX "index_messages_user_id_dispatch_at_to_email" ON "public"."messages" ("user_id", "to_email", "dispatch_at");
CREATE INDEX "index_messages_on_created_at" ON "public"."messages" ("created_at");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."messages" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."messages" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."microsoft_sync_groups" ("id" bigserial primary key, "course_id" bigint NOT NULL CONSTRAINT "fk_rails_36993c0cbb" REFERENCES "public"."courses" ("id"), "workflow_state" character varying DEFAULT 'pending' NOT NULL, "job_state" character varying, "last_synced_at" timestamp, "last_manually_synced_at" timestamp, "last_error" text, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_cc58db8077" REFERENCES "public"."accounts" ("id"), "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, "ms_group_id" character varying, "last_error_report_id" bigint, "debug_info" text);
CREATE UNIQUE INDEX "index_microsoft_sync_groups_on_course_id" ON "public"."microsoft_sync_groups" ("course_id");
CREATE UNIQUE INDEX "index_microsoft_sync_groups_replica_identity" ON "public"."microsoft_sync_groups" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."microsoft_sync_groups" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."microsoft_sync_groups" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."microsoft_sync_partial_sync_changes" ("id" bigserial primary key, "course_id" bigint NOT NULL CONSTRAINT "fk_rails_63aa56f008" REFERENCES "public"."courses" ("id"), "user_id" bigint NOT NULL CONSTRAINT "fk_rails_195cffa827" REFERENCES "public"."users" ("id"), "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_8642f8ba3a" REFERENCES "public"."accounts" ("id"), "enrollment_type" character varying NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL);
CREATE INDEX "index_microsoft_sync_partial_sync_changes_on_course_id" ON "public"."microsoft_sync_partial_sync_changes" ("course_id");
CREATE INDEX "index_microsoft_sync_partial_sync_changes_on_user_id" ON "public"."microsoft_sync_partial_sync_changes" ("user_id");
CREATE UNIQUE INDEX "index_microsoft_sync_partial_sync_changes_replica_identity" ON "public"."microsoft_sync_partial_sync_changes" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_microsoft_sync_partial_sync_changes_course_user_enroll" ON "public"."microsoft_sync_partial_sync_changes" ("course_id", "user_id", "enrollment_type");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."microsoft_sync_partial_sync_changes" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."microsoft_sync_partial_sync_changes" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."microsoft_sync_user_mappings" ("id" bigserial primary key, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_49c98628cf" REFERENCES "public"."accounts" ("id"), "user_id" bigint NOT NULL CONSTRAINT "fk_rails_69200ebc90" REFERENCES "public"."users" ("id"), "aad_id" character varying, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, "needs_updating" boolean DEFAULT FALSE NOT NULL);
CREATE UNIQUE INDEX "index_microsoft_sync_user_mappings_replica_identity" ON "public"."microsoft_sync_user_mappings" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_microsoft_sync_user_mappings_ra_id_user_id" ON "public"."microsoft_sync_user_mappings" ("user_id", "root_account_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."microsoft_sync_user_mappings" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."microsoft_sync_user_mappings" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."migration_issues" ("id" bigserial primary key, "content_migration_id" bigint NOT NULL CONSTRAINT "fk_rails_1d79ad9705" REFERENCES "public"."content_migrations" ("id"), "description" text, "workflow_state" character varying(255) NOT NULL, "fix_issue_html_url" text, "issue_type" character varying(255) NOT NULL, "error_report_id" bigint, "error_message" text, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE INDEX "index_migration_issues_on_content_migration_id" ON "public"."migration_issues" ("content_migration_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."migration_issues" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."migration_issues" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."moderation_graders" ("id" bigserial primary key, "anonymous_id" character varying(5) NOT NULL, "assignment_id" bigint NOT NULL CONSTRAINT "fk_rails_d2edcc39ca" REFERENCES "public"."assignments" ("id"), "user_id" bigint NOT NULL CONSTRAINT "fk_rails_a1f077985d" REFERENCES "public"."users" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "slot_taken" boolean DEFAULT TRUE NOT NULL);
CREATE INDEX "index_moderation_graders_on_assignment_id" ON "public"."moderation_graders" ("assignment_id");
CREATE UNIQUE INDEX "index_moderation_graders_on_assignment_id_and_anonymous_id" ON "public"."moderation_graders" ("assignment_id", "anonymous_id");
CREATE UNIQUE INDEX "index_moderation_graders_on_user_id_and_assignment_id" ON "public"."moderation_graders" ("user_id", "assignment_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."moderation_graders" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."moderation_graders" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."moderated_grading_provisional_grades" ("id" bigserial primary key, "grade" character varying(255), "score" float, "graded_at" timestamp, "scorer_id" bigint NOT NULL CONSTRAINT "fk_rails_46d61d78e3" REFERENCES "public"."users" ("id"), "submission_id" bigint NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "final" boolean DEFAULT FALSE NOT NULL, "source_provisional_grade_id" bigint CONSTRAINT "provisional_grades_source_provisional_grade_fk" REFERENCES "public"."moderated_grading_provisional_grades" ("id"), "graded_anonymously" boolean);
CREATE INDEX "index_moderated_grading_provisional_grades_on_scorer_id" ON "public"."moderated_grading_provisional_grades" ("scorer_id");
CREATE INDEX "index_moderated_grading_provisional_grades_on_submission_id" ON "public"."moderated_grading_provisional_grades" ("submission_id");
CREATE INDEX "index_provisional_grades_on_source_grade" ON "public"."moderated_grading_provisional_grades" ("source_provisional_grade_id") WHERE source_provisional_grade_id IS NOT NULL;
CREATE UNIQUE INDEX "idx_mg_provisional_grades_unique_submission_when_final" ON "public"."moderated_grading_provisional_grades" ("submission_id") WHERE final = TRUE;
CREATE UNIQUE INDEX "idx_mg_provisional_grades_unique_sub_scorer_when_not_final" ON "public"."moderated_grading_provisional_grades" ("submission_id", "scorer_id") WHERE final = FALSE;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."moderated_grading_provisional_grades" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."moderated_grading_provisional_grades" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."moderated_grading_selections" ("id" bigserial primary key, "assignment_id" bigint NOT NULL CONSTRAINT "fk_rails_bc609b6673" REFERENCES "public"."assignments" ("id"), "student_id" bigint NOT NULL CONSTRAINT "fk_rails_05e761621e" REFERENCES "public"."users" ("id"), "selected_provisional_grade_id" bigint CONSTRAINT "fk_rails_a4904a6da8" REFERENCES "public"."moderated_grading_provisional_grades" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE INDEX "index_moderated_grading_selections_on_student_id" ON "public"."moderated_grading_selections" ("student_id");
CREATE INDEX "index_moderated_grading_selections_on_selected_grade" ON "public"."moderated_grading_selections" ("selected_provisional_grade_id") WHERE selected_provisional_grade_id IS NOT NULL;
CREATE UNIQUE INDEX "idx_mg_selections_unique_on_assignment_and_student" ON "public"."moderated_grading_selections" ("assignment_id", "student_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."moderated_grading_selections" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."moderated_grading_selections" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."notification_endpoints" ("id" bigserial primary key, "access_token_id" bigint NOT NULL CONSTRAINT "fk_rails_de537fc04f" REFERENCES "public"."access_tokens" ("id"), "token" character varying(255) NOT NULL, "arn" character varying(255) NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "workflow_state" character varying DEFAULT 'active' NOT NULL);
CREATE INDEX "index_notification_endpoints_on_access_token_id" ON "public"."notification_endpoints" ("access_token_id");
CREATE INDEX "index_notification_endpoints_on_workflow_state" ON "public"."notification_endpoints" ("workflow_state");
CREATE UNIQUE INDEX "index_notification_endpoints_on_access_token_id_and_arn" ON "public"."notification_endpoints" ("access_token_id", "arn") WHERE workflow_state='active';
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."notification_endpoints" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."notification_endpoints" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."notifications" ("id" bigserial primary key, "name" character varying(255), "subject" character varying(255), "category" character varying(255), "delay_for" integer DEFAULT 120, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "main_link" character varying(255), "priority" boolean DEFAULT FALSE NOT NULL);
CREATE UNIQUE INDEX "index_notifications_unique_on_name" ON "public"."notifications" ("name");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."notifications" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."notifications" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."oauth_client_configs" ("id" bigserial primary key, "type" character varying NOT NULL, "identifier" character varying(255) NOT NULL, "client_name" character varying(255), "comment" character varying(1024), "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_b86190e5b5" REFERENCES "public"."accounts" ("id"), "throttle_maximum" integer, "throttle_high_water_mark" integer, "throttle_outflow" integer, "throttle_upfront_cost" integer, "updated_by_id" bigint NOT NULL CONSTRAINT "fk_rails_201a3a2473" REFERENCES "public"."users" ("id"), "workflow_state" character varying DEFAULT 'active' NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, CONSTRAINT chk_type_enum CHECK (type IN ('custom', 'product', 'client_id', 'lti_advantage', 'service_user_key', 'token', 'user', 'tool', 'session', 'ip')), CONSTRAINT chk_workflow_state_enum CHECK (workflow_state IN ('active', 'deleted')));
CREATE INDEX "index_oauth_client_configs_on_updated_by_id" ON "public"."oauth_client_configs" ("updated_by_id");
CREATE INDEX "index_on_client_identifier" ON "public"."oauth_client_configs" ("type", "identifier");
CREATE UNIQUE INDEX "index_on_root_account_client_identifier" ON "public"."oauth_client_configs" ("root_account_id", "type", "identifier");
CREATE UNIQUE INDEX "index_oauth_client_configs_replica_identity" ON "public"."oauth_client_configs" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."oauth_client_configs" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."oauth_client_configs" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."notification_policies" ("id" bigserial primary key, "notification_id" bigint, "communication_channel_id" bigint NOT NULL CONSTRAINT "fk_rails_065136b4a1" REFERENCES "public"."communication_channels" ("id"), "frequency" character varying(255) DEFAULT 'immediately' NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE INDEX "index_notification_policies_on_notification_id" ON "public"."notification_policies" ("notification_id");
CREATE UNIQUE INDEX "index_notification_policies_on_cc_and_notification_id" ON "public"."notification_policies" ("communication_channel_id", "notification_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."notification_policies" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."notification_policies" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."notification_policy_overrides" ("id" bigserial primary key, "context_type" character varying DEFAULT 'Course' NOT NULL, "context_id" bigint NOT NULL, "communication_channel_id" bigint NOT NULL CONSTRAINT "fk_rails_2de20ddc94" REFERENCES "public"."communication_channels" ("id"), "notification_id" bigint, "workflow_state" character varying DEFAULT 'active' NOT NULL, "frequency" character varying, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE INDEX "index_notification_policy_overrides_on_context" ON "public"."notification_policy_overrides" ("context_type", "context_id");
CREATE INDEX "index_notification_policy_overrides_on_communication_channel_id" ON "public"."notification_policy_overrides" ("communication_channel_id");
CREATE INDEX "index_notification_policies_overrides_on_cc_id_and_notification" ON "public"."notification_policy_overrides" ("communication_channel_id", "notification_id");
CREATE UNIQUE INDEX "index_notification_policies_overrides_uniq_context_notification" ON "public"."notification_policy_overrides" ("context_id", "context_type", "communication_channel_id", "notification_id") WHERE notification_id IS NOT NULL;
CREATE UNIQUE INDEX "index_notification_policies_overrides_uniq_context_and_cc" ON "public"."notification_policy_overrides" ("context_id", "context_type", "communication_channel_id") WHERE notification_id IS NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."notification_policy_overrides" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."notification_policy_overrides" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."oauth_requests" ("id" bigserial primary key, "token" character varying(255), "secret" character varying(255), "user_secret" character varying(255), "return_url" character varying(4096), "workflow_state" character varying(255), "user_id" bigint CONSTRAINT "fk_rails_6471c0c593" REFERENCES "public"."users" ("id"), "original_host_with_port" character varying(255), "service" character varying(255), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE INDEX "index_oauth_requests_on_user_id" ON "public"."oauth_requests" ("user_id") WHERE user_id IS NOT NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."oauth_requests" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."oauth_requests" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."observer_alert_thresholds" ("id" bigserial primary key, "alert_type" character varying NOT NULL, "threshold" character varying, "workflow_state" character varying DEFAULT 'active' NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_197b88ba34" REFERENCES "public"."users" ("id"), "observer_id" bigint NOT NULL CONSTRAINT "fk_rails_5c0602a7d1" REFERENCES "public"."users" ("id"));
CREATE INDEX "index_observer_alert_thresholds_on_user_id" ON "public"."observer_alert_thresholds" ("user_id");
CREATE INDEX "index_observer_alert_thresholds_on_observer_id" ON "public"."observer_alert_thresholds" ("observer_id");
CREATE UNIQUE INDEX "observer_alert_thresholds_on_alert_type_and_observer_and_user" ON "public"."observer_alert_thresholds" ("alert_type", "user_id", "observer_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."observer_alert_thresholds" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."observer_alert_thresholds" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."observer_alerts" ("id" bigserial primary key, "observer_alert_threshold_id" bigint NOT NULL CONSTRAINT "fk_rails_71aa3b8381" REFERENCES "public"."observer_alert_thresholds" ("id"), "context_type" character varying, "context_id" bigint, "alert_type" character varying NOT NULL, "workflow_state" character varying DEFAULT 'unread' NOT NULL, "action_date" timestamp NOT NULL, "title" character varying NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_792164ef57" REFERENCES "public"."users" ("id"), "observer_id" bigint NOT NULL CONSTRAINT "fk_rails_3435fafc4c" REFERENCES "public"."users" ("id"));
CREATE INDEX "index_observer_alerts_on_observer_alert_threshold_id" ON "public"."observer_alerts" ("observer_alert_threshold_id");
CREATE INDEX "index_observer_alerts_on_context_type_and_context_id" ON "public"."observer_alerts" ("context_type", "context_id");
CREATE INDEX "index_observer_alerts_on_user_id" ON "public"."observer_alerts" ("user_id");
CREATE INDEX "index_observer_alerts_on_observer_id" ON "public"."observer_alerts" ("observer_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."observer_alerts" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."observer_alerts" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."observer_pairing_codes" ("id" bigserial primary key, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_1f9d0db943" REFERENCES "public"."users" ("id"), "code" character varying(10) NOT NULL, "expires_at" timestamp NOT NULL, "workflow_state" character varying DEFAULT 'active' NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE INDEX "index_observer_pairing_codes_on_user_id" ON "public"."observer_pairing_codes" ("user_id");
CREATE INDEX "index_observer_pairing_codes_on_expires_at" ON "public"."observer_pairing_codes" ("expires_at");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."observer_pairing_codes" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."observer_pairing_codes" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."one_time_passwords" ("id" bigserial primary key, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_afd10ae0cb" REFERENCES "public"."users" ("id"), "code" character varying NOT NULL, "used" boolean DEFAULT FALSE NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE UNIQUE INDEX "index_one_time_passwords_on_user_id_and_code" ON "public"."one_time_passwords" ("user_id", "code");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."one_time_passwords" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."one_time_passwords" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."originality_reports" ("id" bigserial primary key, "attachment_id" bigint, "originality_score" float, "originality_report_attachment_id" bigint, "originality_report_url" text, "originality_report_lti_url" text, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "submission_id" bigint NOT NULL, "workflow_state" character varying DEFAULT 'pending' NOT NULL, "link_id" text, "error_message" text, "submission_time" timestamp, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_9b1dd5b400" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_originality_reports_on_attachment_id" ON "public"."originality_reports" ("attachment_id");
CREATE INDEX "index_originality_reports_on_submission_id" ON "public"."originality_reports" ("submission_id");
CREATE INDEX "index_originality_reports_on_submission_time" ON "public"."originality_reports" ("submission_time");
CREATE UNIQUE INDEX "index_originality_reports_replica_identity" ON "public"."originality_reports" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."originality_reports" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."originality_reports" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."outcome_calculation_methods" ("id" bigserial primary key, "context_type" character varying(255) NOT NULL, "context_id" bigint NOT NULL, "calculation_int" smallint, "calculation_method" character varying(255) NOT NULL, "workflow_state" character varying DEFAULT 'active' NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_a59e69390f" REFERENCES "public"."accounts" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE UNIQUE INDEX "index_outcome_calculation_methods_on_context" ON "public"."outcome_calculation_methods" ("context_type", "context_id");
CREATE INDEX "index_outcome_calculation_methods_on_root_account_id" ON "public"."outcome_calculation_methods" ("root_account_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."outcome_calculation_methods" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."outcome_calculation_methods" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."outcome_friendly_descriptions" ("id" bigserial primary key, "context_type" character varying(255) NOT NULL, "context_id" bigint NOT NULL, "workflow_state" character varying DEFAULT 'active' NOT NULL, "root_account_id" bigint CONSTRAINT "fk_rails_fb78b53f8f" REFERENCES "public"."accounts" ("id"), "description" text NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "learning_outcome_id" bigint NOT NULL CONSTRAINT "fk_rails_cd9ae4732d" REFERENCES "public"."learning_outcomes" ("id"));
CREATE INDEX "index_outcome_friendly_descriptions_on_root_account_id" ON "public"."outcome_friendly_descriptions" ("root_account_id");
CREATE INDEX "index_outcome_friendly_descriptions_on_learning_outcome_id" ON "public"."outcome_friendly_descriptions" ("learning_outcome_id");
CREATE UNIQUE INDEX "index_outcome_friendly_description_on_context_and_outcome" ON "public"."outcome_friendly_descriptions" ("context_type", "context_id", "learning_outcome_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."outcome_friendly_descriptions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."outcome_friendly_descriptions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."outcome_imports" ("id" bigserial primary key, "workflow_state" character varying NOT NULL, "context_id" bigint NOT NULL, "context_type" character varying NOT NULL, "user_id" bigint CONSTRAINT "fk_rails_a241f096b5" REFERENCES "public"."users" ("id"), "attachment_id" bigint CONSTRAINT "fk_rails_25a74d343f" REFERENCES "public"."attachments" ("id"), "progress" integer, "ended_at" timestamp, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "data" json, "learning_outcome_group_id" bigint);
CREATE INDEX "index_outcome_imports_on_user_id" ON "public"."outcome_imports" ("user_id");
CREATE INDEX "index_outcome_imports_on_attachment_id" ON "public"."outcome_imports" ("attachment_id");
CREATE INDEX "index_outcome_imports_on_context_type_and_context_id" ON "public"."outcome_imports" ("context_type", "context_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."outcome_imports" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."outcome_imports" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."outcome_import_errors" ("id" bigserial primary key, "outcome_import_id" bigint NOT NULL CONSTRAINT "fk_rails_172fb97705" REFERENCES "public"."outcome_imports" ("id"), "message" character varying(255) NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "row" integer, "failure" boolean DEFAULT FALSE NOT NULL);
CREATE INDEX "index_outcome_import_errors_on_outcome_import_id" ON "public"."outcome_import_errors" ("outcome_import_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."outcome_import_errors" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."outcome_import_errors" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."outcome_proficiencies" ("id" bigserial primary key, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "root_account_id" bigint CONSTRAINT "fk_rails_109e184e08" REFERENCES "public"."accounts" ("id"), "context_id" bigint NOT NULL, "context_type" character varying(255) NOT NULL, "workflow_state" character varying DEFAULT 'active' NOT NULL);
CREATE INDEX "index_outcome_proficiencies_on_root_account_id" ON "public"."outcome_proficiencies" ("root_account_id");
CREATE UNIQUE INDEX "index_outcome_proficiencies_on_context_id_and_context_type" ON "public"."outcome_proficiencies" ("context_id", "context_type") WHERE context_id IS NOT NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."outcome_proficiencies" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."outcome_proficiencies" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."outcome_proficiency_ratings" ("id" bigserial primary key, "outcome_proficiency_id" bigint NOT NULL CONSTRAINT "fk_rails_5c89659ba6" REFERENCES "public"."outcome_proficiencies" ("id"), "description" character varying(255) NOT NULL, "points" float NOT NULL, "mastery" boolean NOT NULL, "color" character varying NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "root_account_id" bigint CONSTRAINT "fk_rails_c09e7c056d" REFERENCES "public"."accounts" ("id"), "workflow_state" character varying DEFAULT 'active' NOT NULL);
CREATE INDEX "index_outcome_proficiency_ratings_on_outcome_proficiency_id" ON "public"."outcome_proficiency_ratings" ("outcome_proficiency_id");
CREATE INDEX "index_outcome_proficiency_ratings_on_root_account_id" ON "public"."outcome_proficiency_ratings" ("root_account_id");
CREATE INDEX "index_outcome_proficiency_ratings_on_proficiency_and_points" ON "public"."outcome_proficiency_ratings" ("outcome_proficiency_id", "points");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."outcome_proficiency_ratings" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."outcome_proficiency_ratings" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."outcome_rollups" ("id" bigserial primary key, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_92b570fe19" REFERENCES "public"."accounts" ("id"), "course_id" bigint NOT NULL CONSTRAINT "fk_rails_fbf7d17adb" REFERENCES "public"."courses" ("id"), "user_id" bigint NOT NULL CONSTRAINT "fk_rails_1d84f9f548" REFERENCES "public"."users" ("id"), "outcome_id" bigint NOT NULL CONSTRAINT "fk_rails_6f11322eb1" REFERENCES "public"."learning_outcomes" ("id"), "calculation_method" character varying NOT NULL, "aggregate_score" float NOT NULL, "last_calculated_at" timestamp NOT NULL, "workflow_state" character varying DEFAULT 'active' NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, CONSTRAINT chk_calculation_method_enum CHECK (calculation_method IN ('average', 'decaying_average', 'highest', 'latest', 'n_mastery', 'standard_decaying_average', 'weighted_average')), CONSTRAINT chk_workflow_state_enum CHECK (workflow_state IN ('active', 'deleted')));
CREATE INDEX "index_outcome_rollups_on_user_id" ON "public"."outcome_rollups" ("user_id");
CREATE INDEX "index_outcome_rollups_on_outcome_id" ON "public"."outcome_rollups" ("outcome_id");
CREATE UNIQUE INDEX "index_outcome_rollups_replica_identity" ON "public"."outcome_rollups" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_outcome_rollups_on_course_user_outcome" ON "public"."outcome_rollups" ("course_id", "user_id", "outcome_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."outcome_rollups" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."outcome_rollups" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."page_comments" ("id" bigserial primary key, "message" text, "page_id" bigint, "page_type" character varying(255), "user_id" bigint CONSTRAINT "fk_rails_78ced27005" REFERENCES "public"."users" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE INDEX "index_page_comments_on_user_id" ON "public"."page_comments" ("user_id");
CREATE INDEX "index_page_comments_on_page_id_and_page_type" ON "public"."page_comments" ("page_id", "page_type");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."page_comments" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."page_comments" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."page_views" ("request_id" character varying(255), "session_id" character varying(255), "user_id" bigint NOT NULL CONSTRAINT "fk_rails_13a4e75c00" REFERENCES "public"."users" ("id"), "url" text, "context_id" bigint, "context_type" character varying(255), "asset_id" bigint, "asset_type" character varying(255), "controller" character varying(255), "action" character varying(255), "interaction_seconds" float, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "developer_key_id" bigint, "user_request" boolean, "render_time" float, "user_agent" text, "asset_user_access_id" bigint, "participated" boolean, "summarized" boolean, "account_id" bigint, "real_user_id" bigint CONSTRAINT "fk_rails_ab13cc7e9a" REFERENCES "public"."users" ("id"), "http_method" character varying(255), "remote_ip" character varying(255), PRIMARY KEY ("request_id"));
CREATE INDEX "index_page_views_asset_user_access_id" ON "public"."page_views" ("asset_user_access_id");
CREATE INDEX "index_page_views_on_real_user_id" ON "public"."page_views" ("real_user_id") WHERE real_user_id IS NOT NULL;
CREATE INDEX "index_page_views_on_account_id_and_created_at" ON "public"."page_views" ("account_id", "created_at");
CREATE INDEX "index_page_views_on_context_type_and_context_id" ON "public"."page_views" ("context_type", "context_id");
CREATE INDEX "index_page_views_summarized_created_at" ON "public"."page_views" ("summarized", "created_at");
CREATE INDEX "index_page_views_on_user_id_and_created_at" ON "public"."page_views" ("user_id", "created_at");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."page_views" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."page_views" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."parallel_importers" ("id" bigserial primary key, "sis_batch_id" bigint NOT NULL CONSTRAINT "fk_rails_d8cbdaa461" REFERENCES "public"."sis_batches" ("id"), "workflow_state" character varying(255) NOT NULL, "index" bigint NOT NULL, "batch_size" bigint NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "started_at" timestamp, "ended_at" timestamp, "importer_type" character varying(255) NOT NULL, "attachment_id" bigint NOT NULL CONSTRAINT "fk_rails_00ed13d8d6" REFERENCES "public"."attachments" ("id"), "rows_processed" integer DEFAULT 0 NOT NULL, "job_ids" bigint[] DEFAULT '{}' NOT NULL);
CREATE INDEX "index_parallel_importers_on_sis_batch_id" ON "public"."parallel_importers" ("sis_batch_id");
CREATE INDEX "index_parallel_importers_on_attachment_id" ON "public"."parallel_importers" ("attachment_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."parallel_importers" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."parallel_importers" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."planner_notes" ("id" bigserial primary key, "todo_date" timestamp NOT NULL, "title" character varying NOT NULL, "details" text, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_3255427de8" REFERENCES "public"."users" ("id"), "course_id" bigint, "workflow_state" character varying NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "linked_object_type" character varying, "linked_object_id" bigint);
CREATE INDEX "index_planner_notes_on_user_id" ON "public"."planner_notes" ("user_id");
CREATE UNIQUE INDEX "index_planner_notes_on_user_id_and_linked_object" ON "public"."planner_notes" ("user_id", "linked_object_id", "linked_object_type") WHERE linked_object_id IS NOT NULL AND workflow_state<>'deleted';
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."planner_notes" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."planner_notes" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."planner_overrides" ("id" bigserial primary key, "plannable_type" character varying NOT NULL, "plannable_id" bigint NOT NULL, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_5fa99aedd0" REFERENCES "public"."users" ("id"), "workflow_state" character varying, "marked_complete" boolean DEFAULT FALSE NOT NULL, "deleted_at" timestamp, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "dismissed" boolean DEFAULT FALSE NOT NULL);
CREATE INDEX "index_planner_overrides_on_user_id" ON "public"."planner_overrides" ("user_id");
CREATE UNIQUE INDEX "index_planner_overrides_on_plannable_and_user" ON "public"."planner_overrides" ("plannable_type", "plannable_id", "user_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."planner_overrides" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."planner_overrides" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."plugin_settings" ("id" bigserial primary key, "name" character varying(255) DEFAULT '' NOT NULL, "settings" text, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "disabled" boolean);
CREATE INDEX "index_plugin_settings_on_name" ON "public"."plugin_settings" ("name");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."plugin_settings" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."plugin_settings" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."polling_polls" ("id" bigserial primary key, "question" character varying(255), "description" character varying(255), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_2742c5bc84" REFERENCES "public"."users" ("id"));
CREATE INDEX "index_polling_polls_on_user_id" ON "public"."polling_polls" ("user_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."polling_polls" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."polling_polls" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."polling_poll_choices" ("id" bigserial primary key, "text" character varying(255), "is_correct" boolean DEFAULT FALSE NOT NULL, "poll_id" bigint NOT NULL CONSTRAINT "fk_rails_c6c7f35cfc" REFERENCES "public"."polling_polls" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "position" integer);
CREATE INDEX "index_polling_poll_choices_on_poll_id" ON "public"."polling_poll_choices" ("poll_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."polling_poll_choices" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."polling_poll_choices" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."polling_poll_sessions" ("id" bigserial primary key, "is_published" boolean DEFAULT FALSE NOT NULL, "has_public_results" boolean DEFAULT FALSE NOT NULL, "course_id" bigint NOT NULL CONSTRAINT "fk_rails_52ebcb3ce8" REFERENCES "public"."courses" ("id"), "course_section_id" bigint CONSTRAINT "fk_rails_13d9535afd" REFERENCES "public"."course_sections" ("id"), "poll_id" bigint NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE INDEX "index_polling_poll_sessions_on_course_id" ON "public"."polling_poll_sessions" ("course_id");
CREATE INDEX "index_polling_poll_sessions_on_course_section_id" ON "public"."polling_poll_sessions" ("course_section_id");
CREATE INDEX "index_polling_poll_sessions_on_poll_id" ON "public"."polling_poll_sessions" ("poll_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."polling_poll_sessions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."polling_poll_sessions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."polling_poll_submissions" ("id" bigserial primary key, "poll_id" bigint NOT NULL CONSTRAINT "fk_rails_8993f10747" REFERENCES "public"."polling_polls" ("id"), "poll_choice_id" bigint NOT NULL CONSTRAINT "fk_rails_21612c7e9a" REFERENCES "public"."polling_poll_choices" ("id"), "user_id" bigint NOT NULL CONSTRAINT "fk_rails_a327cfe658" REFERENCES "public"."users" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "poll_session_id" bigint NOT NULL CONSTRAINT "fk_rails_01fa2ef709" REFERENCES "public"."polling_poll_sessions" ("id"));
CREATE INDEX "index_polling_poll_submissions_on_poll_id" ON "public"."polling_poll_submissions" ("poll_id");
CREATE INDEX "index_polling_poll_submissions_on_poll_choice_id" ON "public"."polling_poll_submissions" ("poll_choice_id");
CREATE INDEX "index_polling_poll_submissions_on_user_id" ON "public"."polling_poll_submissions" ("user_id");
CREATE INDEX "index_polling_poll_submissions_on_poll_session_id" ON "public"."polling_poll_submissions" ("poll_session_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."polling_poll_submissions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."polling_poll_submissions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."post_policies" ("id" bigserial primary key, "post_manually" boolean DEFAULT FALSE NOT NULL, "course_id" bigint CONSTRAINT "fk_rails_46ead4a120" REFERENCES "public"."courses" ("id"), "assignment_id" bigint CONSTRAINT "fk_rails_cf2d119863" REFERENCES "public"."assignments" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "root_account_id" bigint CONSTRAINT "fk_rails_9ba9a47075" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_post_policies_on_course_id" ON "public"."post_policies" ("course_id");
CREATE INDEX "index_post_policies_on_assignment_id" ON "public"."post_policies" ("assignment_id");
CREATE UNIQUE INDEX "index_post_policies_on_course_id_and_assignment_id" ON "public"."post_policies" ("course_id", "assignment_id");
CREATE INDEX "index_post_policies_on_root_account_id" ON "public"."post_policies" ("root_account_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."post_policies" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."post_policies" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."profiles" ("id" bigserial primary key, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_1c415318fc" REFERENCES "public"."accounts" ("id"), "context_type" character varying(255) NOT NULL, "context_id" bigint NOT NULL, "title" character varying(255), "path" character varying(255), "description" text, "data" text, "visibility" character varying(255), "position" integer);
CREATE UNIQUE INDEX "index_profiles_on_context_type_and_context_id" ON "public"."profiles" ("context_type", "context_id");
CREATE UNIQUE INDEX "index_profiles_on_root_account_id_and_path" ON "public"."profiles" ("root_account_id", "path");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."profiles" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."profiles" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."progresses" ("id" bigserial primary key, "context_id" bigint NOT NULL, "context_type" character varying(255) NOT NULL, "user_id" bigint, "tag" character varying(255) NOT NULL, "completion" float, "delayed_job_id" character varying(255), "workflow_state" character varying(255) NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "message" text, "cache_key_context" character varying(255), "results" text);
CREATE INDEX "index_progresses_on_context_id_and_context_type" ON "public"."progresses" ("context_id", "context_type");
CREATE INDEX "index_queued_progresses_on_delayed_job_id" ON "public"."progresses" ("delayed_job_id") WHERE workflow_state='queued';
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."progresses" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."progresses" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."pseudonyms" ("id" bigserial primary key, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_9b98a5d814" REFERENCES "public"."users" ("id"), "account_id" bigint NOT NULL CONSTRAINT "fk_rails_0f9b2ab873" REFERENCES "public"."accounts" ("id"), "workflow_state" character varying(255) NOT NULL, "unique_id" character varying(255) NOT NULL, "crypted_password" character varying(255) NOT NULL, "password_salt" character varying(255) NOT NULL, "persistence_token" character varying(255) NOT NULL, "single_access_token" character varying(255) NOT NULL, "perishable_token" character varying(255) NOT NULL, "login_count" integer DEFAULT 0 NOT NULL, "failed_login_count" integer DEFAULT 0 NOT NULL, "last_request_at" timestamp, "last_login_at" timestamp, "current_login_at" timestamp, "last_login_ip" character varying(255), "current_login_ip" character varying(255), "reset_password_token" character varying(255) DEFAULT '' NOT NULL, "position" integer, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "password_auto_generated" boolean, "deleted_at" timestamp, "sis_batch_id" bigint CONSTRAINT "fk_rails_aabcbf9874" REFERENCES "public"."sis_batches" ("id"), "sis_user_id" character varying(255), "sis_ssha" character varying(255), "communication_channel_id" bigint, "sis_communication_channel_id" bigint, "stuck_sis_fields" text, "integration_id" character varying(255), "authentication_provider_id" bigint CONSTRAINT "fk_rails_587e86bf60" REFERENCES "public"."authentication_providers" ("id"), "declared_user_type" character varying(255), "unique_ids" jsonb DEFAULT '{}' NOT NULL, "unique_id_normalized" character varying(255) NOT NULL);
CREATE INDEX "index_pseudonyms_on_user_id" ON "public"."pseudonyms" ("user_id");
CREATE INDEX "index_pseudonyms_on_persistence_token" ON "public"."pseudonyms" ("persistence_token");
CREATE INDEX "index_pseudonyms_on_single_access_token" ON "public"."pseudonyms" ("single_access_token");
CREATE INDEX "index_pseudonyms_on_sis_batch_id" ON "public"."pseudonyms" ("sis_batch_id") WHERE sis_batch_id IS NOT NULL;
CREATE INDEX "index_pseudonyms_on_sis_communication_channel_id" ON "public"."pseudonyms" ("sis_communication_channel_id");
CREATE INDEX "index_pseudonyms_on_authentication_provider_id" ON "public"."pseudonyms" ("authentication_provider_id") WHERE authentication_provider_id IS NOT NULL;
CREATE UNIQUE INDEX "index_pseudonyms_replica_identity" ON "public"."pseudonyms" ("account_id", "id");
CREATE INDEX "index_gin_trgm_pseudonyms_sis_user_id" ON "public"."pseudonyms" USING gin (lower(sis_user_id) public.gin_trgm_ops);
CREATE INDEX "index_gin_trgm_pseudonyms_unique_id" ON "public"."pseudonyms" USING gin (lower(unique_id) public.gin_trgm_ops);
CREATE INDEX "index_gin_trgm_pseudonyms_integration_id" ON "public"."pseudonyms" USING gin (lower(integration_id) public.gin_trgm_ops);
CREATE UNIQUE INDEX "index_pseudonyms_on_sis_user_id_and_account_id" ON "public"."pseudonyms" ("sis_user_id", "account_id") WHERE sis_user_id IS NOT NULL;
CREATE UNIQUE INDEX "index_pseudonyms_on_integration_id" ON "public"."pseudonyms" ("integration_id", "account_id") WHERE integration_id IS NOT NULL;
CREATE INDEX "index_pseudonyms_on_unique_id_and_account_id_old" ON "public"."pseudonyms" (LOWER(unique_id), account_id);
CREATE INDEX "index_pseudonyms_on_unique_id_and_account_id" ON "public"."pseudonyms" ("unique_id_normalized", "account_id");
CREATE UNIQUE INDEX "index_pseudonyms_unique_without_auth_provider" ON "public"."pseudonyms" ("unique_id_normalized", "account_id") WHERE workflow_state IN ('active', 'suspended') AND authentication_provider_id IS NULL;
CREATE UNIQUE INDEX "index_pseudonyms_unique" ON "public"."pseudonyms" ("unique_id_normalized", "account_id", "authentication_provider_id") WHERE workflow_state IN ('active', 'suspended');
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."pseudonyms" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."pseudonyms" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE FUNCTION "public"."pseudonyms_before_insert_or_update_enforce_unique_across_auth_providers__tr_fn"()
RETURNS trigger AS $$
DECLARE
  auth_type TEXT;
BEGIN
  IF (OLD.authentication_provider_id IS DISTINCT FROM NEW.authentication_provider_id OR
      OLD.unique_id_normalized IS DISTINCT FROM NEW.unique_id_normalized OR
      OLD.account_id IS DISTINCT FROM NEW.account_id OR
      OLD.workflow_state IS DISTINCT FROM NEW.workflow_state) AND
      NEW.workflow_state <> 'deleted' THEN
    IF NEW.authentication_provider_id IS NOT NULL THEN
      SELECT ap.auth_type
      INTO auth_type
      FROM authentication_providers ap
      WHERE ap.id = NEW.authentication_provider_id;
    ELSE
      auth_type := NULL;
    END IF;

    IF auth_type IN ('cas', 'saml', 'canvas', 'ldap') THEN
      IF EXISTS (
        SELECT 1
        FROM pseudonyms p
        WHERE p.unique_id_normalized = NEW.unique_id_normalized
          AND p.account_id = NEW.account_id
          AND p.workflow_state <> 'deleted'
          AND p.authentication_provider_id IS NULL
          AND p.id <> NEW.id
      ) THEN
        RAISE EXCEPTION 'duplicate unique_id_normalized found against unassociated pseudonyms'
        USING ERRCODE = '23505',
        DETAIL = format('Key (unique_id_normalized, account_id)=(%s, %s) already exists.', NEW.unique_id_normalized, NEW.account_id);
      END IF;
    ELSIF auth_type IS NULL THEN
      IF EXISTS (
        SELECT 1
        FROM pseudonyms p
        JOIN authentication_providers ap ON ap.id = p.authentication_provider_id
        WHERE p.unique_id_normalized = NEW.unique_id_normalized
          AND p.account_id = NEW.account_id
          AND p.workflow_state <> 'deleted'
          AND ap.auth_type IN ('cas', 'saml', 'canvas', 'ldap')
          AND p.id <> NEW.id
      ) THEN
        RAISE EXCEPTION 'duplicate unique_id_normalized found for unassociated pseudonym'
        USING ERRCODE = '23505',
        DETAIL = format('Key (unique_id_normalized, account_id)=(%s, %s) already exists.', NEW.unique_id_normalized, NEW.account_id);
      END IF;
    END IF;
  END IF;

  RETURN NEW;
END;
$$ LANGUAGE plpgsql SET search_path TO public;
CREATE TRIGGER pseudonyms_before_insert_or_update_enforce_unique_across_auth_providers__tr BEFORE INSERT OR UPDATE ON "public"."pseudonyms" FOR EACH ROW EXECUTE PROCEDURE "public"."pseudonyms_before_insert_or_update_enforce_unique_across_auth_providers__tr_fn"();
CREATE TABLE "public"."purgatories" ("id" bigserial primary key, "attachment_id" bigint NOT NULL CONSTRAINT "fk_rails_c906487417" REFERENCES "public"."attachments" ("id"), "deleted_by_user_id" bigint CONSTRAINT "fk_rails_d1f5462acf" REFERENCES "public"."users" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "workflow_state" character varying DEFAULT 'active' NOT NULL, "old_filename" character varying NOT NULL, "old_display_name" character varying(255), "old_content_type" character varying(255), "new_instfs_uuid" character varying, "old_file_state" character varying, "old_workflow_state" character varying);
CREATE UNIQUE INDEX "index_purgatories_on_attachment_id" ON "public"."purgatories" ("attachment_id");
CREATE INDEX "index_purgatories_on_deleted_by_user_id" ON "public"."purgatories" ("deleted_by_user_id");
CREATE INDEX "index_purgatories_on_workflow_state" ON "public"."purgatories" ("workflow_state");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."purgatories" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."purgatories" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."quizzes" ("id" bigserial primary key, "title" character varying(255), "description" text, "quiz_data" text, "points_possible" float, "context_id" bigint NOT NULL, "context_type" character varying(255) NOT NULL, "assignment_id" bigint CONSTRAINT "fk_rails_9f9beaf05c" REFERENCES "public"."assignments" ("id"), "workflow_state" character varying(255) NOT NULL, "shuffle_answers" boolean DEFAULT FALSE NOT NULL, "show_correct_answers" boolean DEFAULT TRUE NOT NULL, "time_limit" integer, "allowed_attempts" integer, "scoring_policy" character varying(255), "quiz_type" character varying(255), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "lock_at" timestamp, "unlock_at" timestamp, "deleted_at" timestamp, "could_be_locked" boolean DEFAULT FALSE NOT NULL, "cloned_item_id" bigint CONSTRAINT "fk_rails_c8bbad8938" REFERENCES "public"."cloned_items" ("id"), "access_code" character varying(255), "migration_id" character varying(255), "unpublished_question_count" integer DEFAULT 0, "due_at" timestamp, "question_count" integer, "last_assignment_id" bigint, "published_at" timestamp, "last_edited_at" timestamp, "anonymous_submissions" boolean DEFAULT FALSE NOT NULL, "assignment_group_id" bigint, "hide_results" character varying(255), "ip_filter" character varying(255), "require_lockdown_browser" boolean DEFAULT FALSE NOT NULL, "require_lockdown_browser_for_results" boolean DEFAULT FALSE NOT NULL, "one_question_at_a_time" boolean DEFAULT FALSE NOT NULL, "cant_go_back" boolean DEFAULT FALSE NOT NULL, "show_correct_answers_at" timestamp, "hide_correct_answers_at" timestamp, "require_lockdown_browser_monitor" boolean DEFAULT FALSE NOT NULL, "lockdown_browser_monitor_data" text, "only_visible_to_overrides" boolean DEFAULT FALSE NOT NULL, "one_time_results" boolean DEFAULT FALSE NOT NULL, "show_correct_answers_last_attempt" boolean DEFAULT FALSE NOT NULL, "root_account_id" bigint CONSTRAINT "fk_rails_f8f315b8f7" REFERENCES "public"."accounts" ("id"), "disable_timer_autosubmission" boolean DEFAULT FALSE NOT NULL);
CREATE UNIQUE INDEX "index_quizzes_on_assignment_id" ON "public"."quizzes" ("assignment_id");
CREATE INDEX "index_quizzes_on_cloned_item_id" ON "public"."quizzes" ("cloned_item_id") WHERE cloned_item_id IS NOT NULL;
CREATE INDEX "index_quizzes_on_root_account_id" ON "public"."quizzes" ("root_account_id");
CREATE INDEX "index_quizzes_on_context_id_and_context_type" ON "public"."quizzes" ("context_id", "context_type");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."quizzes" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."quizzes" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."quiz_groups" ("id" bigserial primary key, "quiz_id" bigint NOT NULL, "name" character varying(255), "pick_count" integer, "question_points" float, "position" integer, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "migration_id" character varying(255), "assessment_question_bank_id" bigint, "root_account_id" bigint CONSTRAINT "fk_rails_66e04b1c22" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_quiz_groups_on_quiz_id" ON "public"."quiz_groups" ("quiz_id");
CREATE INDEX "index_quiz_groups_on_root_account_id" ON "public"."quiz_groups" ("root_account_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."quiz_groups" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."quiz_groups" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."quiz_migration_alerts" ("id" bigserial primary key, "migration_type" character varying, "migration_id" bigint, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_40e00cb2a9" REFERENCES "public"."users" ("id"), "course_id" bigint NOT NULL CONSTRAINT "fk_rails_df86859617" REFERENCES "public"."courses" ("id"), "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL);
CREATE INDEX "index_quiz_migration_alerts_on_user_id" ON "public"."quiz_migration_alerts" ("user_id");
CREATE INDEX "index_quiz_migration_alerts_on_course_id" ON "public"."quiz_migration_alerts" ("course_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."quiz_migration_alerts" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."quiz_migration_alerts" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."quiz_questions" ("id" bigserial primary key, "quiz_id" bigint, "quiz_group_id" bigint, "assessment_question_id" bigint, "question_data" text, "assessment_question_version" integer, "position" integer, "created_at" timestamp, "updated_at" timestamp, "migration_id" character varying(255), "workflow_state" character varying(255), "duplicate_index" integer, "root_account_id" bigint);
CREATE INDEX "quiz_questions_quiz_group_id" ON "public"."quiz_questions" ("quiz_group_id");
CREATE INDEX "index_quiz_questions_on_assessment_question_id" ON "public"."quiz_questions" ("assessment_question_id") WHERE assessment_question_id IS NOT NULL;
CREATE INDEX "index_quiz_questions_on_root_account_id" ON "public"."quiz_questions" ("root_account_id");
CREATE INDEX "idx_qqs_on_quiz_and_aq_ids" ON "public"."quiz_questions" ("quiz_id", "assessment_question_id");
CREATE UNIQUE INDEX "index_generated_quiz_questions" ON "public"."quiz_questions" ("assessment_question_id", "quiz_group_id", "duplicate_index") WHERE assessment_question_id IS NOT NULL AND quiz_group_id IS NOT NULL AND workflow_state='generated';
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."quiz_questions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."quiz_questions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."quiz_regrades" ("id" bigserial primary key, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_8116556edd" REFERENCES "public"."users" ("id"), "quiz_id" bigint NOT NULL CONSTRAINT "fk_rails_4cf8b252f4" REFERENCES "public"."quizzes" ("id"), "quiz_version" integer NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE INDEX "index_quiz_regrades_on_user_id" ON "public"."quiz_regrades" ("user_id");
CREATE UNIQUE INDEX "index_quiz_regrades_on_quiz_id_and_quiz_version" ON "public"."quiz_regrades" ("quiz_id", "quiz_version");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."quiz_regrades" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."quiz_regrades" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."quiz_question_regrades" ("id" bigserial primary key, "quiz_regrade_id" bigint NOT NULL CONSTRAINT "fk_rails_f7834fb23d" REFERENCES "public"."quiz_regrades" ("id"), "quiz_question_id" bigint NOT NULL CONSTRAINT "fk_rails_e6cc08d5f1" REFERENCES "public"."quiz_questions" ("id"), "regrade_option" character varying(255) NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE INDEX "index_qqr_on_qq_id" ON "public"."quiz_question_regrades" ("quiz_question_id");
CREATE UNIQUE INDEX "index_qqr_on_qr_id_and_qq_id" ON "public"."quiz_question_regrades" ("quiz_regrade_id", "quiz_question_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."quiz_question_regrades" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."quiz_question_regrades" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."quiz_regrade_runs" ("id" bigserial primary key, "quiz_regrade_id" bigint NOT NULL CONSTRAINT "fk_rails_e7282f482b" REFERENCES "public"."quiz_regrades" ("id"), "started_at" timestamp, "finished_at" timestamp, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE INDEX "index_quiz_regrade_runs_on_quiz_regrade_id" ON "public"."quiz_regrade_runs" ("quiz_regrade_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."quiz_regrade_runs" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."quiz_regrade_runs" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."quiz_statistics" ("id" bigserial primary key, "quiz_id" bigint CONSTRAINT "fk_rails_4e39b123dd" REFERENCES "public"."quizzes" ("id"), "includes_all_versions" boolean, "anonymous" boolean, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "report_type" character varying(255), "includes_sis_ids" boolean);
CREATE INDEX "index_quiz_statistics_on_quiz_id_and_report_type" ON "public"."quiz_statistics" ("quiz_id", "report_type");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."quiz_statistics" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."quiz_statistics" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."quiz_submissions" ("id" bigserial primary key, "quiz_id" bigint NOT NULL CONSTRAINT "fk_rails_473863d022" REFERENCES "public"."quizzes" ("id"), "quiz_version" integer, "user_id" bigint CONSTRAINT "fk_rails_04850db4b4" REFERENCES "public"."users" ("id") DEFERRABLE INITIALLY IMMEDIATE, "submission_data" text, "submission_id" bigint, "score" float, "kept_score" float, "quiz_data" text, "started_at" timestamp, "end_at" timestamp, "finished_at" timestamp, "attempt" integer, "workflow_state" character varying(255) NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "fudge_points" integer DEFAULT 0, "quiz_points_possible" float, "extra_attempts" integer, "temporary_user_code" character varying(255), "extra_time" integer, "manually_unlocked" boolean, "manually_scored" boolean, "validation_token" character varying(255), "score_before_regrade" float, "was_preview" boolean, "has_seen_results" boolean, "question_references_fixed" boolean, "root_account_id" bigint CONSTRAINT "fk_rails_03c29046c1" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_quiz_submissions_on_user_id" ON "public"."quiz_submissions" ("user_id");
CREATE INDEX "index_quiz_submissions_on_submission_id" ON "public"."quiz_submissions" ("submission_id");
CREATE INDEX "index_quiz_submissions_on_temporary_user_code" ON "public"."quiz_submissions" ("temporary_user_code");
CREATE INDEX "index_quiz_submissions_on_root_account_id" ON "public"."quiz_submissions" ("root_account_id");
CREATE UNIQUE INDEX "index_quiz_submissions_on_quiz_id_and_user_id" ON "public"."quiz_submissions" ("quiz_id", "user_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."quiz_submissions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."quiz_submissions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
ALTER TABLE "public"."quiz_submissions" ALTER COLUMN "fudge_points" TYPE float;
CREATE TABLE "public"."quiz_submission_events" ("id" bigserial primary key, "attempt" integer NOT NULL, "event_type" character varying(255) NOT NULL, "quiz_submission_id" bigint NOT NULL CONSTRAINT "fk_rails_2d873134e2" REFERENCES "public"."quiz_submissions" ("id"), "event_data" text, "created_at" timestamp NOT NULL, "client_timestamp" timestamp, "root_account_id" bigint CONSTRAINT "fk_rails_63fa6e527e" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_quiz_submission_events_on_created_at" ON "public"."quiz_submission_events" ("created_at");
CREATE INDEX "index_quiz_submission_events_on_root_account_id" ON "public"."quiz_submission_events" ("root_account_id");
CREATE INDEX "event_predecessor_locator_index" ON "public"."quiz_submission_events" ("quiz_submission_id", "attempt", "created_at");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."quiz_submission_events" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."quiz_submission_events" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."quiz_submission_snapshots" ("id" bigserial primary key, "quiz_submission_id" bigint, "attempt" integer, "data" text, "created_at" timestamp, "updated_at" timestamp);
CREATE INDEX "index_quiz_submission_snapshots_on_quiz_submission_id" ON "public"."quiz_submission_snapshots" ("quiz_submission_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."quiz_submission_snapshots" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."quiz_submission_snapshots" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."report_snapshots" ("id" bigserial primary key, "report_type" character varying(255), "data" text, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "account_id" bigint CONSTRAINT "fk_rails_983ad88e61" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_report_snapshots_on_account_id" ON "public"."report_snapshots" ("account_id") WHERE account_id IS NOT NULL;
CREATE INDEX "index_on_report_snapshots" ON "public"."report_snapshots" ("report_type", "account_id", "created_at");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."report_snapshots" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."report_snapshots" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."roles" ("id" bigserial primary key, "name" character varying(255) NOT NULL, "base_role_type" character varying(255) NOT NULL, "account_id" bigint CONSTRAINT "fk_rails_7c71253d78" REFERENCES "public"."accounts" ("id"), "workflow_state" character varying(255) NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "deleted_at" timestamp, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_7d4ded04e1" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_roles_on_name" ON "public"."roles" ("name");
CREATE INDEX "index_roles_on_account_id" ON "public"."roles" ("account_id");
CREATE UNIQUE INDEX "index_roles_replica_identity" ON "public"."roles" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_roles_unique_account_name_where_active" ON "public"."roles" ("account_id", "name") WHERE workflow_state = 'active';
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."roles" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."roles" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."role_overrides" ("id" bigserial primary key, "permission" character varying(255), "enabled" boolean DEFAULT TRUE NOT NULL, "locked" boolean DEFAULT FALSE NOT NULL, "context_id" bigint NOT NULL CONSTRAINT "fk_rails_8571d0f354" REFERENCES "public"."accounts" ("id"), "context_type" character varying(255) NOT NULL, "created_at" timestamp, "updated_at" timestamp, "applies_to_self" boolean DEFAULT TRUE NOT NULL, "applies_to_descendants" boolean DEFAULT TRUE NOT NULL, "role_id" bigint NOT NULL CONSTRAINT "fk_rails_4412996802" REFERENCES "public"."roles" ("id"), "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_ed57234287" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_role_overrides_on_role_id" ON "public"."role_overrides" ("role_id");
CREATE UNIQUE INDEX "index_role_overrides_replica_identity" ON "public"."role_overrides" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_role_overrides_on_context_role_permission" ON "public"."role_overrides" ("context_id", "context_type", "role_id", "permission");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."role_overrides" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."role_overrides" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."rubrics" ("id" bigserial primary key, "user_id" bigint CONSTRAINT "fk_rails_b5b6f45923" REFERENCES "public"."users" ("id"), "rubric_id" bigint CONSTRAINT "fk_rails_aa80454086" REFERENCES "public"."rubrics" ("id"), "context_id" bigint NOT NULL, "context_type" character varying(255) NOT NULL, "data" text, "points_possible" float, "title" character varying(255), "description" text, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "reusable" boolean DEFAULT FALSE, "public" boolean DEFAULT FALSE, "read_only" boolean DEFAULT FALSE, "association_count" integer DEFAULT 0, "free_form_criterion_comments" boolean, "context_code" character varying(255), "migration_id" character varying(255), "hide_score_total" boolean, "workflow_state" character varying(255) DEFAULT 'active' NOT NULL, "root_account_id" bigint CONSTRAINT "fk_rails_232b21215a" REFERENCES "public"."accounts" ("id"), "hide_points" boolean DEFAULT FALSE NOT NULL, "rating_order" character varying DEFAULT 'descending' NOT NULL, "button_display" character varying DEFAULT 'numeric' NOT NULL, "rubric_imports_id" bigint, CONSTRAINT chk_rating_order_enum CHECK (rating_order IN ('descending', 'ascending')), CONSTRAINT chk_button_display_enum CHECK (button_display IN ('numeric', 'emoji', 'letter', 'points')));
CREATE INDEX "index_rubrics_on_user_id" ON "public"."rubrics" ("user_id");
CREATE INDEX "index_rubrics_on_rubric_id" ON "public"."rubrics" ("rubric_id") WHERE rubric_id IS NOT NULL;
CREATE INDEX "index_rubrics_on_root_account_id" ON "public"."rubrics" ("root_account_id");
CREATE INDEX "index_rubrics_on_rubric_imports_id" ON "public"."rubrics" ("rubric_imports_id");
CREATE INDEX "index_rubrics_on_context_id_and_context_type" ON "public"."rubrics" ("context_id", "context_type");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."rubrics" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."rubrics" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."rubric_associations" ("id" bigserial primary key, "rubric_id" bigint NOT NULL CONSTRAINT "fk_rails_9e5239a751" REFERENCES "public"."rubrics" ("id"), "association_id" bigint NOT NULL, "association_type" character varying(255) NOT NULL, "use_for_grading" boolean, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "title" character varying(255), "summary_data" text, "purpose" character varying(255) NOT NULL, "url" character varying(255), "context_id" bigint NOT NULL, "context_type" character varying(255) NOT NULL, "hide_score_total" boolean, "bookmarked" boolean DEFAULT TRUE, "context_code" character varying(255), "hide_points" boolean DEFAULT FALSE, "hide_outcome_results" boolean DEFAULT FALSE, "root_account_id" bigint, "workflow_state" character varying DEFAULT 'active' NOT NULL);
CREATE INDEX "index_rubric_associations_on_rubric_id" ON "public"."rubric_associations" ("rubric_id");
CREATE INDEX "index_rubric_associations_on_context_code" ON "public"."rubric_associations" ("context_code");
CREATE INDEX "index_rubric_associations_on_root_account_id" ON "public"."rubric_associations" ("root_account_id");
CREATE INDEX "index_rubric_associations_on_aid_and_atype" ON "public"."rubric_associations" ("association_id", "association_type");
CREATE INDEX "index_rubric_associations_on_context_id_and_context_type" ON "public"."rubric_associations" ("context_id", "context_type");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."rubric_associations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."rubric_associations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."rubric_assessments" ("id" bigserial primary key, "user_id" bigint CONSTRAINT "fk_rails_cbe6352121" REFERENCES "public"."users" ("id"), "rubric_id" bigint NOT NULL CONSTRAINT "fk_rails_eadf99bbb0" REFERENCES "public"."rubrics" ("id"), "rubric_association_id" bigint CONSTRAINT "fk_rails_d38b350cb8" REFERENCES "public"."rubric_associations" ("id"), "score" float, "data" text, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "artifact_id" bigint NOT NULL, "artifact_type" character varying(255) NOT NULL, "assessment_type" character varying(255) NOT NULL, "assessor_id" bigint CONSTRAINT "fk_rails_a502a63cbe" REFERENCES "public"."users" ("id"), "artifact_attempt" integer, "hide_points" boolean DEFAULT FALSE NOT NULL, "root_account_id" bigint CONSTRAINT "fk_rails_2d2687def1" REFERENCES "public"."accounts" ("id"), "rubric_assessment_imports_id" bigint);
CREATE INDEX "index_rubric_assessments_on_user_id" ON "public"."rubric_assessments" ("user_id");
CREATE INDEX "index_rubric_assessments_on_rubric_id" ON "public"."rubric_assessments" ("rubric_id");
CREATE INDEX "index_rubric_assessments_on_rubric_association_id" ON "public"."rubric_assessments" ("rubric_association_id");
CREATE INDEX "index_rubric_assessments_on_assessor_id" ON "public"."rubric_assessments" ("assessor_id");
CREATE INDEX "index_rubric_assessments_on_root_account_id" ON "public"."rubric_assessments" ("root_account_id");
CREATE INDEX "index_rubric_assessments_on_rubric_assessment_imports_id" ON "public"."rubric_assessments" ("rubric_assessment_imports_id");
CREATE INDEX "index_rubric_assessments_on_artifact_id_and_artifact_type" ON "public"."rubric_assessments" ("artifact_id", "artifact_type");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."rubric_assessments" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."rubric_assessments" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."rubric_assessment_imports" ("id" bigserial primary key, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_25ec605732" REFERENCES "public"."accounts" ("id"), "workflow_state" character varying NOT NULL, "user_id" bigint CONSTRAINT "fk_rails_29a6767c27" REFERENCES "public"."users" ("id"), "assignment_id" bigint CONSTRAINT "fk_rails_871554ec2b" REFERENCES "public"."assignments" ("id"), "attachment_id" bigint CONSTRAINT "fk_rails_1ec24dc724" REFERENCES "public"."attachments" ("id"), "course_id" bigint CONSTRAINT "fk_rails_28198d8090" REFERENCES "public"."courses" ("id"), "progress" integer DEFAULT 0 NOT NULL, "error_count" integer DEFAULT 0 NOT NULL, "error_data" json, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL);
CREATE INDEX "index_rubric_assessment_imports_on_user_id" ON "public"."rubric_assessment_imports" ("user_id");
CREATE INDEX "index_rubric_assessment_imports_on_assignment_id" ON "public"."rubric_assessment_imports" ("assignment_id");
CREATE INDEX "index_rubric_assessment_imports_on_attachment_id" ON "public"."rubric_assessment_imports" ("attachment_id");
CREATE INDEX "index_rubric_assessment_imports_on_course_id" ON "public"."rubric_assessment_imports" ("course_id");
CREATE UNIQUE INDEX "index_rubric_assessment_imports_replica_identity" ON "public"."rubric_assessment_imports" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."rubric_assessment_imports" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."rubric_assessment_imports" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."rubric_criteria" ("id" bigserial primary key, "rubric_id" bigint NOT NULL CONSTRAINT "fk_rails_928a6c6d8c" REFERENCES "public"."rubrics" ("id"), "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_f062da785f" REFERENCES "public"."accounts" ("id"), "description" text, "long_description" text, "order" integer NOT NULL, "points" decimal NOT NULL, "criterion_use_range" boolean DEFAULT FALSE NOT NULL, "learning_outcome_id" bigint CONSTRAINT "fk_rails_7cf7c45a27" REFERENCES "public"."learning_outcomes" ("id"), "mastery_points" decimal, "ignore_for_scoring" boolean DEFAULT FALSE NOT NULL, "workflow_state" character varying(255) DEFAULT 'active' NOT NULL, "created_by_id" bigint NOT NULL CONSTRAINT "fk_rails_92ad703662" REFERENCES "public"."users" ("id"), "deleted_by_id" bigint CONSTRAINT "fk_rails_8c9ef923f7" REFERENCES "public"."users" ("id"), "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL);
CREATE INDEX "index_rubric_criteria_on_rubric_id" ON "public"."rubric_criteria" ("rubric_id");
CREATE INDEX "index_rubric_criteria_on_learning_outcome_id" ON "public"."rubric_criteria" ("learning_outcome_id");
CREATE INDEX "index_rubric_criteria_on_created_by_id" ON "public"."rubric_criteria" ("created_by_id");
CREATE INDEX "index_rubric_criteria_on_deleted_by_id" ON "public"."rubric_criteria" ("deleted_by_id");
CREATE UNIQUE INDEX "index_rubric_criteria_replica_identity" ON "public"."rubric_criteria" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."rubric_criteria" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."rubric_criteria" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."rubric_imports" ("id" bigserial primary key, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_b8ef59b172" REFERENCES "public"."accounts" ("id"), "workflow_state" character varying NOT NULL, "user_id" bigint CONSTRAINT "fk_rails_b681c23382" REFERENCES "public"."users" ("id"), "attachment_id" bigint CONSTRAINT "fk_rails_89e421a9cf" REFERENCES "public"."attachments" ("id"), "progress" integer DEFAULT 0 NOT NULL, "error_count" integer DEFAULT 0 NOT NULL, "error_data" json, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, "account_id" bigint CONSTRAINT "fk_rails_2f6e31834f" REFERENCES "public"."accounts" ("id"), "course_id" bigint CONSTRAINT "fk_rails_8188d0686f" REFERENCES "public"."courses" ("id"), CONSTRAINT chk_require_context CHECK (((account_id IS NOT NULL)::int + (course_id IS NOT NULL)::int) = 1));
CREATE INDEX "index_rubric_imports_on_user_id" ON "public"."rubric_imports" ("user_id");
CREATE INDEX "index_rubric_imports_on_attachment_id" ON "public"."rubric_imports" ("attachment_id");
CREATE INDEX "index_rubric_imports_on_account_id" ON "public"."rubric_imports" ("account_id") WHERE account_id IS NOT NULL;
CREATE INDEX "index_rubric_imports_on_course_id" ON "public"."rubric_imports" ("course_id") WHERE course_id IS NOT NULL;
CREATE UNIQUE INDEX "index_rubric_imports_replica_identity" ON "public"."rubric_imports" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."rubric_imports" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."rubric_imports" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."scheduled_posts" ("id" bigserial primary key, "post_comments_at" timestamp NOT NULL, "post_comments_ran_at" timestamp, "post_grades_at" timestamp NOT NULL, "post_grades_ran_at" timestamp, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_1f53366e04" REFERENCES "public"."accounts" ("id"), "post_policy_id" bigint NOT NULL CONSTRAINT "fk_rails_74470e2f4b" REFERENCES "public"."post_policies" ("id") ON DELETE CASCADE, "assignment_id" bigint NOT NULL CONSTRAINT "fk_rails_16b2529201" REFERENCES "public"."assignments" ("id") ON DELETE CASCADE, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL);
CREATE UNIQUE INDEX "index_scheduled_posts_on_post_policy_id" ON "public"."scheduled_posts" ("post_policy_id");
CREATE UNIQUE INDEX "index_scheduled_posts_on_assignment_id" ON "public"."scheduled_posts" ("assignment_id");
CREATE UNIQUE INDEX "index_scheduled_posts_replica_identity" ON "public"."scheduled_posts" ("root_account_id", "id");
CREATE INDEX "index_scheduled_posts_on_pending_comments" ON "public"."scheduled_posts" ("post_comments_at", "post_comments_ran_at");
CREATE INDEX "index_scheduled_posts_on_pending_grades" ON "public"."scheduled_posts" ("post_grades_at", "post_grades_ran_at");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."scheduled_posts" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."scheduled_posts" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."scheduled_smart_alerts" ("id" bigserial primary key, "context_type" character varying NOT NULL, "alert_type" character varying NOT NULL, "context_id" bigint NOT NULL, "due_at" timestamp NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_60f3ba4c90" REFERENCES "public"."accounts" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE INDEX "index_scheduled_smart_alerts_on_due_at" ON "public"."scheduled_smart_alerts" ("due_at");
CREATE INDEX "index_scheduled_smart_alerts_on_root_account_id" ON "public"."scheduled_smart_alerts" ("root_account_id");
CREATE INDEX "index_unique_scheduled_smart_alert" ON "public"."scheduled_smart_alerts" ("context_type", "context_id", "alert_type", "root_account_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."scheduled_smart_alerts" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."scheduled_smart_alerts" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."scores" ("id" bigserial primary key, "enrollment_id" bigint NOT NULL CONSTRAINT "fk_rails_a8b66a0a6e" REFERENCES "public"."enrollments" ("id"), "grading_period_id" bigint CONSTRAINT "fk_rails_baf45f32a0" REFERENCES "public"."grading_periods" ("id"), "workflow_state" character varying(255) DEFAULT 'active' NOT NULL, "current_score" float, "final_score" float, "created_at" timestamp, "updated_at" timestamp, "assignment_group_id" bigint, "course_score" boolean DEFAULT FALSE NOT NULL, "unposted_current_score" float, "unposted_final_score" float, "current_points" float, "unposted_current_points" float, "final_points" float, "unposted_final_points" float, "override_score" float, "root_account_id" bigint CONSTRAINT "fk_rails_933d6ed393" REFERENCES "public"."accounts" ("id"), "custom_grade_status_id" bigint CONSTRAINT "fk_rails_6538b6f2d3" REFERENCES "public"."custom_grade_statuses" ("id"));
CREATE INDEX "index_enrollment_scores" ON "public"."scores" ("enrollment_id");
CREATE INDEX "index_scores_on_grading_period_id" ON "public"."scores" ("grading_period_id") WHERE grading_period_id IS NOT NULL;
CREATE INDEX "index_scores_on_assignment_group_id" ON "public"."scores" ("assignment_group_id");
CREATE INDEX "index_scores_on_root_account_id" ON "public"."scores" ("root_account_id");
CREATE INDEX "index_scores_on_custom_grade_status_id" ON "public"."scores" ("custom_grade_status_id") WHERE custom_grade_status_id IS NOT NULL;
CREATE UNIQUE INDEX "index_grading_period_scores" ON "public"."scores" ("enrollment_id", "grading_period_id") WHERE grading_period_id IS NOT NULL;
CREATE UNIQUE INDEX "index_assignment_group_scores" ON "public"."scores" ("enrollment_id", "assignment_group_id") WHERE assignment_group_id IS NOT NULL;
CREATE UNIQUE INDEX "index_course_scores" ON "public"."scores" ("enrollment_id") WHERE "course_score";
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."scores" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."scores" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."score_metadata" ("id" bigserial primary key, "score_id" bigint NOT NULL CONSTRAINT "fk_rails_1baeaf2d19" REFERENCES "public"."scores" ("id"), "calculation_details" json DEFAULT '{}' NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "workflow_state" character varying DEFAULT 'active' NOT NULL);
CREATE UNIQUE INDEX "index_score_metadata_on_score_id" ON "public"."score_metadata" ("score_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."score_metadata" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."score_metadata" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."score_statistics" ("id" bigserial primary key, "assignment_id" bigint NOT NULL CONSTRAINT "fk_rails_26cf804e62" REFERENCES "public"."assignments" ("id"), "minimum" float NOT NULL, "maximum" float NOT NULL, "mean" float NOT NULL, "count" integer NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "root_account_id" bigint CONSTRAINT "fk_rails_9a9b28f609" REFERENCES "public"."accounts" ("id"), "lower_q" float, "median" float, "upper_q" float);
CREATE UNIQUE INDEX "index_score_statistics_on_assignment_id" ON "public"."score_statistics" ("assignment_id");
CREATE INDEX "index_score_statistics_on_root_account_id" ON "public"."score_statistics" ("root_account_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."score_statistics" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."score_statistics" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."session_persistence_tokens" ("id" bigserial primary key, "token_salt" character varying(255) NOT NULL, "crypted_token" character varying(255) NOT NULL, "pseudonym_id" bigint NOT NULL CONSTRAINT "fk_rails_fc3a4b8b9e" REFERENCES "public"."pseudonyms" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE INDEX "index_session_persistence_tokens_on_pseudonym_id" ON "public"."session_persistence_tokens" ("pseudonym_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."session_persistence_tokens" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."session_persistence_tokens" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."settings" ("id" bigserial primary key, "name" character varying(255), "value" text, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "secret" boolean DEFAULT FALSE NOT NULL);
CREATE UNIQUE INDEX "index_settings_on_name" ON "public"."settings" ("name");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."settings" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."settings" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."shared_brand_configs" ("id" bigserial primary key, "name" character varying(255), "account_id" bigint CONSTRAINT "fk_rails_3f25f5e6fa" REFERENCES "public"."accounts" ("id"), "brand_config_md5" character varying(32) NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, CONSTRAINT "fk_rails_669597e153" FOREIGN KEY ("brand_config_md5") REFERENCES "public"."brand_configs" ("md5"));
CREATE INDEX "index_shared_brand_configs_on_account_id" ON "public"."shared_brand_configs" ("account_id");
CREATE INDEX "index_shared_brand_configs_on_brand_config_md5" ON "public"."shared_brand_configs" ("brand_config_md5");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."shared_brand_configs" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."shared_brand_configs" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."sis_batch_errors" ("id" bigserial primary key, "sis_batch_id" bigint NOT NULL CONSTRAINT "fk_rails_5b09c1528e" REFERENCES "public"."sis_batches" ("id"), "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_85b0d7c870" REFERENCES "public"."accounts" ("id"), "message" text NOT NULL, "backtrace" text, "file" character varying(255), "failure" boolean DEFAULT FALSE NOT NULL, "row" integer, "created_at" timestamp NOT NULL, "row_info" text);
CREATE INDEX "index_sis_batch_errors_on_sis_batch_id" ON "public"."sis_batch_errors" ("sis_batch_id");
CREATE INDEX "index_sis_batch_errors_on_root_account_id" ON "public"."sis_batch_errors" ("root_account_id");
CREATE INDEX "index_sis_batch_errors_on_created_at" ON "public"."sis_batch_errors" ("created_at");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."sis_batch_errors" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."sis_batch_errors" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."sis_batch_roll_back_data" ("id" bigserial primary key, "sis_batch_id" bigint NOT NULL CONSTRAINT "fk_rails_bfa1493f8a" REFERENCES "public"."sis_batches" ("id"), "context_type" character varying(255) NOT NULL, "context_id" bigint NOT NULL, "previous_workflow_state" character varying(255) NOT NULL, "updated_workflow_state" character varying(255) NOT NULL, "batch_mode_delete" boolean DEFAULT FALSE NOT NULL, "workflow_state" character varying(255) DEFAULT 'active' NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE INDEX "index_sis_batch_roll_back_data_on_sis_batch_id" ON "public"."sis_batch_roll_back_data" ("sis_batch_id");
CREATE INDEX "index_sis_batch_roll_back_data_on_workflow_state" ON "public"."sis_batch_roll_back_data" ("workflow_state");
CREATE INDEX "index_sis_batch_roll_back_context_workflow_states" ON "public"."sis_batch_roll_back_data" ("updated_workflow_state", "previous_workflow_state");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."sis_batch_roll_back_data" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."sis_batch_roll_back_data" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."sis_post_grades_statuses" ("id" bigserial primary key, "course_id" bigint NOT NULL CONSTRAINT "fk_rails_0221897d5f" REFERENCES "public"."courses" ("id"), "course_section_id" bigint CONSTRAINT "fk_rails_07ef291b5d" REFERENCES "public"."course_sections" ("id"), "user_id" bigint CONSTRAINT "fk_rails_870e38a0e6" REFERENCES "public"."users" ("id"), "status" character varying(255) NOT NULL, "message" character varying(255) NOT NULL, "grades_posted_at" timestamp NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE INDEX "index_sis_post_grades_statuses_on_course_id" ON "public"."sis_post_grades_statuses" ("course_id");
CREATE INDEX "index_sis_post_grades_statuses_on_course_section_id" ON "public"."sis_post_grades_statuses" ("course_section_id");
CREATE INDEX "index_sis_post_grades_statuses_on_user_id" ON "public"."sis_post_grades_statuses" ("user_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."sis_post_grades_statuses" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."sis_post_grades_statuses" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."standard_grade_statuses" ("id" bigserial primary key, "color" character varying(7) NOT NULL, "status_name" character varying NOT NULL, "hidden" boolean DEFAULT FALSE NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_3d961b60b0" REFERENCES "public"."accounts" ("id"), "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL);
CREATE UNIQUE INDEX "index_standard_grade_statuses_replica_identity" ON "public"."standard_grade_statuses" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_standard_status_on_name_and_root_account_id" ON "public"."standard_grade_statuses" ("status_name", "root_account_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."standard_grade_statuses" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."standard_grade_statuses" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."stream_items" ("id" bigserial primary key, "data" text NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "context_type" character varying(255), "context_id" bigint, "asset_type" character varying(255) NOT NULL, "asset_id" bigint, "notification_category" character varying(255));
CREATE UNIQUE INDEX "index_stream_items_on_asset_type_and_asset_id" ON "public"."stream_items" ("asset_type", "asset_id");
CREATE INDEX "index_stream_items_on_updated_at" ON "public"."stream_items" ("updated_at");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."stream_items" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."stream_items" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."stream_item_instances" ("id" bigserial primary key, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_75522c5fd3" REFERENCES "public"."users" ("id"), "stream_item_id" bigint NOT NULL, "hidden" boolean DEFAULT FALSE NOT NULL, "workflow_state" character varying(255), "context_type" character varying(255), "context_id" bigint);
CREATE INDEX "index_stream_item_instances_on_stream_item_id" ON "public"."stream_item_instances" ("stream_item_id");
CREATE INDEX "index_stream_item_instances_on_context_type_and_context_id" ON "public"."stream_item_instances" ("context_type", "context_id");
CREATE INDEX "index_stream_item_instances_global" ON "public"."stream_item_instances" ("user_id", "hidden", "id", "stream_item_id");
CREATE UNIQUE INDEX "index_stream_item_instances_on_stream_item_id_and_user_id" ON "public"."stream_item_instances" ("stream_item_id", "user_id");
CREATE INDEX "index_stream_item_instances_on_user_and_context" ON "public"."stream_item_instances" ("user_id", "context_id") WHERE NOT hidden;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."stream_item_instances" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."stream_item_instances" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."submissions" ("id" bigserial primary key, "body" text, "url" character varying(255), "attachment_id" bigint, "grade" character varying(255), "score" float, "submitted_at" timestamp, "assignment_id" bigint NOT NULL CONSTRAINT "fk_rails_61cac0823d" REFERENCES "public"."assignments" ("id"), "user_id" bigint NOT NULL CONSTRAINT "fk_rails_8d85741475" REFERENCES "public"."users" ("id") DEFERRABLE INITIALLY IMMEDIATE, "submission_type" character varying(255), "workflow_state" character varying(255) NOT NULL, "created_at" timestamp, "updated_at" timestamp, "group_id" bigint CONSTRAINT "fk_rails_11ec1c51e8" REFERENCES "public"."groups" ("id"), "attachment_ids" text, "processed" boolean, "grade_matches_current_submission" boolean, "published_score" float, "published_grade" character varying(255), "graded_at" timestamp, "student_entered_score" float, "grader_id" bigint, "media_comment_id" character varying(255), "media_comment_type" character varying(255), "quiz_submission_id" bigint CONSTRAINT "fk_rails_ee2f0735cd" REFERENCES "public"."quiz_submissions" ("id"), "submission_comments_count" integer, "attempt" integer, "media_object_id" bigint CONSTRAINT "fk_rails_5d48b8a034" REFERENCES "public"."media_objects" ("id"), "turnitin_data" text, "cached_due_date" timestamp, "excused" boolean, "graded_anonymously" boolean, "late_policy_status" character varying(16), "points_deducted" decimal(6,2), "grading_period_id" bigint CONSTRAINT "fk_rails_9e3ddda320" REFERENCES "public"."grading_periods" ("id"), "seconds_late_override" bigint, "lti_user_id" character varying, "anonymous_id" character varying(5), "last_comment_at" timestamp, "extra_attempts" integer, "posted_at" timestamp, "cached_quiz_lti" boolean DEFAULT FALSE NOT NULL, "cached_tardiness" character varying(16), "course_id" bigint NOT NULL CONSTRAINT "fk_rails_bcaf91aef8" REFERENCES "public"."courses" ("id"), "root_account_id" bigint CONSTRAINT "fk_rails_f44ff46cd5" REFERENCES "public"."accounts" ("id"), "redo_request" boolean DEFAULT FALSE NOT NULL, "resource_link_lookup_uuid" uuid, "proxy_submitter_id" bigint CONSTRAINT "fk_rails_60b29f2fd7" REFERENCES "public"."users" ("id"), "custom_grade_status_id" bigint CONSTRAINT "fk_rails_b470f1112d" REFERENCES "public"."custom_grade_statuses" ("id"), "sticker" character varying(255), "body_word_count" integer, "lti_id" character varying(255), "real_submitter_id" bigint CONSTRAINT "fk_rails_9710064587" REFERENCES "public"."users" ("id") ON DELETE SET NULL, "posted_comments_at" timestamp(6));
CREATE INDEX "index_submissions_on_submitted_at" ON "public"."submissions" ("submitted_at");
CREATE INDEX "index_submissions_on_group_id" ON "public"."submissions" ("group_id") WHERE group_id IS NOT NULL;
CREATE INDEX "index_submissions_on_graded_at" ON "public"."submissions" USING brin ("graded_at");
CREATE INDEX "index_submissions_on_quiz_submission_id" ON "public"."submissions" ("quiz_submission_id") WHERE quiz_submission_id IS NOT NULL;
CREATE INDEX "index_submissions_on_media_object_id" ON "public"."submissions" ("media_object_id") WHERE media_object_id IS NOT NULL;
CREATE INDEX "index_submissions_on_cached_due_date" ON "public"."submissions" ("cached_due_date");
CREATE INDEX "index_submissions_on_late_policy_status" ON "public"."submissions" ("late_policy_status") WHERE workflow_state<>'deleted' AND late_policy_status IS NOT NULL;
CREATE INDEX "index_submissions_on_grading_period_id" ON "public"."submissions" ("grading_period_id") WHERE grading_period_id IS NOT NULL;
CREATE INDEX "index_submissions_on_root_account_id" ON "public"."submissions" ("root_account_id");
CREATE INDEX "index_submissions_on_proxy_submitter_id" ON "public"."submissions" ("proxy_submitter_id");
CREATE INDEX "index_submissions_on_custom_grade_status_id" ON "public"."submissions" ("custom_grade_status_id") WHERE custom_grade_status_id IS NOT NULL;
CREATE INDEX "index_submissions_on_real_submitter_id" ON "public"."submissions" ("real_submitter_id") WHERE real_submitter_id IS NOT NULL;
CREATE INDEX "index_submissions_on_assignment_id_and_submission_type" ON "public"."submissions" ("assignment_id", "submission_type");
CREATE UNIQUE INDEX "index_submissions_on_user_id_and_assignment_id" ON "public"."submissions" ("user_id", "assignment_id");
CREATE INDEX "index_submissions_on_assignment_id_and_user_id" ON "public"."submissions" ("assignment_id", "user_id");
CREATE INDEX "index_submissions_needs_grading" ON "public"."submissions" ("assignment_id") WHERE submissions.submission_type IS NOT NULL AND (submissions.excused = 'f' OR submissions.excused IS NULL) AND (submissions.workflow_state = 'pending_review' OR (submissions.workflow_state IN ('submitted', 'graded') AND (submissions.score IS NULL OR NOT submissions.grade_matches_current_submission) ) );
CREATE INDEX "index_active_submissions" ON "public"."submissions" ("assignment_id", "grading_period_id") WHERE workflow_state <> 'deleted';
CREATE INDEX "index_active_submissions_gp" ON "public"."submissions" ("assignment_id", "grading_period_id") WHERE workflow_state<>'deleted' AND grading_period_id IS NOT NULL;
CREATE UNIQUE INDEX "index_submissions_on_assignment_id_and_anonymous_id" ON "public"."submissions" ("assignment_id", "anonymous_id") WHERE anonymous_id IS NOT NULL;
CREATE INDEX "index_submissions_on_user_and_greatest_dates" ON "public"."submissions" (user_id, GREATEST(submitted_at, created_at));
CREATE INDEX "index_submissions_graded_or_excused_on_user_id" ON "public"."submissions" ("user_id") WHERE (score IS NOT NULL AND workflow_state = 'graded') OR excused = TRUE;
CREATE INDEX "index_submissions_graded_or_excused_on_assignment_id" ON "public"."submissions" ("assignment_id") WHERE workflow_state <> 'deleted' AND ((score IS NOT NULL AND workflow_state = 'graded') OR excused = TRUE);
CREATE INDEX "index_submissions_on_user_id_and_cached_due_date" ON "public"."submissions" ("user_id", "cached_due_date");
CREATE INDEX "index_submissions_on_user_id_and_course_id" ON "public"."submissions" ("user_id", "course_id");
CREATE INDEX "index_submissions_with_grade" ON "public"."submissions" ("user_id", "course_id") WHERE (score IS NOT NULL OR grade IS NOT NULL) AND workflow_state<>'deleted';
CREATE INDEX "index_submissions_on_course_id_and_cached_due_date" ON "public"."submissions" ("course_id", "cached_due_date");
CREATE INDEX "index_on_submissions_missing_for_user" ON "public"."submissions" ("user_id") WHERE late_policy_status='missing';
CREATE INDEX "index_graded_submissions_on_assignments" ON "public"."submissions" ("assignment_id") WHERE workflow_state='graded';
CREATE INDEX "index_submissions_on_assignment_id_and_cached_due_date" ON "public"."submissions" ("assignment_id", "cached_due_date") WHERE workflow_state <> 'deleted';
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."submissions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."submissions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."submission_comments" ("id" bigserial primary key, "comment" text, "submission_id" bigint CONSTRAINT "fk_rails_e4ff9f0115" REFERENCES "public"."submissions" ("id"), "author_id" bigint CONSTRAINT "fk_rails_a62b09d198" REFERENCES "public"."users" ("id"), "author_name" character varying(255), "group_comment_id" character varying(255), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "attachment_ids" text, "assessment_request_id" bigint, "media_comment_id" character varying(255), "media_comment_type" character varying(255), "context_id" bigint, "context_type" character varying(255), "cached_attachments" text, "anonymous" boolean, "teacher_only_comment" boolean DEFAULT FALSE, "hidden" boolean DEFAULT FALSE, "provisional_grade_id" bigint CONSTRAINT "fk_rails_6a44347cb4" REFERENCES "public"."moderated_grading_provisional_grades" ("id"), "draft" boolean DEFAULT FALSE NOT NULL, "edited_at" timestamp, "attempt" integer, "root_account_id" bigint CONSTRAINT "fk_rails_3afa317b63" REFERENCES "public"."accounts" ("id"), "workflow_state" character varying DEFAULT 'active' NOT NULL);
CREATE INDEX "index_submission_comments_on_submission_id" ON "public"."submission_comments" ("submission_id");
CREATE INDEX "index_submission_comments_on_author_id" ON "public"."submission_comments" ("author_id");
CREATE INDEX "index_submission_comments_on_provisional_grade_id" ON "public"."submission_comments" ("provisional_grade_id") WHERE provisional_grade_id IS NOT NULL;
CREATE INDEX "index_submission_comments_on_draft" ON "public"."submission_comments" ("draft");
CREATE INDEX "index_submission_comments_on_attempt" ON "public"."submission_comments" ("attempt");
CREATE INDEX "index_submission_comments_on_root_account_id" ON "public"."submission_comments" ("root_account_id");
CREATE INDEX "index_submission_comments_on_context_id_and_context_type" ON "public"."submission_comments" ("context_id", "context_type");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."submission_comments" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."submission_comments" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."submission_drafts" ("id" bigserial primary key, "submission_id" bigint NOT NULL CONSTRAINT "fk_rails_0694e3073c" REFERENCES "public"."submissions" ("id"), "submission_attempt" integer NOT NULL, "body" text, "url" text, "active_submission_type" character varying, "media_object_id" character varying, "context_external_tool_id" bigint, "lti_launch_url" text, "resource_link_lookup_uuid" uuid);
CREATE INDEX "index_submission_drafts_on_submission_id" ON "public"."submission_drafts" ("submission_id");
CREATE INDEX "index_submission_drafts_on_submission_attempt" ON "public"."submission_drafts" ("submission_attempt");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."submission_drafts" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."submission_drafts" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."submission_draft_attachments" ("id" bigserial primary key, "submission_draft_id" bigint NOT NULL, "attachment_id" bigint NOT NULL);
CREATE INDEX "index_submission_draft_attachments_on_submission_draft_id" ON "public"."submission_draft_attachments" ("submission_draft_id");
CREATE INDEX "index_submission_draft_attachments_on_attachment_id" ON "public"."submission_draft_attachments" ("attachment_id");
CREATE UNIQUE INDEX "index_submission_draft_and_attachment_unique" ON "public"."submission_draft_attachments" ("submission_draft_id", "attachment_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."submission_draft_attachments" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."submission_draft_attachments" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."submission_texts" ("id" bigserial primary key, "submission_id" bigint NOT NULL CONSTRAINT "fk_rails_9a77f38f74" REFERENCES "public"."submissions" ("id"), "attachment_id" bigint CONSTRAINT "fk_rails_692bfa41db" REFERENCES "public"."attachments" ("id"), "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_ff3e68a207" REFERENCES "public"."accounts" ("id"), "text" text NOT NULL, "attempt" integer NOT NULL, "contains_images" boolean DEFAULT FALSE NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, "submission_type" character varying);
CREATE INDEX "index_submission_texts_on_submission_id" ON "public"."submission_texts" ("submission_id");
CREATE INDEX "index_submission_texts_on_attachment_id" ON "public"."submission_texts" ("attachment_id");
CREATE UNIQUE INDEX "index_submission_texts_replica_identity" ON "public"."submission_texts" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_on_sub_attempt_attach" ON "public"."submission_texts" ("submission_id", "attachment_id", "attempt") WHERE attachment_id IS NOT NULL;
CREATE UNIQUE INDEX "index_on_sub_attempt" ON "public"."submission_texts" ("submission_id", "attempt") WHERE attachment_id IS NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."submission_texts" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."submission_texts" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."submission_versions" ("id" bigserial primary key, "context_id" bigint, "context_type" character varying(255), "version_id" bigint, "user_id" bigint, "assignment_id" bigint, "root_account_id" bigint CONSTRAINT "fk_rails_3cc1d6d266" REFERENCES "public"."accounts" ("id"), "created_at" timestamp(6) DEFAULT now() NOT NULL, "updated_at" timestamp(6) DEFAULT now() NOT NULL);
CREATE INDEX "index_submission_versions_on_version_id" ON "public"."submission_versions" ("version_id");
CREATE INDEX "index_submission_versions_on_root_account_id" ON "public"."submission_versions" ("root_account_id");
CREATE UNIQUE INDEX "index_submission_versions" ON "public"."submission_versions" ("context_id", "version_id", "user_id", "assignment_id") WHERE context_type='Course';
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."submission_versions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."submission_versions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE FUNCTION "public"."submission_comment_after_save_set_last_comment_at__tr_fn" () RETURNS trigger AS $$
BEGIN
  UPDATE submissions
  SET last_comment_at = (
     SELECT MAX(submission_comments.created_at) FROM submission_comments
      WHERE submission_comments.submission_id=submissions.id AND
      submission_comments.author_id <> submissions.user_id AND
      submission_comments.draft <> 't' AND
      submission_comments.provisional_grade_id IS NULL
  ) WHERE id = NEW.submission_id;
  RETURN NEW;
END;
$$ LANGUAGE plpgsql;
CREATE FUNCTION "public"."submission_comment_after_delete_set_last_comment_at__tr_fn" () RETURNS trigger AS $$
BEGIN
  UPDATE submissions
  SET last_comment_at = (
     SELECT MAX(submission_comments.created_at) FROM submission_comments
      WHERE submission_comments.submission_id=submissions.id AND
      submission_comments.author_id <> submissions.user_id AND
      submission_comments.draft <> 't' AND
      submission_comments.provisional_grade_id IS NULL
  ) WHERE id = OLD.submission_id;
  RETURN OLD;
END;
$$ LANGUAGE plpgsql;
ALTER FUNCTION "public"."submission_comment_after_save_set_last_comment_at__tr_fn"()
              SET search_path TO public;
ALTER FUNCTION "public"."submission_comment_after_delete_set_last_comment_at__tr_fn"()
              SET search_path TO public;
CREATE TRIGGER submission_comment_after_insert_set_last_comment_at__tr AFTER INSERT ON "public"."submission_comments" FOR EACH ROW WHEN (NEW.draft <> 't' AND NEW.provisional_grade_id IS NULL) EXECUTE PROCEDURE "public"."submission_comment_after_save_set_last_comment_at__tr_fn"();
CREATE TRIGGER submission_comment_after_update_set_last_comment_at__tr AFTER UPDATE OF draft, provisional_grade_id ON "public"."submission_comments" FOR EACH ROW EXECUTE PROCEDURE "public"."submission_comment_after_save_set_last_comment_at__tr_fn"();
CREATE TRIGGER submission_comment_after_delete_set_last_comment_at__tr AFTER DELETE ON "public"."submission_comments" FOR EACH ROW WHEN (OLD.draft <> 't' AND OLD.provisional_grade_id IS NULL) EXECUTE PROCEDURE "public"."submission_comment_after_delete_set_last_comment_at__tr_fn"();
CREATE TABLE "public"."switchman_shards" ("id" bigserial primary key, "name" character varying(255), "database_server_id" character varying(255), "default" boolean DEFAULT FALSE NOT NULL, "settings" text, "delayed_jobs_shard_id" bigint CONSTRAINT "fk_rails_45bd80a9c8" REFERENCES "public"."switchman_shards" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "block_stranded" boolean DEFAULT FALSE, "jobs_held" boolean DEFAULT FALSE);
CREATE UNIQUE INDEX "index_switchman_shards_unique_primary_shard" ON "public"."switchman_shards" ("database_server_id") WHERE name IS NULL;
CREATE UNIQUE INDEX "index_switchman_shards_on_default" ON "public"."switchman_shards" ("default") WHERE "default";
CREATE INDEX "index_switchman_shards_on_delayed_jobs_shard_id" ON "public"."switchman_shards" ("delayed_jobs_shard_id") WHERE delayed_jobs_shard_id IS NOT NULL;
CREATE UNIQUE INDEX "index_switchman_shards_on_database_server_id_and_name" ON "public"."switchman_shards" ("database_server_id", "name");
CREATE UNIQUE INDEX "index_switchman_shards_unique_primary_db_and_shard" ON "public"."switchman_shards" ((true)) WHERE database_server_id IS NULL AND name IS NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."switchman_shards" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."switchman_shards" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE IF NOT EXISTS "public"."temporary_enrollment_pairings" ("id" bigserial primary key, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_34cd006ab1" REFERENCES "public"."accounts" ("id"), "workflow_state" character varying(255) DEFAULT 'active' NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, "created_by_id" bigint CONSTRAINT "fk_rails_f83a21f38f" REFERENCES "public"."users" ("id"), "deleted_by_id" bigint CONSTRAINT "fk_rails_6c56e522db" REFERENCES "public"."users" ("id"), "ending_enrollment_state" text);
CREATE INDEX IF NOT EXISTS "index_temporary_enrollment_pairings_on_created_by_id" ON "public"."temporary_enrollment_pairings" ("created_by_id");
CREATE INDEX IF NOT EXISTS "index_temporary_enrollment_pairings_on_deleted_by_id" ON "public"."temporary_enrollment_pairings" ("deleted_by_id");
CREATE UNIQUE INDEX IF NOT EXISTS "index_temporary_enrollment_pairings_replica_identity" ON "public"."temporary_enrollment_pairings" ("root_account_id", "id");
CREATE OR REPLACE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."temporary_enrollment_pairings" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE OR REPLACE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."temporary_enrollment_pairings" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."terms_of_service_contents" ("id" bigserial primary key, "content" text NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "terms_updated_at" timestamp NOT NULL, "workflow_state" character varying NOT NULL, "account_id" bigint CONSTRAINT "fk_rails_547ad56ef9" REFERENCES "public"."accounts" ("id"));
CREATE UNIQUE INDEX "index_terms_of_service_contents_on_account_id" ON "public"."terms_of_service_contents" ("account_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."terms_of_service_contents" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."terms_of_service_contents" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."terms_of_services" ("id" bigserial primary key, "terms_type" character varying DEFAULT 'default' NOT NULL, "passive" boolean DEFAULT TRUE NOT NULL, "terms_of_service_content_id" bigint, "account_id" bigint NOT NULL CONSTRAINT "fk_rails_337ba633a9" REFERENCES "public"."accounts" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "workflow_state" character varying NOT NULL);
CREATE UNIQUE INDEX "index_terms_of_services_on_account_id" ON "public"."terms_of_services" ("account_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."terms_of_services" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."terms_of_services" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."thumbnails" ("id" bigserial primary key, "parent_id" bigint, "content_type" character varying(255) NOT NULL, "filename" character varying(255) NOT NULL, "thumbnail" character varying(255), "size" integer NOT NULL, "width" integer, "height" integer, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "uuid" character varying(255), "namespace" character varying(255));
CREATE INDEX "index_thumbnails_on_parent_id" ON "public"."thumbnails" ("parent_id");
CREATE UNIQUE INDEX "index_thumbnails_size" ON "public"."thumbnails" ("parent_id", "thumbnail");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."thumbnails" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."thumbnails" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."usage_rights" ("id" bigserial primary key, "context_id" bigint NOT NULL, "context_type" character varying(255) NOT NULL, "use_justification" character varying(255) NOT NULL, "license" character varying(255) NOT NULL, "legal_copyright" text);
CREATE INDEX "usage_rights_context_idx" ON "public"."usage_rights" ("context_id", "context_type");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."usage_rights" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."usage_rights" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."user_account_associations" ("id" bigserial primary key, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_8ec6f29c88" REFERENCES "public"."users" ("id"), "account_id" bigint NOT NULL CONSTRAINT "fk_rails_77e6070def" REFERENCES "public"."accounts" ("id"), "depth" integer, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_ee3ce7b901" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_user_account_associations_on_account_id" ON "public"."user_account_associations" ("account_id");
CREATE UNIQUE INDEX "index_user_account_associations_replica_identity" ON "public"."user_account_associations" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_user_account_associations_on_user_id_and_account_id" ON "public"."user_account_associations" ("user_id", "account_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."user_account_associations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."user_account_associations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."user_lmgb_outcome_orderings" ("id" bigserial primary key, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_e99a013d04" REFERENCES "public"."accounts" ("id"), "user_id" bigint NOT NULL CONSTRAINT "fk_rails_26995faaa9" REFERENCES "public"."users" ("id"), "course_id" bigint NOT NULL CONSTRAINT "fk_rails_728e4c54c6" REFERENCES "public"."courses" ("id"), "learning_outcome_id" bigint NOT NULL CONSTRAINT "fk_rails_61b9586ab3" REFERENCES "public"."learning_outcomes" ("id"), "position" integer NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL);
CREATE INDEX "index_user_lmgb_outcome_orderings_on_user_id" ON "public"."user_lmgb_outcome_orderings" ("user_id");
CREATE INDEX "index_user_lmgb_outcome_orderings_on_course_id" ON "public"."user_lmgb_outcome_orderings" ("course_id");
CREATE INDEX "index_user_lmgb_outcome_orderings_on_learning_outcome_id" ON "public"."user_lmgb_outcome_orderings" ("learning_outcome_id");
CREATE UNIQUE INDEX "index_user_lmgb_outcome_orderings_replica_identity" ON "public"."user_lmgb_outcome_orderings" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_user_lmgb_outcome_orderings" ON "public"."user_lmgb_outcome_orderings" ("learning_outcome_id", "user_id", "course_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."user_lmgb_outcome_orderings" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."user_lmgb_outcome_orderings" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."user_merge_data" ("id" bigserial primary key, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_4993c3792e" REFERENCES "public"."users" ("id"), "from_user_id" bigint NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "workflow_state" character varying(255) DEFAULT 'active' NOT NULL);
CREATE INDEX "index_user_merge_data_on_user_id" ON "public"."user_merge_data" ("user_id");
CREATE INDEX "index_user_merge_data_on_from_user_id" ON "public"."user_merge_data" ("from_user_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."user_merge_data" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."user_merge_data" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."user_merge_data_items" ("id" bigserial primary key, "user_merge_data_id" bigint NOT NULL CONSTRAINT "fk_rails_b23903b809" REFERENCES "public"."user_merge_data" ("id"), "user_id" bigint NOT NULL CONSTRAINT "fk_rails_91bd08925b" REFERENCES "public"."users" ("id"), "item_type" character varying(255) NOT NULL, "item" text NOT NULL);
CREATE INDEX "index_user_merge_data_items_on_user_merge_data_id" ON "public"."user_merge_data_items" ("user_merge_data_id");
CREATE INDEX "index_user_merge_data_items_on_user_id" ON "public"."user_merge_data_items" ("user_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."user_merge_data_items" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."user_merge_data_items" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."user_merge_data_records" ("id" bigserial primary key, "user_merge_data_id" bigint NOT NULL CONSTRAINT "fk_rails_4579cd8750" REFERENCES "public"."user_merge_data" ("id"), "context_id" bigint NOT NULL, "previous_user_id" bigint NOT NULL, "context_type" character varying(255) NOT NULL, "previous_workflow_state" character varying(255));
CREATE INDEX "index_user_merge_data_records_on_user_merge_data_id" ON "public"."user_merge_data_records" ("user_merge_data_id");
CREATE INDEX "index_user_merge_data_records_on_context_id_and_context_type" ON "public"."user_merge_data_records" ("context_id", "context_type", "user_merge_data_id", "previous_user_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."user_merge_data_records" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."user_merge_data_records" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."user_observers" ("id" bigserial primary key, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_6e626831b8" REFERENCES "public"."users" ("id"), "observer_id" bigint NOT NULL CONSTRAINT "fk_rails_506aea5479" REFERENCES "public"."users" ("id"), "workflow_state" character varying(255) DEFAULT 'active' NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "sis_batch_id" bigint, "root_account_id" bigint NOT NULL);
CREATE INDEX "index_user_observers_on_observer_id" ON "public"."user_observers" ("observer_id");
CREATE INDEX "index_user_observers_on_workflow_state" ON "public"."user_observers" ("workflow_state");
CREATE INDEX "index_user_observers_on_sis_batch_id" ON "public"."user_observers" ("sis_batch_id") WHERE sis_batch_id IS NOT NULL;
CREATE UNIQUE INDEX "index_user_observers_on_user_id_and_observer_id_and_ra" ON "public"."user_observers" ("user_id", "observer_id", "root_account_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."user_observers" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."user_observers" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."user_past_lti_ids" ("id" bigserial primary key, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_435c8261c6" REFERENCES "public"."users" ("id"), "context_id" bigint NOT NULL, "context_type" character varying(255) NOT NULL, "user_uuid" character varying(255) NOT NULL, "user_lti_id" text NOT NULL, "user_lti_context_id" character varying(255));
CREATE INDEX "index_user_past_lti_ids_on_user_id" ON "public"."user_past_lti_ids" ("user_id");
CREATE INDEX "index_user_past_lti_ids_on_user_uuid" ON "public"."user_past_lti_ids" ("user_uuid");
CREATE INDEX "index_user_past_lti_ids_on_user_lti_context_id" ON "public"."user_past_lti_ids" ("user_lti_context_id");
CREATE UNIQUE INDEX "user_past_lti_ids_index" ON "public"."user_past_lti_ids" ("user_id", "context_id", "context_type");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."user_past_lti_ids" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."user_past_lti_ids" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."user_preference_values" ("id" bigserial primary key, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_4078397c6d" REFERENCES "public"."users" ("id"), "key" character varying NOT NULL, "sub_key" character varying, "value" text);
CREATE UNIQUE INDEX "index_user_preference_values_on_keys" ON "public"."user_preference_values" ("user_id", "key", "sub_key");
CREATE UNIQUE INDEX "index_user_preference_values_on_key_no_sub_key" ON "public"."user_preference_values" ("user_id", "key") WHERE sub_key IS NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."user_preference_values" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."user_preference_values" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."user_profiles" ("id" bigserial primary key, "bio" text, "title" character varying(255), "user_id" bigint NOT NULL CONSTRAINT "fk_rails_87a6352e58" REFERENCES "public"."users" ("id"), "pronunciation" character varying(255));
CREATE INDEX "index_user_profiles_on_user_id" ON "public"."user_profiles" ("user_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."user_profiles" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."user_profiles" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."user_profile_links" ("id" bigserial primary key, "url" character varying(4096), "title" character varying(255), "user_profile_id" bigint CONSTRAINT "fk_rails_e7feec0134" REFERENCES "public"."user_profiles" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL);
CREATE INDEX "index_user_profile_links_on_user_profile_id" ON "public"."user_profile_links" ("user_profile_id") WHERE user_profile_id IS NOT NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."user_profile_links" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."user_profile_links" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."user_services" ("id" bigserial primary key, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_fea9a826f7" REFERENCES "public"."users" ("id"), "token" text, "secret" character varying(255), "protocol" character varying(255), "service" character varying(255) NOT NULL, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "service_user_url" character varying(255), "service_user_id" character varying(255) NOT NULL, "service_user_name" character varying(255), "service_domain" character varying(255), "crypted_password" character varying(255), "password_salt" character varying(255), "type" character varying(255), "workflow_state" character varying(255) NOT NULL, "last_result_id" character varying(255), "refresh_at" timestamp, "visible" boolean);
CREATE INDEX "index_user_services_on_user_id" ON "public"."user_services" ("user_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."user_services" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."user_services" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."versions" ("id" bigserial primary key, "versionable_id" bigint, "versionable_type" character varying(255), "number" integer, "yaml" text, "created_at" timestamp);
CREATE UNIQUE INDEX "index_versions_on_versionable_object_and_number" ON "public"."versions" ("versionable_id", "versionable_type", "number");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."versions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."versions" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."viewed_submission_comments" ("id" bigserial primary key, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_653ca85e1b" REFERENCES "public"."users" ("id"), "submission_comment_id" bigint NOT NULL CONSTRAINT "fk_rails_28c7c3f1f7" REFERENCES "public"."submission_comments" ("id"), "viewed_at" timestamp NOT NULL);
CREATE INDEX "index_viewed_submission_comments_on_submission_comment_id" ON "public"."viewed_submission_comments" ("submission_comment_id");
CREATE UNIQUE INDEX "index_viewed_submission_comments_user_comment" ON "public"."viewed_submission_comments" ("user_id", "submission_comment_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."viewed_submission_comments" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."viewed_submission_comments" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."web_conferences" ("id" bigserial primary key, "title" character varying(255) NOT NULL, "conference_type" character varying(255) NOT NULL, "conference_key" character varying(255), "context_id" bigint NOT NULL, "context_type" character varying(255) NOT NULL, "user_ids" character varying(255), "added_user_ids" character varying(255), "user_id" bigint CONSTRAINT "fk_rails_e776d94dd2" REFERENCES "public"."users" ("id"), "started_at" timestamp, "description" text, "duration" float, "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "uuid" character varying(255), "invited_user_ids" character varying(255), "ended_at" timestamp, "start_at" timestamp, "end_at" timestamp, "context_code" character varying(255), "type" character varying(255), "settings" text, "recording_ready" boolean, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_d0b08135f9" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_web_conferences_on_user_id" ON "public"."web_conferences" ("user_id");
CREATE UNIQUE INDEX "index_web_conferences_replica_identity" ON "public"."web_conferences" ("root_account_id", "id");
CREATE INDEX "index_web_conferences_on_context_id_and_context_type" ON "public"."web_conferences" ("context_id", "context_type");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."web_conferences" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."web_conferences" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."web_conference_participants" ("id" bigserial primary key, "user_id" bigint CONSTRAINT "fk_rails_5e4063e908" REFERENCES "public"."users" ("id"), "web_conference_id" bigint CONSTRAINT "fk_rails_652989382e" REFERENCES "public"."web_conferences" ("id"), "participation_type" character varying(255), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_318671d89f" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_web_conference_participants_on_user_id" ON "public"."web_conference_participants" ("user_id");
CREATE INDEX "index_web_conference_participants_on_web_conference_id" ON "public"."web_conference_participants" ("web_conference_id");
CREATE UNIQUE INDEX "index_web_conference_participants_replica_identity" ON "public"."web_conference_participants" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."web_conference_participants" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."web_conference_participants" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."wikis" ("id" bigserial primary key, "title" character varying(255), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "front_page_url" text, "has_no_front_page" boolean, "root_account_id" bigint CONSTRAINT "fk_rails_d3c395298d" REFERENCES "public"."accounts" ("id"));
CREATE INDEX "index_wikis_on_root_account_id" ON "public"."wikis" ("root_account_id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."wikis" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."wikis" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."wiki_pages" ("id" bigserial primary key, "wiki_id" bigint NOT NULL CONSTRAINT "fk_rails_adcd926cb8" REFERENCES "public"."wikis" ("id"), "title" character varying(255), "body" text, "workflow_state" character varying(255) NOT NULL, "user_id" bigint CONSTRAINT "fk_rails_df5fec60ce" REFERENCES "public"."users" ("id"), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "url" text, "protected_editing" boolean DEFAULT FALSE, "editing_roles" character varying(255), "revised_at" timestamp, "could_be_locked" boolean, "cloned_item_id" bigint CONSTRAINT "fk_rails_154906ae4a" REFERENCES "public"."cloned_items" ("id"), "migration_id" character varying(255), "assignment_id" bigint CONSTRAINT "fk_rails_74a0fa180b" REFERENCES "public"."assignments" ("id"), "old_assignment_id" bigint CONSTRAINT "fk_rails_9a0e88e669" REFERENCES "public"."assignments" ("id"), "todo_date" timestamp, "context_id" bigint NOT NULL, "context_type" character varying NOT NULL, "root_account_id" bigint CONSTRAINT "fk_rails_6315b78b7d" REFERENCES "public"."accounts" ("id"), "publish_at" timestamp, "current_lookup_id" bigint, "unlock_at" timestamp(6), "lock_at" timestamp(6), "only_visible_to_overrides" boolean DEFAULT FALSE NOT NULL);
CREATE INDEX "index_wiki_pages_on_wiki_id" ON "public"."wiki_pages" ("wiki_id");
CREATE INDEX "index_wiki_pages_on_user_id" ON "public"."wiki_pages" ("user_id");
CREATE INDEX "index_wiki_pages_on_cloned_item_id" ON "public"."wiki_pages" ("cloned_item_id") WHERE cloned_item_id IS NOT NULL;
CREATE INDEX "index_wiki_pages_on_assignment_id" ON "public"."wiki_pages" ("assignment_id");
CREATE INDEX "index_wiki_pages_on_old_assignment_id" ON "public"."wiki_pages" ("old_assignment_id");
CREATE INDEX "index_wiki_pages_on_root_account_id" ON "public"."wiki_pages" ("root_account_id");
CREATE INDEX "index_wiki_pages_on_current_lookup_id" ON "public"."wiki_pages" ("current_lookup_id");
CREATE INDEX "index_wiki_pages_on_context_id_and_context_type" ON "public"."wiki_pages" ("context_id", "context_type");
CREATE INDEX "index_wiki_pages_on_wiki_id_and_todo_date" ON "public"."wiki_pages" ("wiki_id", "todo_date") WHERE todo_date IS NOT NULL;
CREATE INDEX "index_wiki_pages_on_context_id_and_context_type_and_id" ON "public"."wiki_pages" ("context_id", "context_type", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."wiki_pages" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."wiki_pages" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."wiki_page_lookups" ("id" bigserial primary key, "slug" text NOT NULL, "wiki_page_id" bigint NOT NULL CONSTRAINT "fk_rails_fab897d3f1" REFERENCES "public"."wiki_pages" ("id") ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_c478396003" REFERENCES "public"."accounts" ("id"), "context_id" bigint NOT NULL, "context_type" character varying(255) NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL);
CREATE INDEX "index_wiki_page_lookups_on_wiki_page_id" ON "public"."wiki_page_lookups" ("wiki_page_id");
CREATE UNIQUE INDEX "index_wiki_page_lookups_replica_identity" ON "public"."wiki_page_lookups" ("root_account_id", "id");
CREATE UNIQUE INDEX "unique_index_on_context_and_slug" ON "public"."wiki_page_lookups" ("context_id", "context_type", "slug");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."wiki_page_lookups" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."wiki_page_lookups" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
DO $$ BEGIN IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname='canvas_readonly_user') THEN CREATE USER canvas_readonly_user; END IF; END $$;
GRANT USAGE ON SCHEMA "public" TO canvas_readonly_user;
GRANT SELECT ON ALL TABLES IN SCHEMA "public" TO canvas_readonly_user;
ALTER DEFAULT PRIVILEGES IN SCHEMA "public" GRANT SELECT ON TABLES TO canvas_readonly_user;
ALTER TABLE "public"."schema_migrations" ALTER COLUMN "version" TYPE character varying(255);
ALTER TABLE "public"."accounts" ADD CONSTRAINT "fk_rails_630eca7263" FOREIGN KEY ("sis_batch_id") REFERENCES "public"."sis_batches" ("id");
ALTER TABLE "public"."accounts" ADD CONSTRAINT "fk_rails_3f0c8923c0" FOREIGN KEY ("latest_outcome_import_id") REFERENCES "public"."outcome_imports" ("id");
ALTER TABLE "public"."accounts" ADD CONSTRAINT "fk_rails_89d393ce68" FOREIGN KEY ("course_template_id") REFERENCES "public"."courses" ("id");
ALTER TABLE "public"."accounts" ADD CONSTRAINT "fk_rails_911a8f4c11" FOREIGN KEY ("grading_standard_id") REFERENCES "public"."grading_standards" ("id");
ALTER TABLE "public"."accounts" ADD CONSTRAINT "fk_rails_f7353907b2" FOREIGN KEY ("brand_config_md5") REFERENCES "public"."brand_configs" ("md5");
ALTER TABLE "public"."courses" ADD CONSTRAINT "fk_rails_4309898d02" FOREIGN KEY ("wiki_id") REFERENCES "public"."wikis" ("id");
ALTER TABLE "public"."courses" ADD CONSTRAINT "fk_rails_c47c5058d9" FOREIGN KEY ("abstract_course_id") REFERENCES "public"."abstract_courses" ("id");
ALTER TABLE "public"."courses" ADD CONSTRAINT "fk_rails_f4449a81f6" FOREIGN KEY ("enrollment_term_id") REFERENCES "public"."enrollment_terms" ("id") DEFERRABLE INITIALLY IMMEDIATE;
ALTER TABLE "public"."courses" ADD CONSTRAINT "fk_rails_187ebba5f6" FOREIGN KEY ("sis_batch_id") REFERENCES "public"."sis_batches" ("id");
ALTER TABLE "public"."courses" ADD CONSTRAINT "fk_rails_7e42d223b2" FOREIGN KEY ("latest_outcome_import_id") REFERENCES "public"."outcome_imports" ("id");
ALTER TABLE "public"."course_reports" ADD CONSTRAINT "fk_rails_6aba1704a6" FOREIGN KEY ("user_id") REFERENCES "public"."users" ("id");
ALTER TABLE "public"."course_reports" ADD CONSTRAINT "fk_rails_dc3e02e0d8" FOREIGN KEY ("attachment_id") REFERENCES "public"."attachments" ("id");
ALTER TABLE "public"."sis_batches" ADD CONSTRAINT "fk_rails_5cc4e38775" FOREIGN KEY ("batch_mode_term_id") REFERENCES "public"."enrollment_terms" ("id");
ALTER TABLE "public"."sis_batches" ADD CONSTRAINT "fk_rails_0235dd4ff6" FOREIGN KEY ("user_id") REFERENCES "public"."users" ("id");
ALTER TABLE "public"."sis_batches" ADD CONSTRAINT "fk_rails_289263ccc7" FOREIGN KEY ("errors_attachment_id") REFERENCES "public"."attachments" ("id");
ALTER TABLE "public"."abstract_courses" ADD CONSTRAINT "fk_rails_87ef57da5a" FOREIGN KEY ("enrollment_term_id") REFERENCES "public"."enrollment_terms" ("id");
ALTER TABLE "public"."accessibility_issues" ADD CONSTRAINT "fk_rails_b7b23c5d21" FOREIGN KEY ("wiki_page_id") REFERENCES "public"."wiki_pages" ("id");
ALTER TABLE "public"."accessibility_issues" ADD CONSTRAINT "fk_rails_d0e10fde2e" FOREIGN KEY ("assignment_id") REFERENCES "public"."assignments" ("id");
ALTER TABLE "public"."accessibility_issues" ADD CONSTRAINT "fk_rails_d1dda2c3ef" FOREIGN KEY ("attachment_id") REFERENCES "public"."attachments" ("id");
ALTER TABLE "public"."accessibility_issues" ADD CONSTRAINT "fk_rails_794f8033d6" FOREIGN KEY ("accessibility_resource_scan_id") REFERENCES "public"."accessibility_resource_scans" ("id");
ALTER TABLE "public"."accessibility_issues" ADD CONSTRAINT "fk_rails_1aa7e08869" FOREIGN KEY ("discussion_topic_id") REFERENCES "public"."discussion_topics" ("id");
ALTER TABLE "public"."accessibility_issues" ADD CONSTRAINT "fk_rails_0d7211e21b" FOREIGN KEY ("announcement_id") REFERENCES "public"."discussion_topics" ("id");
ALTER TABLE "public"."accessibility_resource_scans" ADD CONSTRAINT "fk_rails_8d11959132" FOREIGN KEY ("wiki_page_id") REFERENCES "public"."wiki_pages" ("id");
ALTER TABLE "public"."accessibility_resource_scans" ADD CONSTRAINT "fk_rails_7e9c2a73de" FOREIGN KEY ("assignment_id") REFERENCES "public"."assignments" ("id");
ALTER TABLE "public"."accessibility_resource_scans" ADD CONSTRAINT "fk_rails_63f0c2dda4" FOREIGN KEY ("attachment_id") REFERENCES "public"."attachments" ("id");
ALTER TABLE "public"."accessibility_resource_scans" ADD CONSTRAINT "fk_rails_cc80cf91c7" FOREIGN KEY ("discussion_topic_id") REFERENCES "public"."discussion_topics" ("id");
ALTER TABLE "public"."accessibility_resource_scans" ADD CONSTRAINT "fk_rails_5f9f9dbc98" FOREIGN KEY ("announcement_id") REFERENCES "public"."discussion_topics" ("id");
ALTER TABLE "public"."account_notification_roles" ADD CONSTRAINT "fk_rails_794b06ff0e" FOREIGN KEY ("role_id") REFERENCES "public"."roles" ("id");
ALTER TABLE "public"."account_reports" ADD CONSTRAINT "fk_rails_58e7f750a2" FOREIGN KEY ("attachment_id") REFERENCES "public"."attachments" ("id");
ALTER TABLE "public"."account_users" ADD CONSTRAINT "fk_rails_f685686f18" FOREIGN KEY ("role_id") REFERENCES "public"."roles" ("id");
ALTER TABLE "public"."ai_conversations" ADD CONSTRAINT "fk_rails_d5feac141f" FOREIGN KEY ("ai_experience_id") REFERENCES "public"."ai_experiences" ("id");
ALTER TABLE "public"."allocation_rules" ADD CONSTRAINT "fk_rails_a26be4053f" FOREIGN KEY ("assignment_id") REFERENCES "public"."assignments" ("id");
ALTER TABLE "public"."anonymous_or_moderation_events" ADD CONSTRAINT "fk_rails_80aae1e26f" FOREIGN KEY ("assignment_id") REFERENCES "public"."assignments" ("id");
ALTER TABLE "public"."anonymous_or_moderation_events" ADD CONSTRAINT "fk_rails_1c75f73508" FOREIGN KEY ("submission_id") REFERENCES "public"."submissions" ("id");
ALTER TABLE "public"."anonymous_or_moderation_events" ADD CONSTRAINT "fk_rails_227462b115" FOREIGN KEY ("canvadoc_id") REFERENCES "public"."canvadocs" ("id");
ALTER TABLE "public"."anonymous_or_moderation_events" ADD CONSTRAINT "fk_rails_f492821432" FOREIGN KEY ("context_external_tool_id") REFERENCES "public"."context_external_tools" ("id");
ALTER TABLE "public"."anonymous_or_moderation_events" ADD CONSTRAINT "fk_rails_a862303024" FOREIGN KEY ("quiz_id") REFERENCES "public"."quizzes" ("id");
ALTER TABLE "public"."assessment_requests" ADD CONSTRAINT "fk_rails_400dc27246" FOREIGN KEY ("asset_id") REFERENCES "public"."submissions" ("id");
ALTER TABLE "public"."assessment_requests" ADD CONSTRAINT "fk_rails_cef87e7126" FOREIGN KEY ("rubric_association_id") REFERENCES "public"."rubric_associations" ("id");
ALTER TABLE "public"."assessment_requests" ADD CONSTRAINT "fk_rails_604830d069" FOREIGN KEY ("peer_review_sub_assignment_id") REFERENCES "public"."assignments" ("id");
ALTER TABLE "public"."assignments" ADD CONSTRAINT "fk_rails_be38f24036" FOREIGN KEY ("group_category_id") REFERENCES "public"."group_categories" ("id");
ALTER TABLE "public"."assignments" ADD CONSTRAINT "fk_rails_b035441827" FOREIGN KEY ("grader_section_id") REFERENCES "public"."course_sections" ("id");
ALTER TABLE "public"."assignments" ADD CONSTRAINT "fk_rails_46718e626a" FOREIGN KEY ("migrate_from_id") REFERENCES "public"."quizzes" ("id");
ALTER TABLE "public"."assignments" ADD CONSTRAINT "fk_rails_3b14d42018" FOREIGN KEY ("annotatable_attachment_id") REFERENCES "public"."attachments" ("id");
ALTER TABLE "public"."assignment_overrides" ADD CONSTRAINT "fk_rails_bc94d484ff" FOREIGN KEY ("quiz_id") REFERENCES "public"."quizzes" ("id");
ALTER TABLE "public"."assignment_overrides" ADD CONSTRAINT "fk_rails_93a79682f6" FOREIGN KEY ("context_module_id") REFERENCES "public"."context_modules" ("id");
ALTER TABLE "public"."assignment_overrides" ADD CONSTRAINT "fk_rails_ba7c38f74c" FOREIGN KEY ("wiki_page_id") REFERENCES "public"."wiki_pages" ("id");
ALTER TABLE "public"."assignment_overrides" ADD CONSTRAINT "fk_rails_1b328f175b" FOREIGN KEY ("discussion_topic_id") REFERENCES "public"."discussion_topics" ("id");
ALTER TABLE "public"."assignment_overrides" ADD CONSTRAINT "fk_rails_aa683b1055" FOREIGN KEY ("attachment_id") REFERENCES "public"."attachments" ("id");
ALTER TABLE "public"."assignment_override_students" ADD CONSTRAINT "fk_rails_e35e8eee60" FOREIGN KEY ("quiz_id") REFERENCES "public"."quizzes" ("id");
ALTER TABLE "public"."assignment_override_students" ADD CONSTRAINT "fk_rails_c64a8a9f6b" FOREIGN KEY ("context_module_id") REFERENCES "public"."context_modules" ("id");
ALTER TABLE "public"."assignment_override_students" ADD CONSTRAINT "fk_rails_a157046dae" FOREIGN KEY ("wiki_page_id") REFERENCES "public"."wiki_pages" ("id");
ALTER TABLE "public"."assignment_override_students" ADD CONSTRAINT "fk_rails_3f4a57f6cc" FOREIGN KEY ("discussion_topic_id") REFERENCES "public"."discussion_topics" ("id");
ALTER TABLE "public"."assignment_override_students" ADD CONSTRAINT "fk_rails_767df07579" FOREIGN KEY ("attachment_id") REFERENCES "public"."attachments" ("id");
ALTER TABLE "public"."attachments" ADD CONSTRAINT "fk_rails_d24085bab5" FOREIGN KEY ("usage_rights_id") REFERENCES "public"."usage_rights" ("id");
ALTER TABLE "public"."auditor_authentication_records" ADD CONSTRAINT "fk_rails_5ad3656efe" FOREIGN KEY ("pseudonym_id") REFERENCES "public"."pseudonyms" ("id");
ALTER TABLE "public"."auditor_grade_change_records" ADD CONSTRAINT "fk_rails_580da144dc" FOREIGN KEY ("submission_id") REFERENCES "public"."submissions" ("id");
ALTER TABLE "public"."auditor_grade_change_records" ADD CONSTRAINT "fk_rails_7f96e6972d" FOREIGN KEY ("grading_period_id") REFERENCES "public"."grading_periods" ("id");
ALTER TABLE "public"."auditor_pseudonym_records" ADD CONSTRAINT "fk_rails_9739b23244" FOREIGN KEY ("pseudonym_id") REFERENCES "public"."pseudonyms" ("id");
ALTER TABLE "public"."auto_grade_results" ADD CONSTRAINT "fk_rails_caa641727c" FOREIGN KEY ("submission_id") REFERENCES "public"."submissions" ("id");
ALTER TABLE "public"."calendar_events" ADD CONSTRAINT "fk_rails_c65a0a767a" FOREIGN KEY ("web_conference_id") REFERENCES "public"."web_conferences" ("id");
ALTER TABLE "public"."canvadocs_annotation_contexts" ADD CONSTRAINT "fk_rails_3852f56e03" FOREIGN KEY ("submission_id") REFERENCES "public"."submissions" ("id");
ALTER TABLE "public"."collaborators" ADD CONSTRAINT "fk_rails_baeba1010a" FOREIGN KEY ("group_id") REFERENCES "public"."groups" ("id");
ALTER TABLE "public"."content_migrations" ADD CONSTRAINT "fk_rails_04f446621a" FOREIGN KEY ("child_subscription_id") REFERENCES "public"."master_courses_child_subscriptions" ("id");
ALTER TABLE "public"."content_tags" ADD CONSTRAINT "fk_rails_0ad9c826f2" FOREIGN KEY ("context_module_id") REFERENCES "public"."context_modules" ("id");
ALTER TABLE "public"."content_tags" ADD CONSTRAINT "fk_rails_cbe0e9b21a" FOREIGN KEY ("learning_outcome_id") REFERENCES "public"."learning_outcomes" ("id");
ALTER TABLE "public"."conversation_batches" ADD CONSTRAINT "fk_rails_d421fc74f4" FOREIGN KEY ("root_conversation_message_id") REFERENCES "public"."conversation_messages" ("id");
ALTER TABLE "public"."course_account_associations" ADD CONSTRAINT "fk_rails_7225a78aa5" FOREIGN KEY ("course_section_id") REFERENCES "public"."course_sections" ("id");
ALTER TABLE "public"."course_sections" ADD CONSTRAINT "fk_rails_88559b4f6d" FOREIGN KEY ("enrollment_term_id") REFERENCES "public"."enrollment_terms" ("id");
ALTER TABLE "public"."delayed_messages" ADD CONSTRAINT "fk_rails_81d84c7a3d" FOREIGN KEY ("notification_policy_id") REFERENCES "public"."notification_policies" ("id");
ALTER TABLE "public"."delayed_messages" ADD CONSTRAINT "fk_rails_46708890c3" FOREIGN KEY ("notification_policy_override_id") REFERENCES "public"."notification_policy_overrides" ("id");
ALTER TABLE "public"."developer_keys" ADD CONSTRAINT "fk_rails_7dbffa0230" FOREIGN KEY ("lti_registration_id") REFERENCES "public"."lti_registrations" ("id");
ALTER TABLE "public"."discussion_entries" ADD CONSTRAINT "fk_rails_e329dc15c5" FOREIGN KEY ("discussion_topic_id") REFERENCES "public"."discussion_topics" ("id");
ALTER TABLE "public"."discussion_topics" ADD CONSTRAINT "fk_rails_1d19e2eea5" FOREIGN KEY ("external_feed_id") REFERENCES "public"."external_feeds" ("id");
ALTER TABLE "public"."discussion_topics" ADD CONSTRAINT "fk_rails_0b0ccee25f" FOREIGN KEY ("group_category_id") REFERENCES "public"."group_categories" ("id");
ALTER TABLE "public"."enrollment_dates_overrides" ADD CONSTRAINT "fk_rails_356b7d0ddc" FOREIGN KEY ("enrollment_term_id") REFERENCES "public"."enrollment_terms" ("id");
ALTER TABLE "public"."enrollment_states" ADD CONSTRAINT "fk_rails_2583b53a28" FOREIGN KEY ("enrollment_id") REFERENCES "public"."enrollments" ("id");
ALTER TABLE "public"."enrollment_terms" ADD CONSTRAINT "fk_rails_51e8498073" FOREIGN KEY ("grading_period_group_id") REFERENCES "public"."grading_period_groups" ("id");
ALTER TABLE "public"."enrollments" ADD CONSTRAINT "fk_rails_d1e7d10c0a" FOREIGN KEY ("role_id") REFERENCES "public"."roles" ("id");
ALTER TABLE "public"."enrollments" ADD CONSTRAINT "fk_rails_bb18af1d4e" FOREIGN KEY ("temporary_enrollment_pairing_id") REFERENCES "public"."temporary_enrollment_pairings" ("id");
ALTER TABLE "public"."estimated_durations" ADD CONSTRAINT "fk_rails_c5efa23d03" FOREIGN KEY ("quiz_id") REFERENCES "public"."quizzes" ("id");
ALTER TABLE "public"."estimated_durations" ADD CONSTRAINT "fk_rails_a2632cd827" FOREIGN KEY ("wiki_page_id") REFERENCES "public"."wiki_pages" ("id");
ALTER TABLE "public"."gradebook_csvs" ADD CONSTRAINT "fk_rails_4d8cd84eb3" FOREIGN KEY ("progress_id") REFERENCES "public"."progresses" ("id");
ALTER TABLE "public"."gradebook_uploads" ADD CONSTRAINT "fk_rails_4e38efab60" FOREIGN KEY ("progress_id") REFERENCES "public"."progresses" ("id");
ALTER TABLE "public"."groups" ADD CONSTRAINT "fk_rails_e5b00ef0e2" FOREIGN KEY ("wiki_id") REFERENCES "public"."wikis" ("id");
ALTER TABLE "public"."lti_assets" ADD CONSTRAINT "fk_rails_cae0bd4b77" FOREIGN KEY ("submission_id") REFERENCES "public"."submissions" ("id");
ALTER TABLE "public"."lti_ims_registrations" ADD CONSTRAINT "fk_rails_5253900b81" FOREIGN KEY ("lti_registration_id") REFERENCES "public"."lti_registrations" ("id");
ALTER TABLE "public"."lti_line_items" ADD CONSTRAINT "fk_rails_96e1b2271c" FOREIGN KEY ("lti_resource_link_id") REFERENCES "public"."lti_resource_links" ("id");
ALTER TABLE "public"."lti_message_handlers" ADD CONSTRAINT "fk_rails_0446c78346" FOREIGN KEY ("resource_handler_id") REFERENCES "public"."lti_resource_handlers" ("id");
ALTER TABLE "public"."lti_message_handlers" ADD CONSTRAINT "fk_rails_ec356d0f96" FOREIGN KEY ("tool_proxy_id") REFERENCES "public"."lti_tool_proxies" ("id");
ALTER TABLE "public"."lti_resource_handlers" ADD CONSTRAINT "fk_rails_7cca6549c4" FOREIGN KEY ("tool_proxy_id") REFERENCES "public"."lti_tool_proxies" ("id");
ALTER TABLE "public"."lti_results" ADD CONSTRAINT "fk_rails_521e616957" FOREIGN KEY ("submission_id") REFERENCES "public"."submissions" ("id");
ALTER TABLE "public"."master_courses_child_content_tags" ADD CONSTRAINT "fk_rails_1421b96805" FOREIGN KEY ("child_subscription_id") REFERENCES "public"."master_courses_child_subscriptions" ("id");
ALTER TABLE "public"."master_courses_child_subscriptions" ADD CONSTRAINT "fk_rails_831debb6b9" FOREIGN KEY ("master_template_id") REFERENCES "public"."master_courses_master_templates" ("id");
ALTER TABLE "public"."master_courses_master_content_tags" ADD CONSTRAINT "fk_rails_925590350a" FOREIGN KEY ("master_template_id") REFERENCES "public"."master_courses_master_templates" ("id");
ALTER TABLE "public"."master_courses_master_content_tags" ADD CONSTRAINT "fk_rails_af398d5991" FOREIGN KEY ("current_migration_id") REFERENCES "public"."master_courses_master_migrations" ("id");
ALTER TABLE "public"."master_courses_master_migrations" ADD CONSTRAINT "fk_rails_48befa8db6" FOREIGN KEY ("master_template_id") REFERENCES "public"."master_courses_master_templates" ("id");
ALTER TABLE "public"."moderated_grading_provisional_grades" ADD CONSTRAINT "fk_rails_afa87e4ebc" FOREIGN KEY ("submission_id") REFERENCES "public"."submissions" ("id");
ALTER TABLE "public"."originality_reports" ADD CONSTRAINT "fk_rails_36c981e3e7" FOREIGN KEY ("submission_id") REFERENCES "public"."submissions" ("id");
ALTER TABLE "public"."rubrics" ADD CONSTRAINT "fk_rails_1aaf601a20" FOREIGN KEY ("rubric_imports_id") REFERENCES "public"."rubric_imports" ("id");
ALTER TABLE "public"."rubric_assessments" ADD CONSTRAINT "fk_rails_d12fa46bf5" FOREIGN KEY ("rubric_assessment_imports_id") REFERENCES "public"."rubric_assessment_imports" ("id");
ALTER TABLE "public"."wiki_pages" ADD CONSTRAINT "fk_rails_35d1fa9801" FOREIGN KEY ("current_lookup_id") REFERENCES "public"."wiki_page_lookups" ("id");
-- migration 20101216224513 predeploy atomic CreateDelayedJobs
CREATE TABLE "public"."delayed_jobs" ("id" bigserial primary key, "priority" integer DEFAULT 0, "attempts" integer DEFAULT 0, "handler" text, "last_error" text, "queue" character varying(255) NOT NULL, "run_at" timestamp NOT NULL, "locked_at" timestamp, "failed_at" timestamp, "locked_by" character varying(255), "created_at" timestamp NOT NULL, "updated_at" timestamp NOT NULL, "tag" character varying(255), "max_attempts" integer, "strand" character varying(255), "next_in_strand" boolean DEFAULT TRUE NOT NULL, "shard_id" bigint, "source" character varying(255), "max_concurrent" integer DEFAULT 1 NOT NULL, "expires_at" timestamp, "strand_order_override" integer DEFAULT 0 NOT NULL, "singleton" character varying);
CREATE INDEX "index_delayed_jobs_on_locked_by" ON "public"."delayed_jobs" ("locked_by") WHERE locked_by IS NOT NULL;
CREATE INDEX "index_delayed_jobs_on_tag" ON "public"."delayed_jobs" ("tag");
CREATE INDEX "index_delayed_jobs_on_shard_id" ON "public"."delayed_jobs" ("shard_id");
CREATE UNIQUE INDEX "index_delayed_jobs_on_singleton_not_running" ON "public"."delayed_jobs" ("singleton") WHERE singleton IS NOT NULL AND (locked_by IS NULL OR locked_by = 'on hold');
CREATE INDEX "get_delayed_jobs_index" ON "public"."delayed_jobs" ("priority", "run_at", "id") WHERE queue = 'canvas_queue' AND locked_at IS NULL AND next_in_strand;
CREATE INDEX "index_delayed_jobs_on_strand" ON "public"."delayed_jobs" ("strand", "id");
CREATE INDEX "index_delayed_jobs_on_run_at_and_tag" ON "public"."delayed_jobs" ("run_at", "tag");
CREATE INDEX "next_in_strand_index" ON "public"."delayed_jobs" ("strand", "strand_order_override", "id") WHERE strand IS NOT NULL;
CREATE INDEX "n_strand_index" ON "public"."delayed_jobs" ("strand", "next_in_strand", "id") WHERE strand IS NOT NULL;
CREATE UNIQUE INDEX "index_delayed_jobs_on_singleton_running" ON "public"."delayed_jobs" ("singleton") WHERE singleton IS NOT NULL AND locked_by IS NOT NULL AND locked_by <> 'on hold';
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."delayed_jobs" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."delayed_jobs" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE FUNCTION "public"."half_md5_as_bigint"(strand varchar) RETURNS bigint AS $$
  DECLARE
    strand_md5 bytea;
  BEGIN
    strand_md5 := decode(md5(strand), 'hex');
    RETURN (CAST(get_byte(strand_md5, 0) AS bigint) << 56) +
                              (CAST(get_byte(strand_md5, 1) AS bigint) << 48) +
                              (CAST(get_byte(strand_md5, 2) AS bigint) << 40) +
                              (CAST(get_byte(strand_md5, 3) AS bigint) << 32) +
                              (CAST(get_byte(strand_md5, 4) AS bigint) << 24) +
                              (get_byte(strand_md5, 5) << 16) +
                              (get_byte(strand_md5, 6) << 8) +
                               get_byte(strand_md5, 7);
  END;
  $$ LANGUAGE plpgsql SET search_path TO public;
CREATE FUNCTION "public"."delayed_jobs_before_insert_row_tr_fn" () RETURNS trigger AS $$
BEGIN
  IF NEW.strand IS NOT NULL THEN
    PERFORM pg_advisory_xact_lock(half_md5_as_bigint(NEW.strand));
    IF (SELECT COUNT(*) FROM (
        SELECT 1 FROM delayed_jobs WHERE strand = NEW.strand AND next_in_strand=true LIMIT NEW.max_concurrent
      ) s) = NEW.max_concurrent THEN
      NEW.next_in_strand := false;
    END IF;
  END IF;
  IF NEW.singleton IS NOT NULL THEN
    PERFORM pg_advisory_xact_lock(half_md5_as_bigint(CONCAT('singleton:', NEW.singleton)));
    -- this condition seems silly, but it forces postgres to use the two partial indexes on singleton,
    -- rather than doing a seq scan
    PERFORM 1 FROM delayed_jobs WHERE singleton = NEW.singleton AND (locked_by IS NULL OR locked_by = 'on hold' OR locked_by <> 'on hold');
    IF FOUND THEN
      NEW.next_in_strand := false;
    END IF;
  END IF;
  RETURN NEW;
END;
$$ LANGUAGE plpgsql SET search_path TO public;
CREATE TRIGGER delayed_jobs_before_insert_row_tr BEFORE INSERT ON "public"."delayed_jobs" FOR EACH ROW WHEN (NEW.strand IS NOT NULL OR NEW.singleton IS NOT NULL) EXECUTE PROCEDURE "public"."delayed_jobs_before_insert_row_tr_fn"();
CREATE FUNCTION "public"."delayed_jobs_after_delete_row_tr_fn" () RETURNS trigger AS $$
DECLARE
  next_strand varchar;
  running_count integer;
  should_lock boolean;
  should_be_precise boolean;
  update_query varchar;
  skip_locked varchar;
  transition boolean;
BEGIN
  IF OLD.strand IS NOT NULL THEN
    should_lock := true;
    should_be_precise := OLD.id % (OLD.max_concurrent * 4) = 0;

    IF NOT should_be_precise AND OLD.max_concurrent > 16 THEN
      running_count := (SELECT COUNT(*) FROM (
        SELECT 1 as one FROM delayed_jobs WHERE strand = OLD.strand AND next_in_strand = 't' LIMIT OLD.max_concurrent
      ) subquery_for_count);
      should_lock := running_count < OLD.max_concurrent;
    END IF;

    IF should_lock THEN
      PERFORM pg_advisory_xact_lock(half_md5_as_bigint(OLD.strand));
    END IF;

    -- note that we don't really care if the row we're deleting has a singleton, or if it even
    -- matches the row(s) we're going to update. we just need to make sure that whatever
    -- singleton we grab isn't already running (which is a simple existence check, since
    -- the unique indexes ensure there is at most one singleton running, and one queued)
    update_query := 'UPDATE delayed_jobs SET next_in_strand=true WHERE id IN (
      SELECT id FROM delayed_jobs j2
        WHERE next_in_strand=false AND
          j2.strand=$1.strand AND
          (j2.singleton IS NULL OR NOT EXISTS (SELECT 1 FROM delayed_jobs j3 WHERE j3.singleton=j2.singleton AND j3.id<>j2.id AND (j3.locked_by IS NULL OR j3.locked_by = ''on hold'' OR j3.locked_by <> ''on hold'')))
        ORDER BY j2.strand_order_override ASC, j2.id ASC
        LIMIT ';

    IF should_be_precise THEN
      running_count := (SELECT COUNT(*) FROM (
        SELECT 1 FROM delayed_jobs WHERE strand = OLD.strand AND next_in_strand = 't' LIMIT OLD.max_concurrent
      ) s);
      IF running_count < OLD.max_concurrent THEN
        update_query := update_query || '($1.max_concurrent - $2)';
      ELSE
        -- we have too many running already; just bail
        RETURN OLD;
      END IF;
    ELSE
      update_query := update_query || '1';

      -- n-strands don't require precise ordering; we can make this query more performant
      IF OLD.max_concurrent > 1 THEN
        skip_locked := ' SKIP LOCKED';
      END IF;
    END IF;

    update_query := update_query || ' FOR UPDATE' || COALESCE(skip_locked, '') || ')';
    EXECUTE update_query USING OLD, running_count;
  END IF;

  IF OLD.singleton IS NOT NULL THEN
    PERFORM pg_advisory_xact_lock(half_md5_as_bigint(CONCAT('singleton:', OLD.singleton)));

    transition := EXISTS (SELECT 1 FROM delayed_jobs AS j1 WHERE j1.singleton = OLD.singleton AND j1.strand IS DISTINCT FROM OLD.strand AND locked_by IS NULL);

    IF transition THEN
      next_strand := (SELECT j1.strand FROM delayed_jobs AS j1 WHERE j1.singleton = OLD.singleton AND j1.strand IS DISTINCT FROM OLD.strand AND locked_by IS NULL AND j1.strand IS NOT NULL LIMIT 1);

      IF next_strand IS NOT NULL THEN
        -- if the singleton has a new strand defined, we need to lock it to ensure we obey n_strand constraints --
        IF NOT pg_try_advisory_xact_lock(half_md5_as_bigint(next_strand)) THEN
          -- a failure to acquire the lock means that another process already has it and will thus handle this singleton --
          RETURN OLD;
        END IF;
      END IF;
    ELSIF OLD.strand IS NOT NULL THEN
      -- if there is no transition and there is a strand then we have already handled this singleton in the case above --
      RETURN OLD;
    END IF;

    -- handles transitioning a singleton from stranded to not stranded --
    -- handles transitioning a singleton from unstranded to stranded --
    -- handles transitioning a singleton from strand A to strand B --
    -- these transitions are a relatively rare case, so we take a shortcut and --
    -- only start the next singleton if its strand does not currently have any running jobs --
    -- if it does, the next stranded job that finishes will start this singleton if it can --
    UPDATE delayed_jobs SET next_in_strand=true WHERE id IN (
      SELECT id FROM delayed_jobs j2
        WHERE next_in_strand=false AND
          j2.singleton=OLD.singleton AND
          j2.locked_by IS NULL AND
          (j2.strand IS NULL OR NOT EXISTS (SELECT 1 FROM delayed_jobs j3 WHERE j3.strand=j2.strand AND j3.id<>j2.id))
        FOR UPDATE
      );
  END IF;
  RETURN OLD;
END;
$$ LANGUAGE plpgsql SET search_path TO public;
CREATE TRIGGER delayed_jobs_after_delete_row_tr AFTER DELETE ON "public"."delayed_jobs" FOR EACH ROW WHEN ((OLD.strand IS NOT NULL OR OLD.singleton IS NOT NULL) AND OLD.next_in_strand=true) EXECUTE PROCEDURE "public"."delayed_jobs_after_delete_row_tr_fn"();
CREATE FUNCTION "public"."delayed_jobs_before_unlock_delete_conflicting_singletons_row_fn" () RETURNS trigger AS $$
BEGIN
  DELETE FROM delayed_jobs WHERE id<>OLD.id AND singleton=OLD.singleton AND locked_by IS NULL;
  RETURN NEW;
END;
$$ LANGUAGE plpgsql SET search_path TO public;
CREATE TRIGGER delayed_jobs_before_unlock_delete_conflicting_singletons_row_tr BEFORE UPDATE ON "public"."delayed_jobs" FOR EACH ROW WHEN (
  OLD.singleton IS NOT NULL AND
  OLD.singleton=NEW.singleton AND
  OLD.locked_by IS NOT NULL AND
  NEW.locked_by IS NULL) EXECUTE PROCEDURE "public"."delayed_jobs_before_unlock_delete_conflicting_singletons_row_fn"();
CREATE TABLE "public"."failed_jobs" ("id" bigserial primary key, "priority" integer DEFAULT 0, "attempts" integer DEFAULT 0, "handler" text, "last_error" text, "queue" character varying(255), "run_at" timestamp, "locked_at" timestamp, "failed_at" timestamp, "locked_by" character varying(255), "created_at" timestamp, "updated_at" timestamp, "tag" character varying(255), "max_attempts" integer, "strand" character varying(255), "shard_id" bigint, "original_job_id" bigint, "source" character varying(255), "expires_at" timestamp, "strand_order_override" integer DEFAULT 0 NOT NULL, "singleton" character varying, "requeued_job_id" bigint);
CREATE INDEX "index_failed_jobs_on_failed_at" ON "public"."failed_jobs" ("failed_at");
CREATE INDEX "index_failed_jobs_on_tag" ON "public"."failed_jobs" ("tag");
CREATE INDEX "index_failed_jobs_on_strand" ON "public"."failed_jobs" ("strand") WHERE strand IS NOT NULL;
CREATE INDEX "index_failed_jobs_on_shard_id" ON "public"."failed_jobs" ("shard_id");
CREATE INDEX "index_failed_jobs_on_singleton" ON "public"."failed_jobs" ("singleton") WHERE singleton IS NOT NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."failed_jobs" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."failed_jobs" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
-- migration 20101217224513 predeploy atomic SetReplicaIdentities
ALTER TABLE "public"."access_tokens" REPLICA IDENTITY USING INDEX "index_access_tokens_replica_identity";
ALTER TABLE "public"."accessibility_course_statistics" REPLICA IDENTITY USING INDEX "index_accessibility_course_statistics_replica_identity";
ALTER TABLE "public"."accessibility_issues" REPLICA IDENTITY USING INDEX "index_accessibility_issues_replica_identity";
ALTER TABLE "public"."accessibility_resource_scans" REPLICA IDENTITY USING INDEX "index_accessibility_resource_scans_replica_identity";
ALTER TABLE "public"."account_users" REPLICA IDENTITY USING INDEX "index_account_users_replica_identity";
ALTER TABLE "public"."accounts" REPLICA IDENTITY USING INDEX "index_accounts_replica_identity";
ALTER TABLE "public"."ai_conversations" REPLICA IDENTITY USING INDEX "index_ai_conversations_replica_identity";
ALTER TABLE "public"."ai_experiences" REPLICA IDENTITY USING INDEX "index_ai_experiences_replica_identity";
ALTER TABLE "public"."allocation_rules" REPLICA IDENTITY USING INDEX "index_allocation_rules_replica_identity";
ALTER TABLE "public"."asset_user_accesses" REPLICA IDENTITY USING INDEX "index_asset_user_accesses_replica_identity";
ALTER TABLE "public"."auditor_account_user_records" REPLICA IDENTITY USING INDEX "index_auditor_account_user_records_replica_identity";
ALTER TABLE "public"."auto_grade_results" REPLICA IDENTITY USING INDEX "index_auto_grade_results_replica_identity";
ALTER TABLE "public"."blackout_dates" REPLICA IDENTITY USING INDEX "index_blackout_dates_replica_identity";
ALTER TABLE "public"."block_editors" REPLICA IDENTITY USING INDEX "index_block_editors_replica_identity";
ALTER TABLE "public"."comment_bank_items" REPLICA IDENTITY USING INDEX "index_comment_bank_items_replica_identity";
ALTER TABLE "public"."content_tags" REPLICA IDENTITY USING INDEX "index_content_tags_replica_identity";
ALTER TABLE "public"."context_external_tools" REPLICA IDENTITY USING INDEX "index_context_external_tools_replica_identity";
ALTER TABLE "public"."course_account_associations" REPLICA IDENTITY USING INDEX "index_course_account_associations_replica_identity";
ALTER TABLE "public"."course_pace_module_items" REPLICA IDENTITY USING INDEX "index_course_pace_module_items_replica_identity";
ALTER TABLE "public"."course_paces" REPLICA IDENTITY USING INDEX "index_course_paces_replica_identity";
ALTER TABLE "public"."course_reports" REPLICA IDENTITY USING INDEX "index_course_reports_replica_identity";
ALTER TABLE "public"."course_sections" REPLICA IDENTITY USING INDEX "index_course_sections_replica_identity";
ALTER TABLE "public"."courses" REPLICA IDENTITY USING INDEX "index_courses_replica_identity";
ALTER TABLE "public"."custom_grade_statuses" REPLICA IDENTITY USING INDEX "index_custom_grade_statuses_replica_identity";
ALTER TABLE "public"."developer_key_account_bindings" REPLICA IDENTITY USING INDEX "index_developer_key_account_bindings_replica_identity";
ALTER TABLE "public"."developer_keys" REPLICA IDENTITY USING INDEX "index_developer_keys_replica_identity";
ALTER TABLE "public"."discussion_entries" REPLICA IDENTITY USING INDEX "index_discussion_entries_replica_identity";
ALTER TABLE "public"."discussion_entry_versions" REPLICA IDENTITY USING INDEX "index_discussion_entry_versions_replica_identity";
ALTER TABLE "public"."discussion_entry_participants" REPLICA IDENTITY USING INDEX "index_discussion_entry_participants_replica_identity";
ALTER TABLE "public"."discussion_topic_insight_entries" REPLICA IDENTITY USING INDEX "index_discussion_topic_insight_entries_replica_identity";
ALTER TABLE "public"."discussion_topic_insights" REPLICA IDENTITY USING INDEX "index_discussion_topic_insights_replica_identity";
ALTER TABLE "public"."discussion_topic_participants" REPLICA IDENTITY USING INDEX "index_discussion_topic_participants_replica_identity";
ALTER TABLE "public"."discussion_topics" REPLICA IDENTITY USING INDEX "index_discussion_topics_replica_identity";
ALTER TABLE "public"."discussion_topic_summaries" REPLICA IDENTITY USING INDEX "index_discussion_topic_summaries_replica_identity";
ALTER TABLE "public"."discussion_topic_summary_feedback" REPLICA IDENTITY USING INDEX "index_discussion_topic_summary_feedback_replica_identity";
ALTER TABLE "public"."enrollment_dates_overrides" REPLICA IDENTITY USING INDEX "index_enrollment_dates_overrides_replica_identity";
ALTER TABLE "public"."enrollment_states" REPLICA IDENTITY USING INDEX "index_enrollment_states_replica_identity";
ALTER TABLE "public"."enrollment_terms" REPLICA IDENTITY USING INDEX "index_enrollment_terms_replica_identity";
ALTER TABLE "public"."enrollments" REPLICA IDENTITY USING INDEX "index_enrollments_replica_identity";
ALTER TABLE "public"."estimated_durations" REPLICA IDENTITY USING INDEX "index_estimated_durations_replica_identity";
ALTER TABLE "public"."favorites" REPLICA IDENTITY USING INDEX "index_favorites_replica_identity";
ALTER TABLE "public"."folders" REPLICA IDENTITY USING INDEX "index_folders_replica_identity";
ALTER TABLE "public"."group_categories" REPLICA IDENTITY USING INDEX "index_group_categories_replica_identity";
ALTER TABLE "public"."group_memberships" REPLICA IDENTITY USING INDEX "index_group_memberships_replica_identity";
ALTER TABLE "public"."groups" REPLICA IDENTITY USING INDEX "index_groups_replica_identity";
ALTER TABLE "public"."inbox_settings" REPLICA IDENTITY USING INDEX "index_inbox_settings_replica_identity";
ALTER TABLE "public"."llm_responses" REPLICA IDENTITY USING INDEX "index_llm_responses_replica_identity";
ALTER TABLE "public"."lti_assets" REPLICA IDENTITY USING INDEX "index_lti_assets_replica_identity";
ALTER TABLE "public"."lti_asset_processor_eula_acceptances" REPLICA IDENTITY USING INDEX "index_lti_asset_processor_eula_acceptances_replica_identity";
ALTER TABLE "public"."lti_asset_processors" REPLICA IDENTITY USING INDEX "index_lti_asset_processors_replica_identity";
ALTER TABLE "public"."lti_asset_reports" REPLICA IDENTITY USING INDEX "index_lti_asset_reports_replica_identity";
ALTER TABLE "public"."lti_context_controls" REPLICA IDENTITY USING INDEX "index_lti_context_controls_replica_identity";
ALTER TABLE "public"."lti_import_histories" REPLICA IDENTITY USING INDEX "index_lti_import_histories_replica_identity";
ALTER TABLE "public"."lti_ims_registrations" REPLICA IDENTITY USING INDEX "index_lti_ims_registrations_replica_identity";
ALTER TABLE "public"."lti_line_items" REPLICA IDENTITY USING INDEX "index_lti_line_items_replica_identity";
ALTER TABLE "public"."lti_notice_handlers" REPLICA IDENTITY USING INDEX "index_lti_notice_handlers_replica_identity";
ALTER TABLE "public"."lti_overlays" REPLICA IDENTITY USING INDEX "index_lti_overlays_replica_identity";
ALTER TABLE "public"."lti_overlay_versions" REPLICA IDENTITY USING INDEX "index_lti_overlay_versions_replica_identity";
ALTER TABLE "public"."lti_registrations" REPLICA IDENTITY USING INDEX "index_lti_registrations_replica_identity";
ALTER TABLE "public"."lti_registration_account_bindings" REPLICA IDENTITY USING INDEX "index_lti_registration_account_bindings_replica_identity";
ALTER TABLE "public"."lti_registration_history_entries" REPLICA IDENTITY USING INDEX "index_lti_registration_history_entries_replica_identity";
ALTER TABLE "public"."lti_registration_update_requests" REPLICA IDENTITY USING INDEX "index_lti_registration_update_requests_replica_identity";
ALTER TABLE "public"."lti_resource_links" REPLICA IDENTITY USING INDEX "index_lti_resource_links_replica_identity";
ALTER TABLE "public"."lti_results" REPLICA IDENTITY USING INDEX "index_lti_results_replica_identity";
ALTER TABLE "public"."mentions" REPLICA IDENTITY USING INDEX "index_mentions_replica_identity";
ALTER TABLE "public"."microsoft_sync_groups" REPLICA IDENTITY USING INDEX "index_microsoft_sync_groups_replica_identity";
ALTER TABLE "public"."microsoft_sync_partial_sync_changes" REPLICA IDENTITY USING INDEX "index_microsoft_sync_partial_sync_changes_replica_identity";
ALTER TABLE "public"."microsoft_sync_user_mappings" REPLICA IDENTITY USING INDEX "index_microsoft_sync_user_mappings_replica_identity";
ALTER TABLE "public"."oauth_client_configs" REPLICA IDENTITY USING INDEX "index_oauth_client_configs_replica_identity";
ALTER TABLE "public"."originality_reports" REPLICA IDENTITY USING INDEX "index_originality_reports_replica_identity";
ALTER TABLE "public"."outcome_rollups" REPLICA IDENTITY USING INDEX "index_outcome_rollups_replica_identity";
ALTER TABLE "public"."pseudonyms" REPLICA IDENTITY USING INDEX "index_pseudonyms_replica_identity";
ALTER TABLE "public"."role_overrides" REPLICA IDENTITY USING INDEX "index_role_overrides_replica_identity";
ALTER TABLE "public"."roles" REPLICA IDENTITY USING INDEX "index_roles_replica_identity";
ALTER TABLE "public"."rubric_assessment_imports" REPLICA IDENTITY USING INDEX "index_rubric_assessment_imports_replica_identity";
ALTER TABLE "public"."rubric_criteria" REPLICA IDENTITY USING INDEX "index_rubric_criteria_replica_identity";
ALTER TABLE "public"."rubric_imports" REPLICA IDENTITY USING INDEX "index_rubric_imports_replica_identity";
ALTER TABLE "public"."scheduled_posts" REPLICA IDENTITY USING INDEX "index_scheduled_posts_replica_identity";
ALTER TABLE "public"."standard_grade_statuses" REPLICA IDENTITY USING INDEX "index_standard_grade_statuses_replica_identity";
ALTER TABLE "public"."submission_texts" REPLICA IDENTITY USING INDEX "index_submission_texts_replica_identity";
ALTER TABLE "public"."temporary_enrollment_pairings" REPLICA IDENTITY USING INDEX "index_temporary_enrollment_pairings_replica_identity";
ALTER TABLE "public"."user_account_associations" REPLICA IDENTITY USING INDEX "index_user_account_associations_replica_identity";
ALTER TABLE "public"."user_lmgb_outcome_orderings" REPLICA IDENTITY USING INDEX "index_user_lmgb_outcome_orderings_replica_identity";
ALTER TABLE "public"."users" REPLICA IDENTITY USING INDEX "index_users_replica_identity";
ALTER TABLE "public"."web_conference_participants" REPLICA IDENTITY USING INDEX "index_web_conference_participants_replica_identity";
ALTER TABLE "public"."web_conferences" REPLICA IDENTITY USING INDEX "index_web_conferences_replica_identity";
ALTER TABLE "public"."wiki_page_lookups" REPLICA IDENTITY USING INDEX "index_wiki_page_lookups_replica_identity";
-- migration 20111111214312 predeploy atomic LoadInitialData
-- migration 20141109202906 predeploy atomic CreateInitialPartitions
SET LOCAL statement_timeout TO '30000ms';
CREATE TABLE "public"."versions_0" ( LIKE "public"."versions" INCLUDING ALL, CHECK ("versionable_id" < 5000000) ) INHERITS ("public"."versions");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."versions_0" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."versions_0" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."versions_1" ( LIKE "public"."versions" INCLUDING ALL, CHECK ("versionable_id" >= 5000000 AND "versionable_id" < 10000000) ) INHERITS ("public"."versions");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."versions_1" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."versions_1" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
-- migration 20230901164455 predeploy atomic AddEmbeddings
CREATE EXTENSION IF NOT EXISTS vector SCHEMA public;
CREATE TABLE "public"."assignment_embeddings" ("id" bigserial primary key, "assignment_id" bigint NOT NULL CONSTRAINT "fk_rails_dc405db6a8" REFERENCES "public"."assignments" ("id"), "embedding" public.vector NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_fbc321e186" REFERENCES "public"."accounts" ("id"), "version" integer DEFAULT 1 NOT NULL);
CREATE INDEX "index_assignment_embeddings_on_assignment_id" ON "public"."assignment_embeddings" ("assignment_id");
CREATE UNIQUE INDEX "index_assignment_embeddings_replica_identity" ON "public"."assignment_embeddings" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."assignment_embeddings" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."assignment_embeddings" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."discussion_topic_embeddings" ("id" bigserial primary key, "discussion_topic_id" bigint NOT NULL CONSTRAINT "fk_rails_66fe96e018" REFERENCES "public"."discussion_topics" ("id"), "embedding" public.vector NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_dc971f2e7e" REFERENCES "public"."accounts" ("id"), "version" integer DEFAULT 1 NOT NULL);
CREATE INDEX "index_discussion_topic_embeddings_on_discussion_topic_id" ON "public"."discussion_topic_embeddings" ("discussion_topic_id");
CREATE UNIQUE INDEX "index_discussion_topic_embeddings_replica_identity" ON "public"."discussion_topic_embeddings" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."discussion_topic_embeddings" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."discussion_topic_embeddings" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TABLE "public"."wiki_page_embeddings" ("id" bigserial primary key, "wiki_page_id" bigint NOT NULL CONSTRAINT "fk_rails_1a3c630c9a" REFERENCES "public"."wiki_pages" ("id"), "embedding" public.vector NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_5224446af0" REFERENCES "public"."accounts" ("id"), "version" integer DEFAULT 1 NOT NULL);
CREATE INDEX "index_wiki_page_embeddings_on_wiki_page_id" ON "public"."wiki_page_embeddings" ("wiki_page_id");
CREATE UNIQUE INDEX "index_wiki_page_embeddings_replica_identity" ON "public"."wiki_page_embeddings" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."wiki_page_embeddings" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."wiki_page_embeddings" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
-- migration 20230901164555 predeploy atomic SetReplicaIdentityOnEmbeddings
ALTER TABLE "public"."assignment_embeddings" REPLICA IDENTITY USING INDEX "index_assignment_embeddings_replica_identity";
ALTER TABLE "public"."discussion_topic_embeddings" REPLICA IDENTITY USING INDEX "index_discussion_topic_embeddings_replica_identity";
ALTER TABLE "public"."wiki_page_embeddings" REPLICA IDENTITY USING INDEX "index_wiki_page_embeddings_replica_identity";
-- migration 20260107104152 predeploy atomic AddSubmittedAtToOutcomeRollups
ALTER TABLE "public"."outcome_rollups" ADD "submitted_at" timestamp(6);
-- migration 20260108080209 predeploy direct AddCloseTrackingToAccessibility
-- statement
ALTER TABLE "public"."accessibility_resource_scans" ADD "closed_at" timestamp(6);
-- statement
CREATE INDEX CONCURRENTLY IF NOT EXISTS "index_accessibility_resource_scans_on_closed_at" ON "public"."accessibility_resource_scans" ("closed_at") WHERE closed_at IS NOT NULL;
-- migration 20260108095838 predeploy atomic AddResultsCountToOutcomeRollups
ALTER TABLE "public"."outcome_rollups" ADD "results_count" integer DEFAULT 0 NOT NULL;
-- migration 20260108124701 predeploy atomic AddResolvedIssueCountToAccessibilityCourseStatistics
ALTER TABLE "public"."accessibility_course_statistics" ADD "resolved_issue_count" integer;
-- migration 20260108175600 predeploy atomic AddTitleToOutcomeRollups
ALTER TABLE "public"."outcome_rollups" ADD "title" character varying(255);
-- migration 20260109075404 predeploy direct AddClosedToAccessibilityIssuesWorkflowState
-- statement
ALTER TABLE "public"."accessibility_issues" RENAME CONSTRAINT chk_workflow_state_enum TO chk_workflow_state_enum_old;
-- statement
ALTER TABLE "public"."accessibility_issues" ADD CONSTRAINT chk_workflow_state_enum CHECK (workflow_state IN ('active', 'resolved', 'dismissed', 'closed')) NOT VALID;
-- statement
ALTER TABLE "public"."accessibility_issues" VALIDATE CONSTRAINT "chk_workflow_state_enum";
-- statement
ALTER TABLE "public"."accessibility_issues" DROP CONSTRAINT "chk_workflow_state_enum_old";
-- migration 20260109145051 predeploy atomic AddHidePointsToOutcomeRollups
ALTER TABLE "public"."outcome_rollups" ADD "hide_points" boolean DEFAULT FALSE NOT NULL;
-- migration 20260112133726 predeploy atomic AddIconToCustomGradeStatuses
ALTER TABLE "public"."custom_grade_statuses" ADD "icon" character varying(10);
-- migration 20260113133951 predeploy direct AddClosedIssueCountToAccessibilityCourseStatistics
-- statement
ALTER TABLE "public"."accessibility_course_statistics" ADD "closed_issue_count" integer;
-- migration 20260114191656 predeploy direct ReplaceIndexOnLtiToolConfigurationsDeveloperKeyId
-- statement
ALTER TABLE "public"."lti_tool_configurations" ALTER COLUMN "developer_key_id" DROP NOT NULL;
-- statement
CREATE UNIQUE INDEX CONCURRENTLY IF NOT EXISTS "index_lti_tool_configs_on_dev_key_id_and_lti_reg_id" ON "public"."lti_tool_configurations" ("developer_key_id", "lti_registration_id");
-- statement
DROP INDEX CONCURRENTLY IF EXISTS "public"."index_lti_tool_configurations_on_developer_key_id";
-- migration 20260120171905 predeploy atomic AddMigrateFromJobsShard
ALTER TABLE "public"."switchman_shards" ADD "migrate_from_delayed_jobs_shard_id" bigint;
CREATE INDEX IF NOT EXISTS "index_switchman_shards_on_migrate_from_delayed_jobs_shard_id" ON "public"."switchman_shards" ("migrate_from_delayed_jobs_shard_id");
ALTER TABLE "public"."switchman_shards" ADD CONSTRAINT "fk_rails_6577ee5d5b" FOREIGN KEY ("migrate_from_delayed_jobs_shard_id") REFERENCES "public"."switchman_shards" ("id");
-- migration 20260121221533 predeploy direct AddSpanishCollationForSortableNameIndex
-- statement
CREATE INDEX CONCURRENTLY IF NOT EXISTS "index_users_on_sortable_name_es" ON "public"."users" ((sortable_name COLLATE public."es-u-kn-true"), id);
-- migration 20260123151144 predeploy atomic CreateNavMenuLinks
CREATE TABLE "public"."nav_menu_links" ("id" bigserial primary key, "account_id" bigint CONSTRAINT "fk_rails_c5cdf56473" REFERENCES "public"."accounts" ("id"), "course_id" bigint CONSTRAINT "fk_rails_7de0661dc6" REFERENCES "public"."courses" ("id"), "label" character varying(255) NOT NULL, "url" character varying(2048) NOT NULL, "nav_type" character varying NOT NULL, "workflow_state" character varying(255) DEFAULT 'active' NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_a995aee1e1" REFERENCES "public"."accounts" ("id"), CONSTRAINT chk_require_context CHECK (((account_id IS NOT NULL)::int + (course_id IS NOT NULL)::int) = 1), CONSTRAINT chk_nav_type_enum CHECK (nav_type IN ('course', 'account', 'user')), CONSTRAINT chk_nav_type_matches_context CHECK ((nav_type = 'course') = (course_id IS NOT NULL)), CONSTRAINT chk_workflow_state_enum CHECK (workflow_state IN ('active', 'deleted')));
CREATE INDEX "idx_on_account_id_nav_type_workflow_state_2ada402f63" ON "public"."nav_menu_links" ("account_id", "nav_type", "workflow_state") WHERE account_id IS NOT NULL;
CREATE INDEX "idx_on_course_id_nav_type_workflow_state_2de487c61e" ON "public"."nav_menu_links" ("course_id", "nav_type", "workflow_state") WHERE course_id IS NOT NULL;
CREATE UNIQUE INDEX "index_nav_menu_links_replica_identity" ON "public"."nav_menu_links" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."nav_menu_links" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."nav_menu_links" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
-- migration 20260123151145 predeploy atomic SetReplicaIdentityOnNavMenuLinks
ALTER TABLE "public"."nav_menu_links" REPLICA IDENTITY USING INDEX "index_nav_menu_links_replica_identity";
-- migration 20260128083741 predeploy atomic IncreasePointsDeductedPrecision
ALTER TABLE "public"."submissions" ALTER COLUMN "points_deducted" TYPE decimal(12,2);
-- migration 20260130000001 predeploy atomic CreateAiExperienceContextFiles
CREATE TABLE "public"."ai_experience_context_files" ("id" bigserial primary key, "ai_experience_id" bigint NOT NULL CONSTRAINT "fk_rails_214d3c922f" REFERENCES "public"."ai_experiences" ("id"), "attachment_id" bigint NOT NULL CONSTRAINT "fk_rails_6e2bdb3374" REFERENCES "public"."attachments" ("id"), "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_cdc674994b" REFERENCES "public"."accounts" ("id"), "position" integer, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL);
CREATE INDEX "index_ai_experience_context_files_on_ai_experience_id" ON "public"."ai_experience_context_files" ("ai_experience_id");
CREATE INDEX "index_ai_experience_context_files_on_attachment_id" ON "public"."ai_experience_context_files" ("attachment_id");
CREATE UNIQUE INDEX "index_ai_experience_context_files_replica_identity" ON "public"."ai_experience_context_files" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_ai_exp_context_files_on_exp_and_attachment" ON "public"."ai_experience_context_files" ("ai_experience_id", "attachment_id");
CREATE INDEX "index_ai_exp_context_files_on_exp_and_position" ON "public"."ai_experience_context_files" ("ai_experience_id", "position");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."ai_experience_context_files" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."ai_experience_context_files" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
-- migration 20260130000003 predeploy atomic AddContextIndexStatusToAiExperiences
ALTER TABLE "public"."ai_experiences" ADD "context_index_status" character varying(255) DEFAULT 'not_started' NOT NULL;
ALTER TABLE "public"."ai_experiences" ADD CONSTRAINT ai_experiences_context_index_status_check CHECK (context_index_status IN ('not_started', 'in_progress', 'completed', 'failed')) NOT VALID;
ALTER TABLE "public"."ai_experiences" VALIDATE CONSTRAINT "ai_experiences_context_index_status_check";
-- migration 20260203185335 predeploy direct AddDomainIndicesToLtiTables
-- statement
CREATE INDEX CONCURRENTLY IF NOT EXISTS "index_lti_tool_configurations_on_lower_domain" ON "public"."lti_tool_configurations" (LOWER(domain)) WHERE domain IS NOT NULL;
-- statement
CREATE INDEX CONCURRENTLY IF NOT EXISTS "index_lti_ims_registrations_on_lower_domain" ON "public"."lti_ims_registrations" (LOWER(lti_tool_configuration->>'domain')) WHERE lti_tool_configuration->>'domain' IS NOT NULL;
-- migration 20260206191910 predeploy atomic SetReplicaIdentityOnAiExperienceContextFiles
ALTER TABLE "public"."ai_experience_context_files" REPLICA IDENTITY USING INDEX "index_ai_experience_context_files_replica_identity";
-- migration 20260209153014 predeploy atomic AddNavTypeColumnsToNavMenuLinks
ALTER TABLE "public"."nav_menu_links" ALTER COLUMN "nav_type" SET DEFAULT 'course', ADD "course_nav" boolean DEFAULT TRUE NOT NULL, ADD "account_nav" boolean DEFAULT FALSE NOT NULL, ADD "user_nav" boolean DEFAULT FALSE NOT NULL;
ALTER TABLE "public"."nav_menu_links" ADD CONSTRAINT chk_at_least_one_nav_type CHECK ((course_nav OR account_nav OR user_nav));
ALTER TABLE "public"."nav_menu_links" ADD CONSTRAINT chk_course_id_implies_only_course_nav CHECK ((course_id IS NULL) OR (account_nav = false AND user_nav = false));
CREATE INDEX "index_course_id_and_workflow_state" ON "public"."nav_menu_links" ("course_id", "workflow_state") WHERE course_id IS NOT NULL;
CREATE INDEX "index_account_id_and_workflow_state" ON "public"."nav_menu_links" ("account_id", "workflow_state", "course_nav") WHERE account_id IS NOT NULL;
-- migration 20260209155052 predeploy atomic AddCareerLearningLibraryOnlyToCourses
ALTER TABLE "public"."courses" ADD "career_learning_library_only" boolean DEFAULT FALSE NOT NULL;
-- migration 20260219112620 predeploy atomic AddExternalIdAndWorkflowStateToMediaTracks
ALTER TABLE "public"."media_tracks" ADD "external_id" character varying(255), ADD "workflow_state" character varying(255) DEFAULT 'ready' NOT NULL;
ALTER TABLE "public"."media_tracks" ADD CONSTRAINT chk_workflow_state_enum CHECK (workflow_state IN ('ready', 'failed', 'processing'));
-- migration 20260219112621 predeploy direct AddWorkflowStateIndexesToMediaTracks
-- statement
CREATE INDEX CONCURRENTLY IF NOT EXISTS "index_media_tracks_on_media_object_id_and_workflow_state" ON "public"."media_tracks" ("media_object_id", "workflow_state");
-- statement
CREATE INDEX CONCURRENTLY IF NOT EXISTS "index_media_tracks_on_attachment_id_and_workflow_state" ON "public"."media_tracks" ("attachment_id", "workflow_state") WHERE attachment_id IS NOT NULL;
-- migration 20260226211611 predeploy direct AddMigrationIdToNavMenuLinks
-- statement
ALTER TABLE "public"."nav_menu_links" ADD "migration_id" character varying(255);
-- statement
CREATE INDEX CONCURRENTLY IF NOT EXISTS "index_nav_menu_links_on_course_id_and_migration_id" ON "public"."nav_menu_links" ("course_id", "migration_id") WHERE migration_id IS NOT NULL;
-- migration 20260302142034 predeploy atomic AddLLMConversationServiceDocumentIdToAiExperienceContextFiles
ALTER TABLE "public"."ai_experience_context_files" ADD "llm_conversation_service_document_id" character varying(255);
-- migration 20260304120000 predeploy atomic AddViewerRestrictionsToMediaObjects
ALTER TABLE "public"."media_objects" ADD "viewer_restrictions" jsonb DEFAULT '{}' NOT NULL;
-- migration 20260306122857 predeploy atomic CreateExternalContentReferences
CREATE TABLE "public"."external_content_references" ("id" bigserial primary key, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_4fbc20ac20" REFERENCES "public"."accounts" ("id"), "wiki_page_id" bigint CONSTRAINT "fk_rails_ffad1bdb6e" REFERENCES "public"."wiki_pages" ("id"), "content_id" character varying(255) NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, CONSTRAINT chk_require_context CHECK (((wiki_page_id IS NOT NULL)::int) = 1));
CREATE INDEX "index_external_content_references_on_wiki_page_id" ON "public"."external_content_references" ("wiki_page_id") WHERE wiki_page_id IS NOT NULL;
CREATE UNIQUE INDEX "index_external_content_references_replica_identity" ON "public"."external_content_references" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."external_content_references" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."external_content_references" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
-- migration 20260306122858 predeploy atomic SetReplicaIdentityOnExternalContentReferences
ALTER TABLE "public"."external_content_references" REPLICA IDENTITY USING INDEX "index_external_content_references_replica_identity";
-- migration 20260310212507 predeploy atomic AddLockDeployingToLtiRegistrations
ALTER TABLE "public"."lti_registrations" ADD "lock_deploying" boolean DEFAULT FALSE NOT NULL;
-- migration 20260312091756 predeploy atomic CreateInstitutionalTagCategories
CREATE TABLE "public"."institutional_tag_categories" ("id" bigserial primary key, "name" character varying(255) NOT NULL, "description" text, "account_id" bigint NOT NULL CONSTRAINT "fk_rails_05d0110ada" REFERENCES "public"."accounts" ("id"), "workflow_state" character varying(255) DEFAULT 'active' NOT NULL, "sis_source_id" character varying(255), "sis_batch_id" bigint CONSTRAINT "fk_rails_78e58eed60" REFERENCES "public"."sis_batches" ("id"), "stuck_sis_fields" character varying(255), "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_07ec1bbdf6" REFERENCES "public"."accounts" ("id"), "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, CONSTRAINT chk_workflow_state_enum CHECK (workflow_state IN ('active', 'deleted')));
CREATE INDEX "index_institutional_tag_categories_on_account_id" ON "public"."institutional_tag_categories" ("account_id");
CREATE INDEX "index_institutional_tag_categories_on_sis_batch_id" ON "public"."institutional_tag_categories" ("sis_batch_id") WHERE sis_batch_id IS NOT NULL;
CREATE UNIQUE INDEX "index_institutional_tag_categories_replica_identity" ON "public"."institutional_tag_categories" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_inst_tag_categories_on_sis_source_id_root_acct" ON "public"."institutional_tag_categories" ("sis_source_id", "root_account_id") WHERE sis_source_id IS NOT NULL;
CREATE UNIQUE INDEX "index_inst_tag_categories_on_root_acct_lower_name_active" ON "public"."institutional_tag_categories" (root_account_id, LOWER(name)) WHERE workflow_state = 'active';
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."institutional_tag_categories" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."institutional_tag_categories" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
-- migration 20260312092250 predeploy atomic SetReplicaIdentityOnInstitutionalTagCategories
ALTER TABLE "public"."institutional_tag_categories" REPLICA IDENTITY USING INDEX "index_institutional_tag_categories_replica_identity";
-- migration 20260312092459 predeploy atomic CreateInstitutionalTags
CREATE TABLE "public"."institutional_tags" ("id" bigserial primary key, "name" character varying(255) NOT NULL, "description" text NOT NULL, "sis_source_id" character varying(255), "category_id" bigint NOT NULL CONSTRAINT "fk_rails_eed17ee0c4" REFERENCES "public"."institutional_tag_categories" ("id"), "sis_batch_id" bigint CONSTRAINT "fk_rails_8541a7a3b8" REFERENCES "public"."sis_batches" ("id"), "stuck_sis_fields" character varying(255), "workflow_state" character varying(255) DEFAULT 'active' NOT NULL, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_cbb59d50e5" REFERENCES "public"."accounts" ("id"), "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, CONSTRAINT chk_workflow_state_enum CHECK (workflow_state IN ('active', 'deleted')));
CREATE INDEX "index_institutional_tags_on_category_id" ON "public"."institutional_tags" ("category_id");
CREATE INDEX "index_institutional_tags_on_sis_batch_id" ON "public"."institutional_tags" ("sis_batch_id") WHERE sis_batch_id IS NOT NULL;
CREATE UNIQUE INDEX "index_institutional_tags_replica_identity" ON "public"."institutional_tags" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_inst_tags_on_root_acct_lower_name_active" ON "public"."institutional_tags" (root_account_id, LOWER(name)) WHERE workflow_state = 'active';
CREATE UNIQUE INDEX "index_inst_tags_on_sis_source_id_root_acct" ON "public"."institutional_tags" ("sis_source_id", "root_account_id") WHERE sis_source_id IS NOT NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."institutional_tags" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."institutional_tags" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
-- migration 20260312092551 predeploy atomic SetReplicaIdentityOnInstitutionalTags
ALTER TABLE "public"."institutional_tags" REPLICA IDENTITY USING INDEX "index_institutional_tags_replica_identity";
-- migration 20260312100330 predeploy atomic CreateInstitutionalTagAssociations
CREATE TABLE "public"."institutional_tag_associations" ("id" bigserial primary key, "institutional_tag_id" bigint NOT NULL CONSTRAINT "fk_rails_db38e92942" REFERENCES "public"."institutional_tags" ("id"), "user_id" bigint CONSTRAINT "fk_rails_cd49df131f" REFERENCES "public"."users" ("id"), "course_id" bigint CONSTRAINT "fk_rails_5979e15f3e" REFERENCES "public"."courses" ("id"), "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_bc67dbd50e" REFERENCES "public"."accounts" ("id"), "sis_source_id" character varying(255), "sis_batch_id" bigint CONSTRAINT "fk_rails_42631f1183" REFERENCES "public"."sis_batches" ("id"), "stuck_sis_fields" character varying(255), "workflow_state" character varying(255) DEFAULT 'active' NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, CONSTRAINT chk_require_context CHECK (((course_id IS NOT NULL)::int + (user_id IS NOT NULL)::int) = 1), CONSTRAINT chk_workflow_state_enum CHECK (workflow_state IN ('active', 'deleted')));
CREATE INDEX "index_institutional_tag_associations_on_institutional_tag_id" ON "public"."institutional_tag_associations" ("institutional_tag_id");
CREATE INDEX "index_institutional_tag_associations_on_user_id" ON "public"."institutional_tag_associations" ("user_id") WHERE user_id IS NOT NULL;
CREATE INDEX "index_institutional_tag_associations_on_course_id" ON "public"."institutional_tag_associations" ("course_id") WHERE course_id IS NOT NULL;
CREATE INDEX "index_institutional_tag_associations_on_sis_batch_id" ON "public"."institutional_tag_associations" ("sis_batch_id") WHERE sis_batch_id IS NOT NULL;
CREATE UNIQUE INDEX "index_institutional_tag_associations_replica_identity" ON "public"."institutional_tag_associations" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_inst_tag_assoc_unique_user_tag" ON "public"."institutional_tag_associations" ("user_id", "institutional_tag_id") WHERE user_id IS NOT NULL AND workflow_state <> 'deleted';
CREATE UNIQUE INDEX "index_inst_tag_assoc_unique_course_tag" ON "public"."institutional_tag_associations" ("course_id", "institutional_tag_id") WHERE course_id IS NOT NULL AND workflow_state <> 'deleted';
CREATE INDEX "index_inst_tag_assoc_on_tag_id_user_id" ON "public"."institutional_tag_associations" ("institutional_tag_id", "user_id") WHERE user_id IS NOT NULL;
CREATE INDEX "index_inst_tag_assoc_on_tag_id_course_id" ON "public"."institutional_tag_associations" ("institutional_tag_id", "course_id") WHERE course_id IS NOT NULL;
CREATE UNIQUE INDEX "index_inst_tag_assoc_on_sis_source_id_root_acct" ON "public"."institutional_tag_associations" ("sis_source_id", "root_account_id") WHERE sis_source_id IS NOT NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."institutional_tag_associations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."institutional_tag_associations" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
-- migration 20260312100510 predeploy atomic SetReplicaIdentityOnInstitutionalTagAssociations
ALTER TABLE "public"."institutional_tag_associations" REPLICA IDENTITY USING INDEX "index_institutional_tag_associations_replica_identity";
-- migration 20260326120000 predeploy atomic AddCommentToDiscussionTopicSummaryFeedback
ALTER TABLE "public"."discussion_topic_summary_feedback" ADD "comment" text;
-- migration 20260326140109 predeploy atomic CreateTranslationFeedback
CREATE TABLE "public"."translation_feedback" ("id" bigserial primary key, "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_afe1dcdf79" REFERENCES "public"."accounts" ("id"), "user_id" bigint NOT NULL CONSTRAINT "fk_rails_4a26a60c80" REFERENCES "public"."users" ("id"), "course_id" bigint CONSTRAINT "fk_rails_ee4283fd88" REFERENCES "public"."courses" ("id"), "discussion_topic_id" bigint CONSTRAINT "fk_rails_0dd199b1e8" REFERENCES "public"."discussion_topics" ("id"), "discussion_entry_id" bigint CONSTRAINT "fk_rails_e1ee849d5b" REFERENCES "public"."discussion_entries" ("id"), "target_language" character varying(16) NOT NULL, "liked" boolean DEFAULT FALSE NOT NULL, "disliked" boolean DEFAULT FALSE NOT NULL, "feedback_notes" text, "feature_slug" character varying(255), "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, CONSTRAINT chk_require_context CHECK (((course_id IS NOT NULL)::int) = 1), CONSTRAINT chk_require_content CHECK (((discussion_entry_id IS NOT NULL)::int + (discussion_topic_id IS NOT NULL)::int) = 1), CONSTRAINT chk_translation_feedback_liked_disliked CHECK (NOT (liked AND disliked)));
CREATE INDEX "index_translation_feedback_on_user_id" ON "public"."translation_feedback" ("user_id");
CREATE INDEX "index_translation_feedback_on_course_id" ON "public"."translation_feedback" ("course_id") WHERE course_id IS NOT NULL;
CREATE UNIQUE INDEX "index_translation_feedback_replica_identity" ON "public"."translation_feedback" ("root_account_id", "id");
CREATE UNIQUE INDEX "index_translation_feedback_topic_uniqueness" ON "public"."translation_feedback" ("discussion_topic_id", "target_language", "user_id") WHERE discussion_topic_id IS NOT NULL;
CREATE UNIQUE INDEX "index_translation_feedback_entry_uniqueness" ON "public"."translation_feedback" ("discussion_entry_id", "target_language", "user_id") WHERE discussion_entry_id IS NOT NULL;
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."translation_feedback" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."translation_feedback" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
-- migration 20260326140110 predeploy atomic SetReplicaIdentityOnTranslationFeedback
ALTER TABLE "public"."translation_feedback" REPLICA IDENTITY USING INDEX "index_translation_feedback_replica_identity";
-- migration 20260331080000 predeploy atomic CreateCanvasCareerUserExperiences
CREATE TABLE "public"."canvas_career_user_experiences" ("id" bigserial primary key, "user_id" bigint NOT NULL CONSTRAINT "fk_rails_89e688dcc0" REFERENCES "public"."users" ("id"), "root_account_id" bigint NOT NULL CONSTRAINT "fk_rails_529c739885" REFERENCES "public"."accounts" ("id"), "workflow_state" character varying(255) DEFAULT 'active' NOT NULL, "created_at" timestamp(6) NOT NULL, "updated_at" timestamp(6) NOT NULL, CONSTRAINT chk_workflow_state_enum CHECK (workflow_state IN ('active', 'deleted')));
CREATE INDEX "index_canvas_career_user_experiences_on_user_id" ON "public"."canvas_career_user_experiences" ("user_id");
CREATE UNIQUE INDEX "index_career_user_exp_on_user_root_account_active" ON "public"."canvas_career_user_experiences" ("user_id", "root_account_id") WHERE workflow_state = 'active';
CREATE UNIQUE INDEX "index_canvas_career_user_experiences_replica_identity" ON "public"."canvas_career_user_experiences" ("root_account_id", "id");
CREATE TRIGGER guard_excessive_updates AFTER UPDATE ON "public"."canvas_career_user_experiences" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
CREATE TRIGGER guard_excessive_deletes AFTER DELETE ON "public"."canvas_career_user_experiences" REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE PROCEDURE "public"."guard_excessive_updates"();
-- migration 20260331080001 predeploy atomic SetReplicaIdentityCanvasCareerUserExperiences
ALTER TABLE "public"."canvas_career_user_experiences" REPLICA IDENTITY USING INDEX "index_canvas_career_user_experiences_replica_identity";
-- migration 20260331180231 predeploy atomic AddSuspensionNotifications
-- migration 20260409105130 predeploy direct AddAppIdToLtiTables
-- statement
ALTER TABLE "public"."context_external_tools" ADD "app_id" bigint;
-- statement
CREATE INDEX CONCURRENTLY "index_context_external_tools_on_app_id" ON "public"."context_external_tools" ("app_id") WHERE app_id IS NOT NULL;
-- statement
ALTER TABLE "public"."context_external_tools" ADD CONSTRAINT "fk_rails_0d342aaf7f" FOREIGN KEY ("app_id") REFERENCES "public"."lti_registrations" ("id");
-- statement
ALTER TABLE "public"."lti_context_controls" ADD "app_id" bigint;
-- statement
CREATE INDEX CONCURRENTLY "index_lti_context_controls_on_app_id" ON "public"."lti_context_controls" ("app_id") WHERE app_id IS NOT NULL;
-- statement
ALTER TABLE "public"."lti_context_controls" ADD CONSTRAINT "fk_rails_639e8f9586" FOREIGN KEY ("app_id") REFERENCES "public"."lti_registrations" ("id");
-- statement
ALTER TABLE "public"."lti_registration_history_entries" ADD "app_id" bigint;
-- statement
CREATE INDEX CONCURRENTLY "index_lti_registration_history_entries_on_app_id" ON "public"."lti_registration_history_entries" ("app_id") WHERE app_id IS NOT NULL;
-- statement
ALTER TABLE "public"."lti_registration_history_entries" ADD CONSTRAINT "fk_rails_74c8d40ecd" FOREIGN KEY ("app_id") REFERENCES "public"."lti_registrations" ("id");
-- migration 20260410213846 predeploy atomic AddWorkflowStateToLtiToolConfigurations
ALTER TABLE "public"."lti_tool_configurations" ADD "workflow_state" character varying(32) DEFAULT 'active' NOT NULL;
ALTER TABLE "public"."lti_tool_configurations" ADD CONSTRAINT chk_workflow_state_enum CHECK (workflow_state IN ('active', 'deleted'));
-- migration 20260427000000 predeploy atomic AddAccessTokenExpiringSoonNotification
-- migration 937157303960263479 predeploy atomic RegenerateBrandFilesBasedOnNewDefaultsPredeploy
-- migration 20260112133727 postdeploy atomic DataFixupBackfillCustomGradeStatusIcons
-- migration 20260113135348 postdeploy atomic RemoveEquellaEndpointFromAccounts
ALTER TABLE "public"."accounts" DROP COLUMN "equella_endpoint";
-- migration 20260127134738 postdeploy atomic AddAccessOakTeacherPermission
-- migration 20260203134857 postdeploy atomic DataFixupRevertExternalToolsShowScopes
-- migration 20260209153023 postdeploy atomic RemoveNavTypeFromNavMenuLinks
ALTER TABLE "public"."nav_menu_links" ALTER COLUMN "course_nav" SET DEFAULT FALSE;
DROP INDEX  "public"."idx_on_account_id_nav_type_workflow_state_2ada402f63";
DROP INDEX  "public"."idx_on_course_id_nav_type_workflow_state_2de487c61e";
ALTER TABLE "public"."nav_menu_links" DROP CONSTRAINT "chk_nav_type_matches_context";
ALTER TABLE "public"."nav_menu_links" DROP CONSTRAINT "chk_nav_type_enum";
ALTER TABLE "public"."nav_menu_links" DROP COLUMN "nav_type";
-- migration 20260210234646 postdeploy atomic DataFixupClearEmptyArrayPublicJwkOnDeveloperKeys
-- migration 20260210235011 postdeploy atomic DataFixupCleanLtiToolConfigurations
-- migration 20260211161100 postdeploy atomic RemoveRegistrationOverlayFromLtiIMSRegistrations
ALTER TABLE "public"."lti_ims_registrations" DROP COLUMN "registration_overlay";
-- migration 20260213115455 postdeploy atomic ApplyOverlaysToManualRegistrations
-- migration 20260213140311 postdeploy direct AddContextIdIdIndexToDiscussionTopics
-- statement
CREATE INDEX CONCURRENTLY IF NOT EXISTS "index_discussion_topics_on_context_id_and_id" ON "public"."discussion_topics" ("context_id", "id");
-- migration 20260217175943 postdeploy direct EnsureUniqueAccountUsers
-- statement
CREATE UNIQUE INDEX CONCURRENTLY IF NOT EXISTS "index_account_users_on_user_id_and_role_id_and_account_id" ON "public"."account_users" ("user_id", "role_id", "account_id");
-- statement
DROP INDEX CONCURRENTLY IF EXISTS "public"."index_account_users_on_user_id";
-- migration 20260218150746 postdeploy atomic MoveAttachmentAssociationsToReplacedAttachments
-- migration 20260219153700 postdeploy atomic AddManageNavMenuLinksPermission
-- migration 20260219210047 postdeploy atomic DataFixupRemoveCovidHelpLink
-- migration 20260224132152 postdeploy atomic DataFixupCreateMissingSubAssignmentSubmissions2
-- migration 20260225120000 postdeploy direct AddOnDeleteNullToLtiAssetsSubmissionFk
-- statement
ALTER TABLE "public"."lti_assets" DROP CONSTRAINT "fk_rails_cae0bd4b77";
-- statement
ALTER TABLE "public"."lti_assets" ADD CONSTRAINT "fk_rails_cae0bd4b77" FOREIGN KEY ("submission_id") REFERENCES "public"."submissions" ("id") ON DELETE SET NULL NOT VALID;
-- statement
ALTER TABLE "public"."lti_assets" VALIDATE CONSTRAINT "fk_rails_cae0bd4b77";
-- migration 20260227111852 postdeploy direct FixLtiContextControlPaths
-- migration 20260303134706 postdeploy atomic CreateAttachmentAssociationsForAllAssets
-- migration 20260305164608 postdeploy direct UpdateDeveloperKeyScopes
-- migration 20260310132747 postdeploy direct AddIndexToEnrollmentForCourseIdType
-- statement
CREATE INDEX CONCURRENTLY IF NOT EXISTS "index_enrollments_course_id_type" ON "public"."enrollments" ("course_id", "type");
-- migration 20260310150000 postdeploy atomic DataFixupRemoveSyllabusExternalLinkEnhancements
-- migration 20260311102627 postdeploy atomic DataFixupPopulateSamlMetadata
-- migration 20260313170132 postdeploy direct AddAssessmentRequestIdDraftIndexToSubmissionComments
-- statement
CREATE INDEX CONCURRENTLY IF NOT EXISTS "index_submission_comments_on_assessment_request_id_and_draft" ON "public"."submission_comments" ("assessment_request_id", "draft");
-- migration 20260323000002 postdeploy atomic BackfillInheritedRegistrations
-- migration 20260323204955 postdeploy direct AddIndexForCompositeSearchOnUsers
-- statement
CREATE INDEX CONCURRENTLY IF NOT EXISTS "index_gin_trgm_users_composite_search" ON "public"."users" USING gin ((
                  coalesce(lower(name), '') || ' ' ||
                  coalesce(lower(short_name), '')
                ) public.gin_trgm_ops) WHERE workflow_state IN ('registered', 'pre_registered');
-- migration 20260325201852 postdeploy atomic DataFixupBackfillForcedOnRegistrations
-- migration 20260327005556 postdeploy atomic ReRunAddAttachmentAssociationsToAssets
-- migration 20260327120000 postdeploy atomic DataFixupSetLtiRegistrationInactiveForOffBinding
-- migration 20260327163255 postdeploy direct AddAssociationIndexToLearningOutcomeResults
-- statement
CREATE INDEX CONCURRENTLY IF NOT EXISTS "index_lor_on_association_id_and_type" ON "public"."learning_outcome_results" ("association_id", "association_type") WHERE association_id IS NOT NULL;
-- migration 20260331085239 postdeploy atomic AddDiscussionPermissions
-- migration 20260331085240 postdeploy atomic AddManageCourseNavigationPermission
-- migration 20260331085241 postdeploy atomic AddManageCourseFeatureOptionsPermission
-- migration 20260331183954 postdeploy atomic BackfillManageRulesPermissions
-- migration 20260401000210 postdeploy atomic AddAttachmentAssociationsToConversationMessages
-- migration 20260413112932 postdeploy direct AddArchivedIndexesToInstitutionalTags
-- statement
CREATE INDEX CONCURRENTLY IF NOT EXISTS "idx_inst_tag_categories_archived" ON "public"."institutional_tag_categories" ("root_account_id") WHERE workflow_state = 'deleted';
-- statement
CREATE INDEX CONCURRENTLY IF NOT EXISTS "idx_institutional_tags_archived" ON "public"."institutional_tags" ("root_account_id") WHERE workflow_state = 'deleted';
-- statement
CREATE INDEX CONCURRENTLY IF NOT EXISTS "idx_institutional_tags_category_archived" ON "public"."institutional_tags" ("category_id") WHERE workflow_state = 'deleted';
-- statement
CREATE INDEX CONCURRENTLY IF NOT EXISTS "idx_inst_tag_assoc_tag_active" ON "public"."institutional_tag_associations" ("institutional_tag_id") WHERE workflow_state = 'active';
-- statement
CREATE INDEX CONCURRENTLY IF NOT EXISTS "idx_inst_tag_assoc_course_archived" ON "public"."institutional_tag_associations" ("course_id") WHERE course_id IS NOT NULL AND workflow_state = 'deleted';
-- migration 20260414125014 postdeploy direct AddPartialIndexOnNotDeletedUserNames
-- statement
CREATE INDEX CONCURRENTLY IF NOT EXISTS "index_gin_trgm_users_composite_search_not_deleted" ON "public"."users" USING gin ((
                coalesce(lower(name), '') || ' ' ||
                coalesce(lower(short_name), '')
              ) public.gin_trgm_ops) WHERE workflow_state <> 'deleted';
-- migration 20260415105139 postdeploy direct AddAssociatedAssetIndexForUpdateLearningOutcomeResults
-- statement
CREATE INDEX CONCURRENTLY IF NOT EXISTS "lor_associated_asset_idx" ON "public"."learning_outcome_results" ("associated_asset_id", "associated_asset_type") WHERE associated_asset_id IS NOT NULL;
-- migration 20260422164602 postdeploy atomic DataFixupRecalculateAdminEnrollmentStatesForCourseDatesRegression
-- migration 20260423175344 postdeploy direct AddPartialIndexOnCourseAccountAssociationsWithoutSection
-- statement
CREATE INDEX CONCURRENTLY IF NOT EXISTS "index_caa_on_account_id_and_course_id_without_section" ON "public"."course_account_associations" ("account_id", "course_id") WHERE course_section_id IS NULL;
-- migration 20260428154114 postdeploy direct AddCascadeRestoreIndexesToInstitutionalTags
-- statement
CREATE INDEX CONCURRENTLY IF NOT EXISTS "idx_inst_tag_assoc_tag_archived_updated_at" ON "public"."institutional_tag_associations" ("institutional_tag_id", "updated_at") WHERE workflow_state = 'deleted';
-- statement
CREATE INDEX CONCURRENTLY IF NOT EXISTS "idx_inst_tags_category_archived_updated_at" ON "public"."institutional_tags" ("category_id", "updated_at") WHERE workflow_state = 'deleted';
-- migration 937157303960263480 postdeploy atomic RegenerateBrandFilesBasedOnNewDefaultsPostdeploy
-- migration 99999999999999999999 postdeploy direct EnsureTestDbEmpty
