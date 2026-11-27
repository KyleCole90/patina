# Seeds canvas_test_$SLOT for gate 1 of wave 11 target 1 (upload via url + create_file).
require "json"
tag = "w11u#{Time.now.to_i}#{rand(1000)}"
root = Account.default
Account.site_admin
b = DeveloperKey.default.developer_key_account_bindings.find_or_initialize_by(account: root)
b.update!(workflow_state: "on")

def mk(root, tag, name)
  u = User.create!(name:, short_name: name, workflow_state: "registered")
  root.pseudonyms.create!(user: u, unique_id: "#{tag}_#{name}", password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  [u, u.access_tokens.create!(developer_key: DeveloperKey.default, purpose: "t").full_token]
end

out = {}
%w[rails rust].each do |side|
  teacher, ttok = mk(root, tag, "#{side}teach")
  student, stok = mk(root, tag, "#{side}stud")
  student2, stok2 = mk(root, tag, "#{side}stud2")

  sub_acct = Account.create!(name: "LimAcct #{tag} #{side}", parent_account: root, root_account: root)
  sub_acct.settings[:enable_limited_access_for_students] = true
  sub_acct.save!

  c = Course.create!(account: root, name: "W11U #{side}", workflow_state: "available")
  c.enroll_teacher(teacher, enrollment_state: "active")
  c.enroll_student(student, enrollment_state: "active")
  c.enroll_student(student2, enrollment_state: "active")
  asg = c.assignments.create!(title: "upload_asg", points_possible: 10, submission_types: "online_upload")

  gcat = c.group_categories.create!(name: "UG #{side}")
  grp = c.groups.create!(name: "UG1", group_category: gcat, context: c)
  grp.add_user(student, "accepted")

  # Course under limited-access sub-account
  c_lim = Course.create!(account: sub_acct, name: "W11ULim #{side}", workflow_state: "available")
  c_lim.enroll_teacher(teacher, enrollment_state: "active")
  c_lim.enroll_student(student, enrollment_state: "active")
  asg_lim = c_lim.assignments.create!(title: "lim_asg", points_possible: 10, submission_types: "online_upload")
  root.disable_feature!(:allow_limited_access_for_students)

  out[side] = {
    course: c.id,
    asg: asg.id,
    c_lim: c_lim.id,
    asg_lim: asg_lim.id,
    group: grp.id,
    teacher: teacher.id,
    student: student.id,
    student2: student2.id,
    ttok:, stok:, stok2:
  }
end
Rails.cache.clear
puts "SEED " + out.to_json
