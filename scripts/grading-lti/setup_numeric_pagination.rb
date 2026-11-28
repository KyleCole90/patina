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
course = root.courses.create!(name: "NP Course", workflow_state: "available")
teacher = User.create!(name: "NP Teacher")
teacher.pseudonyms.create!(unique_id: "np_teacher@example.com", account: root)
course.enroll_teacher(teacher, enrollment_state: "active")
%w[Zed Amy bob Émile].each do |n|
  u = User.create!(name: "#{n} Student")
  course.enroll_student(u, enrollment_state: "active")
end
ta = User.create!(name: "NP TA")
course.enroll_ta(ta, enrollment_state: "active")
Setting.set("pagination_override_key_list", "1,#{Shard.global_id_for(DeveloperKey.default.id)}")
plain_key = DeveloperKey.create!(name: "plain")
tokens = { listed: teacher.access_tokens.create!(purpose: "t").full_token,
           plain: teacher.access_tokens.create!(purpose: "p", developer_key: plain_key).full_token }
puts({ root_id: root.id, course_id: course.id, tokens: }.to_json)
