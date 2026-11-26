# frozen_string_literal: true
# Seeds slot DB for cp9-fix-b item 2 (New Quizzes / quiz_lti in modules).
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
root.settings[:provision] = { "lti" => "lti url" }
root.save!

def mk_user(root, name)
  u = User.create!(name:, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.gsub(/\s+/, "_")}@example.com")
  { id: u.id, pseudonym: p.id }
end

teacher = mk_user(root, "Teacher NQ")
student = mk_user(root, "Student NQ")
outsider = mk_user(root, "Outsider NQ")

c = Course.create!(name: "NQ Modules Course", account: root, root_account: root, workflow_state: "available")
c.enable_feature!(:quizzes_next)
c.enroll_teacher(User.find(teacher[:id]), enrollment_state: "active")
c.enroll_student(User.find(student[:id]), enrollment_state: "active")
c.context_external_tools.create!(
  name: "Quizzes.Next",
  consumer_key: "test_key",
  shared_secret: "test_secret",
  tool_id: "Quizzes 2",
  url: "http://example.com/launch"
)
nq = c.assignments.new(title: "An NQ Quiz", submission_types: "external_tool", workflow_state: "unpublished")
nq.quiz_lti!
nq.save!
asg = c.assignments.create!(title: "Regular Assignment", submission_types: "online_text_entry", workflow_state: "published")

ma = c.context_modules.create!(name: "Module A")
mb = c.context_modules.create!(name: "Module B")

puts({
  users: { teacher:, student:, outsider: },
  course: c.id,
  ma: ma.id,
  mb: mb.id,
  nq_id: nq.id,
  asg_id: asg.id,
}.to_json)
