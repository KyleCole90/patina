# Runs under `rails runner` (test env) for http_diff_blueprint.py. Empties
# the slot's test DB, then builds blueprint master and child courses with
# course paces and content tags, and prints ids as JSON.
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
admin_tok = admin.access_tokens.create!(purpose: "test").full_token
teacher, teacher_p = user("teacher")
student, student_p = user("student")

def course(name, teacher, student)
  c = Course.create!(account: Account.default, name:, workflow_state: "available")
  c.update!(enable_course_paces: true)
  c.enroll_teacher(teacher, enrollment_state: "active")
  c.enroll_student(student, enrollment_state: "active")
  a = c.assignments.create!(title: "A #{name}", workflow_state: "published")
  m = c.context_modules.create!(name: "M #{name}")
  m.add_item(id: a.id, type: "assignment")
  c
end

# master, no pace yet (unsaved default pace)
m1 = course("master unsaved", teacher, student)
MasterCourses::MasterTemplate.set_as_master_course(m1)
# master, published pace, restricted tag, plain default restrictions
m2 = course("master restricted", teacher, student)
t2 = MasterCourses::MasterTemplate.set_as_master_course(m2)
t2.update!(default_restrictions: { content: true, points: true })
p2 = CoursePace.create!(course: m2, workflow_state: "active")
t2.content_tag_for(p2).update!(restrictions: { content: true, settings: false })
# master, pace without tag, defaults by type
m3 = course("master by type", teacher, student)
t3 = MasterCourses::MasterTemplate.set_as_master_course(m3)
t3.update!(use_default_restrictions_by_type: true,
           default_restrictions_by_type: { "CoursePace" => { content: true, state: true }, "Assignment" => { points: true } })
CoursePace.create!(course: m3, workflow_state: "active")
# children: restricted, unrestricted, and a non-blueprint pace
kids = [[{ content: true }, true], [{}, true], [{ state: false, content: false }, true], [nil, false]].map.with_index do |(r, tagged), i|
  ch = course("child #{i}", teacher, student)
  t2.add_child_course!(ch)
  mig = "#{MasterCourses::MIGRATION_ID_PREFIX}fake_#{i}"
  CoursePace.create!(course: ch, workflow_state: "active", migration_id: tagged ? mig : nil)
  if tagged
    tag = MasterCourses::MasterContentTag.create!(master_template: t2, restrictions: r,
                                                  content_type: "CoursePace", content_id: p2.id + 100 + i)
    tag.update_column(:migration_id, mig) # create! derives it from the (missing) content
  end
  ch.id
end
plain = course("plain", teacher, student)

puts({ root_id: root.id, admin_p:, admin_tok:, teacher_p:, student_p:,
       courses: [m1.id, m2.id, m3.id, *kids, plain.id] }.to_json)
