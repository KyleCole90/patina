# Runs under `rails runner` (test env) for http_diff_post_grades.py.
# Sets up a course with post_grades LTI tools (course + account + >10 tools
# boundary + launch_width/height + custom text + non-post_grades tool) and
# teacher/TA/admin/student users.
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
def mk_user(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name}@example.com", account: Account.default)
  [u, p.id]
end
admin, admin_p = mk_user("admin")
root.account_users.create!(user: admin)
teacher, teacher_p = mk_user("teacher")
student, student_p = mk_user("student")
outsider, outsider_p = mk_user("outsider")

c_basic = Course.create!(name: "Basic Post Grades", course_code: "PG1", account: root, workflow_state: "available")
c_basic.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")
c_basic.enroll_user(student, "StudentEnrollment", enrollment_state: "active")
c_basic.enable_feature!(:post_grades_enhanced_modal)

# Account-level post_grades tool with custom text & dimensions
root.context_external_tools.create!(
  name: "Beta Account Tool",
  consumer_key: "k1",
  shared_secret: "s1",
  url: "http://example.com/acct",
  settings: {
    post_grades: {
      url: "http://example.com/acct/pg",
      text: "Account Post Grades",
      launch_width: 800,
      launch_height: 600
    }
  }
)

# Course-level post_grades tool
c_basic.context_external_tools.create!(
  name: "Alpha Course Tool",
  consumer_key: "k2",
  shared_secret: "s2",
  url: "http://example.com/course",
  settings: {
    post_grades: {
      url: "http://example.com/course/pg"
    }
  }
)

# Non-post_grades tool (must NOT appear in post_grades_ltis)
c_basic.context_external_tools.create!(
  name: "Other Tool",
  consumer_key: "k3",
  shared_secret: "s3",
  url: "http://example.com/other",
  settings: {
    course_navigation: { url: "http://example.com/other" }
  }
)

# Course with >10 tools (verifies MAX_POST_GRADES_TOOLS + 1 = 11 limit & ordering)
c_many = Course.create!(name: "Many Post Grades", course_code: "PG2", account: root, workflow_state: "available")
c_many.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")
12.times do |i|
  c_many.context_external_tools.create!(
    name: format("Tool %02d", i + 1),
    consumer_key: "km#{i}",
    shared_secret: "sm#{i}",
    url: "http://example.com/m#{i}",
    settings: { post_grades: { url: "http://example.com/m#{i}" } }
  )
end

puts({
  root_id: root.id,
  admin_p:,
  teacher_p:,
  student_p:,
  outsider_p:,
  c_basic: c_basic.id,
  c_many: c_many.id
}.to_json)
