# frozen_string_literal: true

# Gate 1 seed for w24 assignments. Request clock: 2026-05-04 12:00 UTC.
require "json"
conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Setting.reset_cache!
RequestStore.clear!
Account.clear_special_account_cache!(force: true)
root = Account.default(force_create: true)
Account.site_admin(force_create: true)
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})

def make_user(acct, name, locale = nil)
  u = User.create!(name:, workflow_state: "registered", locale:)
  p = u.pseudonyms.create!(account: acct, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: "#{name.downcase.tr(" ", ".")}@example.com", path_type: "email")
  [u, p]
end

out = { root: root.id }
users = {}
{ "teach" => nil, "teach_es" => "es", "teach_fr" => "fr", "stu" => nil, "stu_es" => "es", "other" => nil }.each do |k, loc|
  u, p = make_user(root, k.tr("_", " "), loc)
  users[k] = u
  out[k] = u.id
  out["#{k}_p"] = p.id
end
course = root.courses.create!(name: "Locales", workflow_state: "available")
%w[teach teach_es teach_fr].each { |k| course.enroll_teacher(users[k], enrollment_state: "active") }
%w[stu stu_es].each { |k| course.enroll_student(users[k], enrollment_state: "active") }
out[:course] = course.id
dated = course.assignments.create!(title: "Dated", points_possible: 10, submission_types: "online_text_entry",
                                   due_at: Time.utc(2026, 5, 5, 18), unlock_at: Time.utc(2026, 5, 1, 12), lock_at: Time.utc(2027, 6, 1, 3, 30))
sec = course.course_sections.create!(name: "Second")
ov = dated.assignment_overrides.create!(set: sec, due_at: Time.utc(2026, 5, 4, 23, 0), due_at_overridden: true)
out[:dated] = dated.id
out[:midnight] = course.assignments.create!(title: "Midnight", points_possible: 3, submission_types: "none",
                                            due_at: Time.utc(2026, 5, 10, 23, 59, 59)).id
out[:undated] = course.assignments.create!(title: "Undated", points_possible: 2, submission_types: "none").id
course.update!(time_zone: "America/Denver")
users["teach_fr"].update!(time_zone: "Europe/Paris")
a2 = root.courses.create!(name: "A2", workflow_state: "available")
%w[teach teach_es].each { |k| a2.enroll_teacher(users[k], enrollment_state: "active") }
a2.enable_feature!(:assignments_2_teacher)
out[:a2] = a2.id
out[:a2_asg] = a2.assignments.create!(title: "A2 item", points_possible: 5, submission_types: "online_text_entry").id
enh = root.courses.create!(name: "Enhanced", workflow_state: "available")
%w[teach teach_es].each { |k| enh.enroll_teacher(users[k], enrollment_state: "active") }
enh.enable_feature!(:assignment_enhancements_teacher_view)
out[:enh] = enh.id
out[:enh_asg] = enh.assignments.create!(title: "Enh item", points_possible: 5, submission_types: "online_text_entry").id

root2 = Account.create!(name: "Second root")
root2.enable_feature!(:assignment_edit_enhancements_teacher_view)
out[:root2] = root2.id
{ "r2teach" => nil, "r2teach_es" => "es" }.each do |k, loc|
  u, p = make_user(root2, k, loc)
  users[k] = u
  out[k] = u.id
  out["#{k}_p"] = p.id
end
c2 = root2.courses.create!(name: "Edit enhanced", workflow_state: "available")
%w[r2teach r2teach_es].each { |k| c2.enroll_teacher(users[k], enrollment_state: "active") }
out[:c2] = c2.id
out[:c2_asg] = c2.assignments.create!(title: "C2 item", points_possible: 5, submission_types: "online_text_entry").id
# a teacher who is also a student: the classic teacher view with the submit form
u, p = make_user(root, "dual es", "es")
course.enroll_teacher(u, enrollment_state: "active")
course.enroll_student(u, enrollment_state: "active", allow_multiple_enrollments: true)
out[:dual_es] = u.id
out[:dual_es_p] = p.id
upload = course.assignments.create!(title: "Upload", points_possible: 10, submission_types: "online_upload,online_text_entry,online_url,media_recording",
                                    allowed_extensions: %w[pdf docx txt], due_at: Time.utc(2026, 5, 20, 18))
out[:upload] = upload.id
upload.submit_homework(users["stu"], submission_type: "online_text_entry", body: "first")
upload.grade_student(users["stu"], grade: "8", grader: users["teach"])
upload.submit_homework(users["stu"], submission_type: "online_text_entry", body: "again")
upload.submit_homework(users["stu_es"], submission_type: "online_text_entry", body: "uno")
PluginSetting.create!(name: "kaltura", settings: { partner_id: "1", subpartner_id: "100", secret_key: "s", user_secret_key: "u",
                                                   kaltura_sis: "0", domain: "kaltura.example.com", resource_domain: "kaltura.example.com",
                                                   rtmp_domain: "kaltura.example.com" })
out[:media] = course.assignments.create!(title: "Media", points_possible: 4, submission_types: "media_recording").id
tii = course.assignments.create!(title: "Turnitin", points_possible: 4, submission_types: "online_upload")
tii.update_columns(turnitin_enabled: true, vericite_enabled: true)
out[:tii] = tii.id
tool = course.context_external_tools.create!(name: "Processor & Co", consumer_key: "k", shared_secret: "s", url: "https://ap.example.com/launch",
                                             settings: { "ActivityAssetProcessor" => { "text" => "Proc label", "icon_url" => "https://ap.example.com/i.png" } })
ap_asg = course.assignments.create!(title: "Processed", points_possible: 4, submission_types: "online_upload")
[[{ "url" => "https://ap.example.com/own.png" }, "First"], [nil, "Second"]].each do |icon, title|
  ap = Lti::AssetProcessor.new(assignment: ap_asg, context_external_tool: tool, title:, workflow_state: "active", text: "Text #{title}", url: "https://ap.example.com/launch",
                               icon:, window: (icon ? { "targetName" => "w" } : nil), iframe: (icon ? nil : { "width" => 400 }))
  ap.save!(validate: false)
end
out[:ap_asg] = ap_asg.id
puts out.to_json
