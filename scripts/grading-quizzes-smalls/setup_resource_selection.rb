# frozen_string_literal: true
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s

conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map do |t|
  "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})"
end
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear
LocalCache.reset
MultiCache.reset
Setting.reset_cache!
Account.clear_special_account_cache!(force: true)

root = Account.default
course = root.courses.create!(name: "RS Course", workflow_state: "available")

def mk_user(name, root)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(' ', '_')}@example.com", account: root)
  [u, p.id]
end

teacher, teacher_p = mk_user("RS Teacher", root)
course.enroll_teacher(teacher, enrollment_state: "active")
student, student_p = mk_user("RS Student", root)
course.enroll_student(student, enrollment_state: "active")
outsider, outsider_p = mk_user("RS Outsider", root)

tool = course.context_external_tools.create!(
  name: "RS Tool",
  consumer_key: "rs_key",
  shared_secret: "rs_secret",
  url: "https://tool.example.com/launch",
  settings: {
    resource_selection: { url: "https://tool.example.com/rs", text: "RS Pick", enabled: true },
    editor_button: { url: "https://tool.example.com/eb", text: "EB Pick", enabled: true },
    migration_selection: { url: "https://tool.example.com/mig", text: "Mig Pick", selection_width: 500, selection_height: 500 },
    homework_submission: { url: "https://tool.example.com/hw", text: "HW Pick" },
  }
)

hw = course.assignments.create!(title: "HW <Upload>", points_possible: 12.5, submission_types: "online_upload,online_url",
                               allowed_extensions: ["pdf", "Doc"], workflow_state: "published")
hw2 = course.assignments.create!(title: "HW Text", points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
nopts = course.assignments.create!(title: "HW No Points", submission_types: "online_upload", workflow_state: "published")
hidden = course.assignments.create!(title: "HW Hidden", points_possible: 5, submission_types: "online_upload", workflow_state: "unpublished")
gone = course.assignments.create!(title: "HW Gone", points_possible: 5, submission_types: "online_upload")
gone.destroy
pub_tool = course.context_external_tools.create!(
  name: "RS Public", consumer_key: "k2", shared_secret: "s2", url: "https://pub.example.com/launch", privacy_level: "public",
  settings: { homework_submission: { url: "https://pub.example.com/hw", text: "HW Public" } }
)

puts({
  hw: hw.id, nopts: nopts.id, hw2: hw2.id, hidden: hidden.id, gone: gone.id, pub_tool: pub_tool.id,
  root_id: root.id,
  course_id: course.id,
  tool_id: tool.id,
  teacher_p:,
  student_p:,
  outsider_p:,
}.to_json)
