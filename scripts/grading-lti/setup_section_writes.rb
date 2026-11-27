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
sub_acct = root.sub_accounts.create!(name: "SubAcct")

def mk_user(name, root)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(' ', '_')}@example.com", account: root)
  [u, p.id]
end

admin, admin_p = mk_user("Sec Admin", root)
root.account_users.create!(user: admin)
student, student_p = mk_user("Sec Student", root)
outsider, outsider_p = mk_user("Sec Outsider", root)

def build_fixture(tag, root, sub_acct, student)
  c1 = root.courses.create!(name: "Course1 #{tag}", workflow_state: "available")
  c2 = sub_acct.courses.create!(name: "Course2 #{tag}", workflow_state: "available")
  c_del = root.courses.create!(name: "DeletedOrig #{tag}", workflow_state: "deleted")

  s_dates = c1.course_sections.create!(name: "DateSec #{tag}")
  c1.enroll_student(student, section: s_dates, enrollment_state: "active")

  s_xlist = c1.course_sections.create!(name: "XlistSec #{tag}")
  c1.enroll_student(student, section: s_xlist, enrollment_state: "active")
  asgn = c1.assignments.create!(title: "Asgn #{tag}", workflow_state: "published", points_possible: 10)
  asgn.assignment_overrides.create!(set: s_xlist, title: "Override #{tag}", due_at: 2.days.from_now)
  topic = c1.discussion_topics.new(title: "Topic #{tag}", is_section_specific: true)
  topic.discussion_topic_section_visibilities.build(course_section: s_xlist)
  topic.save!
  Favorite.find_or_create_by!(user: student, context: c1)

  s_del = c2.course_sections.create!(name: "DelOrigSec #{tag}", nonxlist_course_id: c_del.id)
  c2.enroll_student(student, section: s_del, enrollment_state: "active")

  {
    c1_id: c1.id,
    c2_id: c2.id,
    c_del_id: c_del.id,
    s_dates_id: s_dates.id,
    s_xlist_id: s_xlist.id,
    s_del_id: s_del.id,
  }
end

rails_fx = build_fixture("Rails", root, sub_acct, student)
rust_fx = build_fixture("Rust", root, sub_acct, student)

puts({
  root_id: root.id,
  admin_p:,
  student_p:,
  outsider_p:,
  student_id: student.id,
  rails: rails_fx,
  rust: rust_fx,
}.to_json)
