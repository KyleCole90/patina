require "json"
root = Account.default
tag = "w12a_#{Time.now.to_i}_#{rand(100_000)}"
mk = lambda do |n|
  u = User.create!(name: n, short_name: n, sortable_name: n)
  [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}@example.com", account: root)]
end
admin, ap = mk.call("admin")
root.account_users.create!(user: admin)
mod, mp = mk.call("moderator")
comm_cat = GroupCategory.communities_for(root)
comm = Group.create!(name: "Comm #{tag}", group_category: comm_cat, context: root, is_public: true)
comm.add_user(mod, "accepted", true)
sis_cat = root.group_categories.create!(name: "gc #{tag}", sis_source_id: "gcsis_#{tag}")
sis_cat.groups.create!(sis_source_id: "gsis_#{tag}", context: root)
upd_cat = root.group_categories.create!(name: "upd #{tag}")
teacher, tp = mk.call("teacher")
s1, = mk.call("s1"); s2, = mk.call("s2")
course = root.courses.create!(name: "A #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
sec2 = course.course_sections.create!(name: "S2")
course.enroll_student(s1, enrollment_state: "active")
course.enroll_student(s2, enrollment_state: "active", section: sec2)
het = course.group_categories.create!(name: "het #{tag}")
hg = het.groups.create!(name: "HG", context: course)
hg.add_user(s1, "accepted"); hg.add_user(s2, "accepted")
puts({ "admin" => ap.id, "mod" => mp.id, "teacher" => tp.id, "comm" => comm.id, "tag" => tag, "root" => root.id,
       "upd_cat" => upd_cat.id, "het" => het.id, "course" => course.id }.to_json)
