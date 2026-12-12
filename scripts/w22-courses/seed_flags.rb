# frozen_string_literal: true

require "json"
conn = ActiveRecord::Base.connection
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  conn.non_empty_tables.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
root = Account.default
root.manually_created_courses_account
root.settings[:enable_course_catalog] = true
root.save!
Account.site_admin
sub = root.sub_accounts.create!(name: "Insights")
sub.enable_feature!(:intelligent_insights_modernisation)
root.enable_feature!(:course_navigation_and_feature_options_permissions)
root.enable_feature!(:lti_apps_page_instructors)
PluginSetting.create!(name: "grade_export", settings: { format_type: "instructure_csv" })
Notification.create!(name: "Grade Change", category: "Grading")
ids = { root: root.id }
users = %w[teacher student outsider admin].to_h do |name|
  user = User.create!(name: name.capitalize, workflow_state: "registered")
  pseudonym = user.pseudonyms.create!(account: root, unique_id: "#{name}@example.com", password: "password123", password_confirmation: "password123")
  ids["#{name}_p"] = pseudonym.id
  [name, user]
end

%w[flagged tools legacy french progress syllabus wiki assignments].each do |key|
  account = key == "flagged" ? sub : root
  view = %w[syllabus assignments].include?(key) ? key : "feed"
  view = "modules" if %w[flagged progress].include?(key)
  course = account.courses.create!(name: key.capitalize, workflow_state: "available", is_public: true, default_view: view)
  ids[key] = course.id
  course.enroll_teacher(users["teacher"], enrollment_state: "active")
  course.enroll_student(users["student"], enrollment_state: "active")
  case key
  when "flagged"
    course.enable_feature!(:ams_course_integration)
    course.update!(license: "cc_by")
  when "tools"
    %w[icon_url canvas_icon_class].each do |icon|
      placement = { url: "https://example.com/launch", icon => icon == "icon_url" ? "https://example.com/icon.png" : "icon-test", launch_method: "new_window" }
      course.context_external_tools.create!(name: "Test #{icon}", consumer_key: "key", shared_secret: "secret", url: placement[:url],
                                            settings: { course_home_sub_navigation: placement, course_settings_sub_navigation: placement })
    end
  when "legacy"
    course.update_columns(license: "legacy", default_view: "legacy")
  when "french"
    course.update!(license: "cc_by_sa", locale: "fr")
  when "progress"
    Progress.create!(context: course, tag: "context_module_batch_update", workflow_state: "running")
  when "wiki"
    page = course.wiki_pages.create!(wiki: course.wiki, title: "Welcome", body: "Welcome", workflow_state: "active")
    course.wiki.set_front_page_url!(page.url)
    course.reload.update!(default_view: "wiki")
  end
end

root.account_users.create!(user: users["admin"])
# Exercise the same syllabus renderer on the home page and standalone.
term = root.enrollment_terms.create!(name: "Weighted")
group = root.grading_period_groups.create!(weighted: true)
group.enrollment_terms << term
group.grading_periods.create!(title: "Term 1", start_date: Time.utc(2026, 9, 1), end_date: Time.utc(2027, 1, 15), weight: 100.0)
%w[progress syllabus assignments].each { |name| Course.find(ids[name]).update!(enrollment_term: term) }
Course.find(ids["syllabus"]).update!(syllabus_body: "<p>Syllabus: <strong>Read it</strong> &amp; enjoy</p>")
root.enable_feature!(:restrict_quantitative_data)
progress = Course.find(ids["progress"])
progress.settings = progress.settings.merge(restrict_quantitative_data: true)
progress.save!
other = root.sub_accounts.create!(name: "Exports")
other.settings = { enable_offline_web_export: { value: true, locked: false } }
other.save!
other.allow_self_enrollment!
%w[first second join].each do |key|
  course = other.courses.create!(name: key.capitalize, workflow_state: "available", is_public: true)
  ids[key] = course.id
  course.enroll_teacher(users["teacher"], enrollment_state: "active")
  course.enroll_student(users["student"], enrollment_state: "active")
end
first = Course.find(ids["first"])
second = Course.find(ids["second"])
ids["section"] = first.default_section.id
first.course_sections.create!(name: "Alpha")
first.course_sections.create!(name: "Alpha")
first.course_sections.create!(name: "Move me").crosslist_to_course(second)
second.web_zip_exports.create!(user: users["teacher"])
join = Course.find(ids["join"])
join.settings = join.settings.merge(self_enrollment: true)
join.save!
join.update_columns(self_enrollment: true, open_enrollment: true, self_enrollment_code: nil)

