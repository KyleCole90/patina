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
course = root.courses.create!(name: "OA Course", workflow_state: "available")
teacher = User.create!(name: "OA Teacher")
teacher_p = teacher.pseudonyms.create!(unique_id: "oa_teacher@example.com", account: root).id
course.enroll_teacher(teacher, enrollment_state: "active")
att = Attachment.create!(context: course, uploaded_data: StringIO.new("hi"), filename: "oa.txt", folder: Folder.root_folders(course).first)
rg = course.root_outcome_group
twins = %w[r u].to_h do |t|
  g = rg.child_outcome_groups.create!(title: "OA G #{t}", context: course)
  o = course.created_learning_outcomes.create!(title: "OA O #{t}")
  g.add_outcome(o)
  [t, { group: g.id, outcome: o.id }]
end
puts({ root_id: root.id, course_id: course.id, teacher_p:, att: att.id, root_group: rg.id, twins: }.to_json)
