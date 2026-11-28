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
Account.site_admin
root = Account.default
course = root.courses.create!(name: "GS Course", course_code: "GS 1/2", workflow_state: "available")
mk = lambda do |name|
  u = User.create!(name:)
  [u, u.pseudonyms.create!(unique_id: "#{name.downcase.tr(' ', '_')}@example.com", account: root).id]
end
_s = User.create!(name: "GS Student")
course.enroll_student(_s, enrollment_state: "active")
course.assignments.create!(title: "GS A", points_possible: 5)
out = { root_id: root.id, course_id: course.id }
%w[r u ri ui].each do |k|
  u, p = mk.("GS Teacher #{k}")
  course.enroll_teacher(u, enrollment_state: "active")
  u.set_preference(:gradebook_version, "individual_enhanced") if k.start_with?("ri", "ui")
  att = u.attachments.create!(uploaded_data: StringIO.new("a,b\n1,2\n"), filename: "2026-11-28T0000_Grades-GS_1_2.csv",
                              display_name: "2026-11-28T0000_Grades-GS_1_2.csv", content_type: "text/csv")
  att.update_columns(file_state: "hidden")
  prog = Progress.create!(context: course, tag: "gradebook_to_csv", user: u)
  prog.start!
  prog.complete!
  GradebookCSV.create!(course:, user: u, attachment: att, progress: prog)
  out["#{k}_p"] = p
  out["#{k}_id"] = u.id
end
puts out.to_json
