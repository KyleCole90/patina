# Runs under `rails runner` (test env) for http_diff_rubrics.py. Empties
# the slot's test DB, then builds courses, accounts and bookmarked
# rubrics for gradebooks#grading_rubrics, and prints ids as JSON.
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
def user(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name}@example.com", account: Account.default)
  [u, p.id]
end
admin, admin_p = user("admin")
root.account_users.create!(user: admin)
sub = root.sub_accounts.create!(name: "Sub 10")
sub2 = sub.sub_accounts.create!(name: "sub 9")
teacher, teacher_p = user("teacher")
ta, ta_p = user("ta")
student, student_p = user("student")
observer, observer_p = user("observer")

def bookmark(ctx, title, data: nil)
  r = Rubric.create!(context: ctx, title:)
  r.update_column(:data, data) if data
  RubricAssociation.create!(context: ctx, rubric: r, association_object: ctx, purpose: :bookmark)
  r
end

main = Course.create!(name: "Main", course_code: "MAIN 2", account: sub2, workflow_state: "available")
main.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")
main.enroll_user(ta, "TaEnrollment", enrollment_state: "active")
main.enroll_user(student, "StudentEnrollment", enrollment_state: "active")
main.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active")
other = Course.create!(name: "Other", course_code: "main 10", account: root, workflow_state: "available")
other.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")
done = Course.create!(name: "Done", course_code: "Älter", account: root, workflow_state: "available")
done.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active").complete!
studied = Course.create!(name: "Studied", course_code: "stud", account: root, workflow_state: "available")
studied.enroll_user(teacher, "StudentEnrollment", enrollment_state: "active")
empty = Course.create!(name: "Empty", course_code: "empty", account: root, workflow_state: "available")
empty.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")

r1 = bookmark(main, "Zeta rubric")
r1.update!(data: [{ id: "c1", description: "Crit <b>1</b>", long_description: "", points: 5.0,
                    ratings: [{ id: "r1", description: "Full", points: 5.0 }, { id: "r2", description: "None", points: 0.0 }] }],
           points_possible: 5)
bookmark(main, "alpha rubric")
bookmark(main, "Rubric 10")
bookmark(main, "Rubric 9")
del = bookmark(main, "deleted")
del.destroy
bookmark(other, "Other one")
bookmark(done, "Done one")
bookmark(studied, "Studied one")
bookmark(sub, "Sub one")
bookmark(sub2, "Sub2 one")
bookmark(root, "Root one")
bookmark(root, "Root two")
# a main-course association to an account rubric
RubricAssociation.create!(context: main, rubric: Rubric.where(title: "Root one").first, association_object: main, purpose: :bookmark)

puts({ root_id: root.id, admin_p:, teacher_p:, ta_p:, student_p:, observer_p:,
       main: main.id, other: other.id, done: done.id, studied: studied.id, empty: empty.id,
       sub: sub.id, sub2: sub2.id }.to_json)
