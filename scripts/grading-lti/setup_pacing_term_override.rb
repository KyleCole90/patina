# Runs under `rails runner` (test env) for http_diff_pacing_term_override.py.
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
teacher, teacher_p = mk_user("teacher")
student, student_p = mk_user("student")
outsider, outsider_p = mk_user("outsider")

term = root.enrollment_terms.create!(
  name: "Override Term",
  start_at: 30.days.ago,
  end_at: 60.days.from_now
)
term.enrollment_dates_overrides.create!(
  context: root,
  enrollment_type: "StudentEnrollment",
  start_at: 5.days.from_now,
  end_at: 90.days.from_now
)
course = Course.create!(
  name: "Pacing Course",
  course_code: "PC1",
  account: root,
  enrollment_term: term,
  enable_course_paces: true,
  workflow_state: "available"
)
course.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")
enr = course.enroll_user(student, "StudentEnrollment", enrollment_state: "active")
course.assignments.create!(title: "A1", workflow_state: "published", points_possible: 10)
course.course_paces.create!(workflow_state: "active", published_at: Time.zone.now)
user_pace = course.course_paces.create!(user: student, workflow_state: "active", published_at: Time.zone.now)

puts({
  root_id: root.id,
  course_id: course.id,
  pace_id: user_pace.id,
  enrollment_id: enr.id,
  teacher_p:,
  student_p:,
  outsider_p:
}.to_json)
