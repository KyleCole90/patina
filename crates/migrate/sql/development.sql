INSERT INTO "enrollment_terms" ("id", "root_account_id", "created_at", "updated_at", "workflow_state") VALUES (0, 0, now(), now(), 'deleted');
INSERT INTO "courses" ("id", "name", "account_id", "workflow_state", "uuid", "allow_student_wiki_edits", "created_at", "updated_at", "course_code", "default_view", "root_account_id", "enrollment_term_id", "stuck_sis_fields") VALUES (0, 'Unnamed Course', 0, 'deleted', left(replace(gen_random_uuid()::text || gen_random_uuid()::text, '-', ''),40), FALSE, now(), now(), 'Unnamed', 'modules', 0, 0, 'account_id,course_code,enrollment_term_id,name,workflow_state');
INSERT INTO "post_policies" ("course_id", "created_at", "updated_at", "root_account_id") VALUES (0, now(), now(), 0);
INSERT INTO "course_account_associations" ("course_id", "account_id", "depth", "created_at", "updated_at", "root_account_id") VALUES (0, 0, 0, now(), now(), 0);
INSERT INTO "brand_configs" ("md5", "variables", "share", "name", "created_at") VALUES ('a1f113321fa024e7a14cb0948597a2a4', '---
ic-brand-primary: "#E66135"
ic-brand-button--primary-bgd: "#4A90E2"
ic-link-color: "#4A90E2"
ic-brand-global-nav-bgd: "#4A90E2"
ic-brand-global-nav-logo-bgd: "#3B73B4"
', TRUE, 'K12 Theme', now());
INSERT INTO "shared_brand_configs" ("name", "brand_config_md5", "created_at", "updated_at") VALUES ('K12 Theme', 'a1f113321fa024e7a14cb0948597a2a4', now(), now());
INSERT INTO "brand_configs" ("md5", "variables", "share", "name", "created_at") VALUES ('3f38c01c65835e7de842d709a89ec3e8', '---
ic-brand-primary: "#2773e2"
ic-brand-button--secondary-bgd: "#4d4d4d"
ic-link-color: "#1d6adb"
ic-brand-global-nav-bgd: "#f2f2f2"
ic-brand-global-nav-ic-icon-svg-fill: "#444444"
ic-brand-global-nav-menu-item__text-color: "#444444"
ic-brand-global-nav-avatar-border: "#444444"
ic-brand-global-nav-logo-bgd: "#4d4d4d"
ic-brand-watermark-opacity: ''1''
ic-brand-Login-body-bgd-color: "#f2f2f2"
ic-brand-Login-body-bgd-shadow-color: "#f2f2f2"
ic-brand-Login-Content-bgd-color: "#ffffff"
ic-brand-Login-Content-border-color: "#efefef"
ic-brand-Login-Content-label-text-color: "#444444"
ic-brand-Login-Content-password-text-color: "#444444"
ic-brand-Login-Content-button-bgd: "#2773e2"
ic-brand-Login-footer-link-color: "#2773e2"
ic-brand-Login-instructure-logo: "#aaaaaa"
', TRUE, 'Minimalist Theme', now());
INSERT INTO "shared_brand_configs" ("name", "brand_config_md5", "created_at", "updated_at") VALUES ('Minimalist Theme', '3f38c01c65835e7de842d709a89ec3e8', now(), now());
INSERT INTO "brand_configs" ("md5", "variables", "share", "name", "created_at") VALUES ('7845907c6e76db998e5f24d63aca97b5', '---
ic-brand-primary: "#d12e2e"
ic-link-color: "#b52828"
ic-brand-global-nav-bgd: "#262626"
ic-brand-global-nav-ic-icon-svg-fill: "#d43c3c"
ic-brand-global-nav-menu-item__text-color--active: "#d12e2e"
ic-brand-global-nav-menu-item__badge-bgd: "#128812"
ic-brand-global-nav-logo-bgd: "#d12e2e"
ic-brand-watermark-opacity: ''1''
ic-brand-Login-body-bgd-color: "#d12e2e"
ic-brand-Login-body-bgd-shadow-color: "#d12e2e"
ic-brand-Login-Content-bgd-color: "#262626"
ic-brand-Login-Content-border-color: "#262626"
ic-brand-Login-Content-password-text-color: "#dddddd"
ic-brand-Login-Content-button-bgd: "#d12e2e"
ic-brand-Login-footer-link-color: "#dddddd"
ic-brand-Login-footer-link-color-hover: "#cccccc"
ic-brand-Login-instructure-logo: "#cccccc"
', TRUE, 'State U. Theme', now());
INSERT INTO "shared_brand_configs" ("name", "brand_config_md5", "created_at", "updated_at") VALUES ('State U. Theme', '7845907c6e76db998e5f24d63aca97b5', now(), now());
UPDATE "notifications" SET "priority" = TRUE WHERE "notifications"."name" IN ('Account User Registration', 'Confirm Email Communication Channel', 'Confirm Registration', 'Confirm SMS Communication Channel', 'Enrollment Invitation', 'Enrollment Notification', 'Forgot Password', 'Access Token Expiring Soon', 'Manually Created Access Token Created', 'Access Token Created On Behalf Of User', 'Access Token Deleted', 'Merge Email Communication Channel', 'Pseudonym Registration', 'Pseudonym Registration Done', 'Pseudonym Suspended After Failed Login', 'Self Enrollment Registration');
