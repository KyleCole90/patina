# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for Wave 22 accounts Gate 1.
# Prints one JSON line with ids.
require "json"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
RequestStore.clear!

root = Account.default(force_create: true)
sa = Account.site_admin(force_create: true)
root.update!(default_time_zone: "UTC")
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})

def make_user(root, name, tz = nil, login: nil)
  u = User.create!(name:, sortable_name: name, workflow_state: "registered", time_zone: tz)
  p = u.pseudonyms.create!(account: root, unique_id: login || "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p.id]
end

out = { root: root.id, site_admin: sa.id }
admin, out[:admin_p] = make_user(root, "Admin One")
root.account_users.create!(user: admin)
sa.account_users.create!(user: admin)
teacher, out[:teacher_p] = make_user(root, "Teacher One")
student, out[:student_p] = make_user(root, "Alpha Student")
student2, out[:student2_p] = make_user(root, "Zeta Student")
observer, out[:observer_p] = make_user(root, "Observer One")
outsider, out[:outsider_p] = make_user(root, "Outsider One")
out[:student_id] = student.id
out[:student2_id] = student2.id
out[:observer_id] = observer.id

sub = root.sub_accounts.create!(name: "Sub One")
out[:sub] = sub.id
k5_sub = root.sub_accounts.create!(name: "K5 Sub")
K5::EnablementService.new(k5_sub).set_k5_settings(true, true)
k5_sub.save!
out[:k5_sub] = k5_sub.id

c = sub.courses.create!(name: "Some Course", workflow_state: "available")
out[:course] = c.id
c.enroll_teacher(teacher, enrollment_state: "active")
e_stu = c.enroll_student(student, enrollment_state: "active")
e_stu2 = c.enroll_student(student2, enrollment_state: "active")
oe1 = c.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active")
oe1.update!(associated_user_id: student.id)
out[:active_enr_uuid] = e_stu.uuid
out[:teacher_enr_uuid] = c.teacher_enrollments.first.uuid
out[:student_uuid] = student.uuid
out[:teacher_uuid] = teacher.uuid

# users with the same sortable name, a short name, SIS ids
dup1, out[:dup1_p] = make_user(root, "Dup Same")
dup2, out[:dup2_p] = make_user(root, "Dup Same", login: "dup.two@example.com")
dup1.update!(short_name: "Shorty")
Pseudonym.find(out[:dup1_p]).update!(sis_user_id: "SIS-dup-1")
c.enroll_student(dup1, enrollment_state: "active")
c.enroll_student(dup2, enrollment_state: "active")
out[:dup1] = dup1.id

dt = c.discussion_topics.create!(title: "Topic One", message: "Hello\r\nthere & <b>bold</b>", user: teacher)
dt2 = c.discussion_topics.create!(title: "Ctl \u0001 Topic", message: "x &amp; y", user: teacher)
out[:topic] = dt.id
dt.discussion_entries.create!(message: "Reply & one", user: student)
c.announcements.create!(title: "Ann One", message: "News & stuff", user: teacher)

g = c.groups.create!(name: "Group One")
g.add_user(student)
g.add_user(teacher)
out[:group] = g.id
out[:course_uuid] = c.uuid
out[:group_uuid] = g.uuid
out[:gm_uuid] = g.group_memberships.where(user: student).first.uuid
g.discussion_topics.create!(title: "Group Topic", message: "gm\r\n& x", user: student)

nameless, out[:nameless_p] = make_user(root, "Nameless")
nameless.update_column(:name, nil)
c.enroll_teacher(nameless, enrollment_state: "active")
c.discussion_topics.create!(title: "By nameless", message: "m", user: nameless)

puts out.to_json

if ENV["APPEARANCE"]
  [admin, teacher, student, student2, observer, outsider, dup1, dup2].each_with_index do |u, i|
    u.update_columns(avatar_state: (i > 5 ? "approved" : "reported"),
                     avatar_image_url: "https://example.com/pic#{i}.png",
                     avatar_image_updated_at: Time.utc(2026, 1, i + 1))
  end
  Setting.set("lti_discover_page_dyn_reg_url", "https://example.org/register")
  Setting.set("turnitin_asset_processor_client_id", "45678")
  root.enable_feature!(:lti_asset_processor_tii_migration)
  root.enable_feature!(:login_registration_ui_identity)
  if ENV["APPEARANCE"] == "custom"
    sa.enable_feature!(:new_login_ui_custom_labels)
    root.canvas_authentication_provider.update!(self_registration: "all")
    root.enable_feature!(:canvas_apps_sub_account_access)
    root.enable_feature!(:k12)
    BrandConfig.insert_all!([{ md5: BrandConfig::MD5_OF_K12_CONFIG, variables: { "ic-brand-primary" => "#ab1234" },
                              created_at: Time.utc(2025, 1, 1) }])
  end
end

if ENV["APPEARANCE"] == "parent"
  root.disable_feature!(:canvas_apps_sub_account_access)
  config = BrandConfig.for(variables: { "ic-brand-primary" => "#abc", "ic-link-color" => "teal" })
  config.save!
  root.settings[:sub_account_includes] = true
  root.brand_config_md5 = config.md5
  root.save!
end

if ENV["APPEARANCE"] == "links"
  root.enable_feature!(:nav_menu_links)
  NavMenuLink.create!(context: root, label: "Old link", url: "https://old.example.com", account_nav: true)
end

if ENV["APPEARANCE"] == "statistics"
  root.report_snapshots.create!(
    report_type: "counts_detailed",
    data: { "generated_at" => Time.utc(2026, 5, 3, 15, 30), "courses" => 2012,
            "teachers" => 37, "students" => 12044, "users" => 13031,
            "files_size" => 9991234, "files" => 3210, "media_files" => 1, "media_files_size" => 922 }
  )
  sub.report_snapshots.create!(report_type: "counts_detailed", data: {})
  [c, sub.courses.create!(name: "Second & final", workflow_state: "available")].each do |course|
    course.update_columns(created_at: Time.utc(2026, 4, 25), start_at: Time.utc(2026, 4, 26),
                          conclude_at: Time.utc(2026, 5, 3))
  end
  student.pseudonyms.create!(account: root, unique_id: "secondlogin", password: "password123", password_confirmation: "password123")
  [student, teacher, admin].each do |user|
    user.pseudonyms.update_all(current_login_at: Time.utc(2026, 5, 2, 15))
  end
  student.pseudonyms.last.update_columns(current_login_at: Time.utc(2026, 5, 3, 12), last_login_at: Time.utc(2026, 5, 4, 9))
end

if %w[reports batch].include?(ENV["APPEARANCE"])
  root.enable_feature!(:institutional_tags)
  root.update_column(:allow_sis_import, true)
  sa.account_users.create!(user: outsider)
  batch = root.sis_batches.create!(workflow_state: "importing", progress: 25,
                                   data: { "import_type" => "instructure_csv" },
                                   options: { "skip_deletes" => true, "override_sis_stickiness" => false })
  if ENV["APPEARANCE"] == "batch"
    batch.update_columns(workflow_state: "imported", progress: 100,
                         started_at: Time.utc(2026, 5, 1), ended_at: Time.utc(2026, 5, 1, 1))
  else
    root.update_column(:current_sis_batch_id, batch.id)
    PluginSetting.create!(name: "account_reports",
                          settings: { "provisioning_csv" => true, "sis_export_csv" => true, "course_storage_csv" => false })
    sub.account_reports.create!(report_type: "provisioning_csv", user: admin,
                                parameters: { "extra_text" => 123 }, workflow_state: "complete", progress: 100)
  end
end

if ENV["APPEARANCE"] == "messages"
  root.enable_feature!(:institutional_tags)
  root.update_column(:allow_sis_import, true)
  sa.account_users.create!(user: outsider)
  root.sis_batches.create!(workflow_state: "created")
  batch = root.sis_batches.create!(
    workflow_state: "imported_with_messages", progress: 100,
    data: { counts: { courses: 1, users: 34, error_count: 1 }, diffed_against_sis_batch_id: 1 },
    options: { skip_deletes: true, override_sis_stickiness: false },
    batch_mode: true, batch_mode_term_id: root.default_enrollment_term.id,
    diffing_data_set_identifier: "Fall & Winter",
    processing_errors: [["users.csv", "unknown & bad"]], processing_warnings: [["course", "minor <problem>"]]
  )
  root.update_column(:current_sis_batch_id, batch.id)
end

if ENV["APPEARANCE"] == "feeds"
  nameless.update_column(:name, "Author")
  dt.update!(podcast_enabled: true, require_initial_post: true)
  c.announcements.create!(message: "Only one section", user: teacher, is_section_specific: true, course_sections: [c.default_section])
  c.assignments.create!(title: "Essay & Paper", description: "<p>prompt</p>", due_at: Time.utc(2026, 5, 7, 15, 30), workflow_state: "published")
  c.assignments.create!(title: "Open", workflow_state: "published")
  c.calendar_events.create!(title: "Meet", start_at: Time.utc(2026, 5, 3, 18), end_at: Time.utc(2026, 5, 3, 19))
  c.wiki_pages.create!(title: "Home", body: "wiki text", workflow_state: "active", user: teacher)
  g.discussion_topics.first.update!(unlock_at: Time.utc(2030))
  g.wiki_pages.create!(title: "Group page", user: teacher, workflow_state: "active")
end

if ENV["APPEARANCE"] == "alerts"
  out[:alert] = root.alerts.create!(recipients: [:student], criteria: [{ criterion_type: "Interaction", threshold: 3 }], repetition: 2).id
  out[:alert_role] = root.available_account_roles.first.id
  puts out.to_json
end

if ENV["APPEARANCE"] == "sis"
  root.update_column(:allow_sis_import, true)
  root.enrollment_terms.create!(name: "Winter", sis_source_id: "TERM", start_at: Time.utc(2026, 1, 1), end_at: Time.utc(2026, 8, 6))
  out[:sis_batch] = root.sis_batches.create!(workflow_state: "created").id
  puts out.to_json
end

if %w[courses copied].include?(ENV["APPEARANCE"])
  term = root.enrollment_terms.create!(name: "Winter", sis_source_id: "TERM", integration_id: "INT", start_at: Time.utc(2026, 1, 1), end_at: Time.utc(2026, 8, 6))
  copy = root.courses.create!(name: "New Course", workflow_state: "available", enrollment_term: term)
  source = c.assignments.create!(title: "Test assignment")
  copy.assignments.create!(title: "A copy", migration_id: CC::CCHelper.create_key(source, global: true))
  out[:assignment] = source.id
  admin.favorites.create!(context: c)
  sa.enable_feature!(:a11y_checker_account_statistics)
  root.enable_feature!(:a11y_checker)
  AccessibilityCourseStatistic.create!(course: c, active_issue_count: 5, resolved_issue_count: 1, workflow_state: "active")
  AccessibilityCourseStatistic.create!(course: copy, active_issue_count: 1, resolved_issue_count: 3, workflow_state: "active")
  if ENV["APPEARANCE"] == "copied"
    root.enable_feature!(:horizon_course_setting)
    root.horizon_account = true
    root.save!
  end
  puts out.to_json
end

if ENV["APPEARANCE"] == "announcements"
  common = { user: admin, message: "Details", start_at: Time.utc(2026, 4), end_at: Time.utc(2026, 8), send_message: false }
  (1..48).each do |period|
    item = AccountNotification.create!(account: root, **common, subject: "Cycle #{period}", months_in_display_cycle: period)
    out[:notification] ||= item.id
  end
  ObserverAlertThreshold.create!(student: student, observer: observer, alert_type: "institution_announcement")
  out[:student_role] = student.enrollments.first.role_id
  puts out.to_json
end

if ENV["APPEARANCE"] == "settings"
  root.enable_feature!(:nav_menu_links)
  NavMenuLink.create!(context: root, label: "Resources & more", url: "https://example.com/help", account_nav: true, user_nav: true)
  root.settings[:enable_turnitin] = true
  root.update!(turnitin_account_id: "Example & test", turnitin_host: "api.example.com", turnitin_comments: "Read & sign", turnitin_originality: "after_grading")
  13.times do |i|
    AccountNotification.create!(account: root, user: admin, subject: "Message #{i}",
      message: '<p>Hello <a href="https://example.org/">world</a></p>',
      start_at: Time.utc(2026, 4), end_at: Time.utc(2026, 8), send_message: false)
  end
end
if ENV["APPEARANCE"] == "slack"
  root.enable_feature!(:slack_notifications)
  root.settings[:encrypted_slack_key] = "invalid"
  root.settings[:encrypted_slack_key_salt] = "invalid"
  root.save!
end
if ENV["APPEARANCE"] == "provision"
  sa.enable_feature!(:new_quizzes_separators)
  root.settings[:provision] = { "a" => true }
  root.save!
end

if ENV["APPEARANCE"] == "course_reports"
  doc = c.attachments.create!(uploaded_data: StringIO.new("test"), filename: "report.txt", display_name: "report.txt")
  out[:report] = c.course_reports.create!(user: admin, report_type: "course_pace_docx", root_account: root, attachment: doc,
    workflow_state: "complete", parameters: { "enrollment_ids" => [e_stu.id] }).id
  root.enable_feature!(:horizon_course_setting)
  root.horizon_account = true
  root.save!
  out[:role_id] = e_stu.role_id
  puts out.to_json
end

if ENV["APPEARANCE"] == "extra"
  root.settings[:students_can_create_courses] = true
  root.settings[:teachers_can_create_courses] = true
  root.settings[:teachers_can_create_courses_anywhere] = false
  root.settings[:no_enrollments_can_create_courses] = true
  root.save!
  other = Account.create!(name: "Other root")
  student.pseudonyms.create!(account: other, unique_id: "other.login@example.com", password: "password123", password_confirmation: "password123")
  unregistered = User.create!(name: "No Login")
  c.enroll_student(unregistered, enrollment_state: "active")
  out[:unregistered] = unregistered.id
  TermsOfService.where(account_id: root.id).delete_all
  puts out.to_json
end

if ENV["APPEARANCE"] == "flags"
  sub.enable_feature!(:embedded_release_notes)
  root.enable_feature!(:course_copy_alignments)
  c.assignments.create!(title: "Cloning").update_column(:workflow_state, "outcome_alignment_cloning")
  root.enable_feature!(:ai_experiences_v2_auth)
  puts out.to_json
end

if ENV["APPEARANCE"] == "jobs"
  Delayed::Job.create!(handler: "--- test", strand: "blocked", source: "JobsMigrator::StrandBlocker", run_at: 1.hour.from_now)
  puts out.to_json
end

if ENV["APPEARANCE"] == "progress"
  doc = c.attachments.create!(uploaded_data: StringIO.new("test"), filename: "document.txt", display_name: "document.txt")
  out[:file_progress] = Progress.create!(context: doc, tag: "file_progress").id
  broken = Progress.create!(context: doc, tag: "bad_context")
  broken.update_column(:context_type, "MissingResource")
  out[:broken_progress] = broken.id
  missing = Progress.create!(context: doc, tag: "deleted_file")
  missing.update_column(:context_id, 999999)
  out[:missing_progress] = missing.id
  puts out.to_json
end

if ENV["APPEARANCE"] == "audit"
  Timecop.freeze(Time.utc(2026, 5, 4, 11, 0, 0))
  Auditors::ActiveRecord::Partitioner::AUDITOR_CLASSES.each do |model|
    CanvasPartman::PartitionManager.create(model).create_partition(Time.now.utc, graceful: true)
  end
  assignment = c.assignments.create!(title: "Audited", sis_source_id: "SIS-A", points_possible: 10)
  out[:audit_assignment] = assignment.id
  out[:audit_lti] = assignment.lti_context_id
  assignment.grade_student(student, grade: "8", grader: teacher)
  second = sub.courses.create!(name: "Second course", workflow_state: "available")
  second.enable_feature!(:final_grades_override)
  second.allow_final_grade_override = true
  second.grading_standard_enabled = true
  second.save!
  second.enroll_teacher(teacher, enrollment_state: "active")
  enrollment = second.enroll_student(student, enrollment_state: "active")
  score = enrollment.find_score || enrollment.scores.create!(Score.params_for_course)
  score.update_column(:override_score, 88.0)
  change = Auditors::GradeChange::OverrideGradeChange.new(grader: teacher, old_grade: nil, old_score: nil, score:)
  Auditors::GradeChange.record(override_grade_change: change)
  out[:override_course] = second.id
  Auditors::Course.record(c, teacher, "updated", { "name" => ["Old", "New"] })
  count = conn.update("UPDATE public.auditor_course_records SET data = '{' WHERE course_id = #{c.id}")
  raise "missing course audit event" if count.zero?
  puts out.to_json
end

if ENV["APPEARANCE"] == "sis_grades"
  def add_record(model, **values)
    model.insert_all!([values], record_timestamps: true, returning: %w[id]).rows.first.first
  end

  product = add_record(Lti::ProductFamily, vendor_code: "acme", product_code: "school", vendor_name: "Acme", root_account_id: root.id)
  proxy = add_record(Lti::ToolProxy, shared_secret: "test", guid: SecureRandom.uuid, product_version: "1",
                     lti_version: "LTI-2p0", product_family_id: product, context_type: "Account", context_id: root.id,
                     workflow_state: "active", raw_data: {})
  resource = add_record(Lti::ResourceHandler, tool_proxy_id: proxy, name: "Grades", resource_type_code: "grades")
  message = add_record(Lti::MessageHandler, resource_handler_id: resource, launch_path: "/launch", message_type: "basic-lti-launch-request")
  add_record(Lti::ResourcePlacement, message_handler_id: message, placement: "post_grades")
  add_record(Lti::ToolProxyBinding, tool_proxy_id: proxy, context_type: "Account", context_id: root.id, enabled: true)
  add_record(Lti::ToolProxyBinding, tool_proxy_id: proxy, context_type: "Account", context_id: sub.id, enabled: false)
  student2.pseudonyms.first.update_column(:sis_user_id, "SIS_STUDENT")
  assignment = c.assignments.create!(title: "Scores", workflow_state: "published", points_possible: 10)
  assignment.update_column(:post_to_sis, true)
  override = assignment.assignment_overrides.create!(title: "Extended", due_at: Time.utc(2026, 12, 20), set_type: "ADHOC")
  [student, student2].each { |u| override.assignment_override_students.create!(user: u) }
  puts out.to_json
end

if ENV["APPEARANCE"] == "remove"
  root.settings[:can_add_pronouns] = true
  root.save!
  other = Account.create!(name: "Second root")
  student.pseudonyms.create!(account: other, unique_id: "additional@example.com", password: "password123", password_confirmation: "password123")
  student.update_columns(time_zone: "America/Denver", locale: "es", pronouns: "she_her", sortable_name: nil)
  student.eportfolios.create!(name: "Student Work")
  UserObservationLink.create!(student: student2, observer:, root_account: root)
  no_login = User.create!(name: "Student Without Login")
  c.enroll_student(no_login, enrollment_state: "active")
  out[:no_login] = no_login.id
  assignment = c.assignments.create!(title: "Work", points_possible: 10)
  assignment.grade_student(student, grade: "7", grader: teacher)
  out[:outsider_id] = outsider.id
  out[:teacher_id] = teacher.id
  puts out.to_json
end

if %w[catalog catalog_off].include?(ENV["APPEARANCE"])
  disabled = ENV["APPEARANCE"] == "catalog_off"
  PluginSetting.create!(name: "app_center", disabled:, settings: {
    base_url: "http://127.0.0.1:1", apps_index_endpoint: "/search", token: "fixture"
  }.with_indifferent_access)
  PluginSetting.create!(name: "learnplatform", disabled:, settings: {
    base_url: "http://127.0.0.1:1", jwt_issuer: "fixture", jwt_secret: "local-only"
  }.with_indifferent_access)
  ["и\u0301\u0306", "и\u0327\u0306", "й"].each { |name| root.sub_accounts.create!(name:) }
  tool = sub.context_external_tools.create!(name: "Unicode Host", consumer_key: "fixture", shared_secret: "s", domain: "placeholder.test")
  tool.update_columns(domain: nil, url: "https://bücher.例え.テスト/launch")
  puts out.to_json
end