# The course index picks the best enrollment, with the latest-ending section.
multi = root.courses.create!(name: "Multisection", workflow_state: "available")
old = multi.course_sections.create!(name: "Past", end_at: Time.utc(2026, 4, 1))
open_section = multi.course_sections.create!(name: "Open")
multi.enroll_student(users["outsider"], section: old, enrollment_state: "active", allow_multiple_enrollments: true)
multi.enroll_student(users["outsider"], section: open_section, enrollment_state: "active", allow_multiple_enrollments: true)
missing = root.courses.create!(name: "Missing state", workflow_state: "available")
enrollment = missing.enroll_student(users["outsider"], enrollment_state: "active")
EnrollmentState.where(enrollment_id: enrollment.id).delete_all
ids["student"] = users["student"].id
root.settings[:password_policy] = { minimum_character_length: "13", require_number: true }
root.settings[:admins_can_change_passwords] = true
root.settings[:auth_discovery_url] = "https://example.com/discovery"
root.save!
Profile.create!(context: join, root_account: root, title: "Join", visibility: "public")
locked = root.sub_accounts.create!(name: "Locked")
reset = locked.courses.create!(name: "Weighted 101", workflow_state: "available")
reset.update_columns(group_weighting_scheme: "percent", license: "legacy", course_code: "",
                     settings: { course_format: "old", show_total_grade_as_points: true })
locked.settings = { restrict_quantitative_data: { value: true, locked: true } }
locked.save!
ids["reset_defaults"] = reset.id
signup_term = root.enrollment_terms.create!(name: "Student deadlines", end_at: Time.utc(2030, 1, 1))
signup_term.enrollment_dates_overrides.create!(context: root, enrollment_type: "StudentEnrollment", end_at: Time.utc(2023, 1, 1))
signup = other.courses.create!(name: "Join earlier", workflow_state: "available", enrollment_term: signup_term)
signup.update_columns(self_enrollment: true, self_enrollment_code: "ABCDEF")
first.update_columns(self_enrollment: true, self_enrollment_code: "JKLMNP")
# Page selection follows the available wiki page, even on stale courses.
%w[missing deleted].each do |key|
  course = root.courses.create!(name: "Wiki #{key}", workflow_state: "available", is_public: true)
  ids[key] = course.id
  if key == "deleted"
    page = course.wiki_pages.create!(wiki: course.wiki, title: "Previous", workflow_state: "active")
    course.wiki.set_front_page_url!(page.url)
    page.update_columns(workflow_state: "deleted")
  end
  course.update_columns(default_view: "wiki")
end
standard = root.grading_standards.create!(title: "Root scheme", data: [["A", 0.9], ["B", 0.0]])
first.update_columns(grading_standard_id: standard.id)
first.teacher_enrollments.first.update_columns(limit_privileges_to_course_section: true)
first.enroll_student(users["outsider"], section: first.course_sections.find_by!(name: "Alpha"), enrollment_state: "active")
alert = Alert.new(context: first, recipients: [:student, "AccountAdmin", { role_id: 42 }, { other: 4 }, 17])
alert.criteria = [{ criterion_type: "Interaction", threshold: 1 }]
alert.save!
# A disabled setting on a descendant, without turning on career redirects.
sub.update_columns(settings: sub.settings.merge(horizon_account: { value: false, locked: false }))
Setting.set("course_settings_sub_account_dropdown_limit", "1")
Setting.set("pagination_override_key_list", "1,#{Shard.global_id_for(DeveloperKey.default.id)}")
ids["student_token"] = users["student"].access_tokens.create!(purpose: "Course list pagination").full_token
root.enable_feature!(:temporary_enrollments)
temporary = root.courses.create!(name: "Temporary", workflow_state: "available")
ids["provider"] = users["teacher"].id
enrollment = temporary.enroll_teacher(users["outsider"], enrollment_state: "active")
enrollment.update_columns(temporary_enrollment_source_user_id: users["teacher"].id, start_at: Time.utc(2026, 1, 1), end_at: Time.utc(2027, 1, 1))
ids["child"] = sub.id
Course.find(ids["progress"]).update_columns(sis_source_id: "batch-id")
Course.find(ids["legacy"]).update_columns(integration_id: "batch-integration")
ids["batch_uuid"] = Course.find(ids["assignments"]).uuid
ids["batch_lti"] = SecureRandom.uuid
Course.find(ids["syllabus"]).update_columns(lti_context_id: ids["batch_lti"])
ids["enroll_token"] = users["outsider"].token
root.roles.create!(name: "Visiting student", base_role_type: "StudentEnrollment")
retired = root.roles.create!(name: "Retired student", base_role_type: "StudentEnrollment")
retired.update_column(:workflow_state, "inactive")
ids["inactive_role"] = retired.id
finished = root.courses.create!(name: "Finished", workflow_state: "completed")
finished.default_section
ids["finished"] = finished.id
puts ids.to_json
