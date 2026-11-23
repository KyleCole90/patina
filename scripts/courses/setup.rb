# frozen_string_literal: true
# Seeds slot DB for courses route-group HTTP parity diffing.
# Outputs one JSON object on stdout with IDs, pseudonyms, and tokens.

require "json"

root = Account.default
root.name = "Courses Parity Root"
root.save!
Account.site_admin

sub = root.sub_accounts.create!(name: "Sub Dept")
sub.enable_feature!(:a11y_checker_ga1)

def make_user(root, name, email, login_id)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  u.workflow_state = "registered"
  u.save!
  cc = u.communication_channels.create!(path: email, path_type: "email")
  cc.workflow_state = "active"
  cc.save!
  p = u.pseudonyms.create!(account: root, unique_id: login_id, password: "password123", password_confirmation: "password123")
  tok = u.access_tokens.create!(purpose: "courses-parity", developer_key: DeveloperKey.default)
  { id: u.id, pseudonym: p.id, token: tok.full_token }
end

admin = make_user(root, "Admin Alice", "admin@example.com", "admin_alice")
root.account_users.create!(user_id: admin[:id])

teacher = make_user(root, "Teacher Bob", "teacher@example.com", "teacher_bob")
ta = make_user(root, "TA Carol", "ta@example.com", "ta_carol")
student1 = make_user(root, "Student Dave", "student1@example.com", "student_dave")
student2 = make_user(root, "Student Eve", "student2@example.com", "student_eve")
Pseudonym.find(student1[:pseudonym]).update_column(:current_login_at, Time.utc(2026, 11, 20, 12, 0, 0))
Pseudonym.find(student2[:pseudonym]).update_column(:current_login_at, Time.utc(2026, 11, 21, 12, 0, 0))
observer = make_user(root, "Observer Frank", "observer@example.com", "observer_frank")
outsider = make_user(root, "Outsider Grace", "outsider@example.com", "outsider_grace")

c1 = sub.courses.create!(
  name: "Algebra 101",
  course_code: "ALG101",
  default_view: "feed",
  syllabus_body: '<p>Welcome to Algebra</p><img src="/test.png">'
)
c1.offer!
c1.enroll_user(User.find(teacher[:id]), "TeacherEnrollment", enrollment_state: "active")
c1.enroll_user(User.find(ta[:id]), "TaEnrollment", enrollment_state: "active")
c1.enroll_user(User.find(student1[:id]), "StudentEnrollment", enrollment_state: "active")
c1.enroll_user(User.find(student2[:id]), "StudentEnrollment", enrollment_state: "active")
obs_e = c1.enroll_user(User.find(observer[:id]), "ObserverEnrollment", enrollment_state: "active", associated_user_id: student1[:id])
c1.student_view_student # creates test student

a1 = c1.assignments.create!(title: "HW 1", points_possible: 10, due_at: Time.utc(2027, 5, 1, 23, 59, 0))

# Link validation progress + tag conversion progress on c1
p_lv = Progress.create!(context: c1, tag: "link_validation", workflow_state: "completed", completion: 100.0)
p_tc = Progress.create!(context: c1, tag: DifferentiationTag::DELAYED_JOB_TAG, workflow_state: "completed", completion: 100.0)

c2 = root.courses.create!(name: "Beta Unpublished", course_code: "BETA202", default_view: "feed")
c2.enroll_user(User.find(teacher[:id]), "TeacherEnrollment", enrollment_state: "active")
c2.enroll_user(User.find(student1[:id]), "StudentEnrollment", enrollment_state: "active")

c3 = root.courses.create!(name: "Gamma Concluded", course_code: "GAM303")
c3.offer!
c3.complete!
c3.enroll_user(User.find(teacher[:id]), "TeacherEnrollment", enrollment_state: "active")

c4 = root.courses.create!(name: "Delta Deleted", course_code: "DEL404")
c4.destroy

c5 = root.courses.create!(name: "Template Course", course_code: "TMPL505", template: true)
c5.offer!
c5.enroll_user(User.find(teacher[:id]), "TeacherEnrollment", enrollment_state: "active")

# Paired identical courses for zero-restore write parity (Rails vs Rust)
def make_write_pair(acct, teacher_id, student_id, prefix, syllabus_body: nil)
  %w[a b].map do |tag|
    c = acct.courses.create!(name: "#{prefix} Target", course_code: "#{prefix}100", default_view: "feed", syllabus_body: syllabus_body)
    c.offer!
    c.enroll_user(User.find(teacher_id), "TeacherEnrollment", enrollment_state: "active")
    c.enroll_user(User.find(student_id), "StudentEnrollment", enrollment_state: "active")
    c.id
  end
end

c_settings_a, c_settings_b = make_write_pair(root, teacher[:id], student1[:id], "Settings")
c_update_a, c_update_b = make_write_pair(root, teacher[:id], student1[:id], "Update")
c_tabs_a, c_tabs_b = make_write_pair(root, teacher[:id], student1[:id], "Tabs")
c_a11y_a, c_a11y_b = make_write_pair(sub, teacher[:id], student1[:id], "A11y", syllabus_body: '<p>Welcome to Algebra</p><img src="/test.png">')

# Group for group tabs
gc = c1.group_categories.create!(name: "Study Groups")
g1 = gc.groups.create!(name: "Group Alpha", context: c1)
g1.add_user(User.find(student1[:id]))

puts JSON.generate({
  root_account_id: root.id,
  sub_account_id: sub.id,
  users: {
    admin: admin,
    teacher: teacher,
    ta: ta,
    student1: student1,
    student2: student2,
    observer: observer,
    outsider: outsider,
  },
  courses: {
    c1: c1.id,
    c2: c2.id,
    c3: c3.id,
    c4: c4.id,
    c5: c5.id,
    c_settings_a: c_settings_a,
    c_settings_b: c_settings_b,
    c_update_a: c_update_a,
    c_update_b: c_update_b,
    c_tabs_a: c_tabs_a,
    c_tabs_b: c_tabs_b,
    c_a11y_a: c_a11y_a,
    c_a11y_b: c_a11y_b,
  },
  assignment_id: a1.id,
  group_id: g1.id,
  progress_ids: { link_validation: p_lv.id, tag_conversion: p_tc.id }
})
