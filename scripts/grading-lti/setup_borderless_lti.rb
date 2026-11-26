# Runs under `rails runner` (test env) for http_diff_borderless_lti.py.
# Empties the slot's test DB, creates users, courses, and LTI 1.1 tools with
# borderless / post_grades / index_menu / custom dimension / windowTarget
# placements, and prints ids as JSON.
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

course = Course.create!(name: "LTI Course", course_code: "LTI101", account: root, workflow_state: "available")
course.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")
course.enroll_user(student, "StudentEnrollment", enrollment_state: "active")

t_post = course.context_external_tools.create!(
  name: "Post Grades Tool",
  consumer_key: "key1",
  shared_secret: "secret1",
  url: "https://tool.example.com/post_grades",
  workflow_state: "public",
  settings: {
    post_grades: {
      url: "https://tool.example.com/post_grades",
      text: "Post Grades",
      enabled: true
    },
    discussion_topic_index_menu: {
      url: "https://tool.example.com/disc_menu",
      text: "Disc Menu",
      enabled: true
    }
  }
)

t_borderless_cfg = course.context_external_tools.create!(
  name: "Borderless Config Tool",
  consumer_key: "key2",
  shared_secret: "secret2",
  url: "https://tool.example.com/borderless",
  workflow_state: "public",
  settings: {
    selection_width: 600,
    selection_height: 400,
    course_navigation: {
      url: "https://tool.example.com/borderless",
      text: "Borderless Nav",
      display_type: "borderless",
      enabled: true
    }
  }
)

t_window = course.context_external_tools.create!(
  name: "Window Tool",
  consumer_key: "key3",
  shared_secret: "secret3",
  url: "https://tool.example.com/window",
  workflow_state: "public",
  settings: {
    course_navigation: {
      url: "https://tool.example.com/window",
      text: "Window Nav",
      windowTarget: "_blank",
      enabled: true
    }
  }
)

t_acct = root.context_external_tools.create!(
  name: "Account Tool",
  consumer_key: "key4",
  shared_secret: "secret4",
  url: "https://tool.example.com/acct",
  workflow_state: "public"
)

puts({
  root_id: root.id,
  admin_p:,
  teacher_p:,
  student_p:,
  outsider_p:,
  course_id: course.id,
  t_post: t_post.id,
  t_borderless_cfg: t_borderless_cfg.id,
  t_window: t_window.id,
  t_acct: t_acct.id
}.to_json)
