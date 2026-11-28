# frozen_string_literal: true
# Fixtures for the wave 12 groups-collab tail (twin where the request writes).
require "json"
PluginSetting.create!(name: "etherpad", settings: { domain: "etherpad.example.com" }) unless PluginSetting.where(name: "etherpad").exists?
PluginSetting.create!(name: "wimba", settings: { domain: "wimba.instructure.com" }) unless PluginSetting.where(name: "wimba").exists?
root = Account.default
tag = "w12t_#{Time.now.to_i}_#{rand(100_000)}"
mk = lambda do |n|
  u = User.create!(name: "#{n}", short_name: n, sortable_name: n)
  [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}@example.com", account: root)]
end
out = { "tag" => tag, "root" => root.id }
admin, ap = mk.call("admin"); root.account_users.create!(user: admin); out["admin"] = ap.id
mod, mp = mk.call("moderator"); out["mod"] = mp.id
member, mbp = mk.call("member"); out["member"] = mbp.id
comm = Group.create!(name: "Comm #{tag}", group_category: GroupCategory.communities_for(root), context: root, is_public: true)
comm.add_user(mod, "accepted", true); comm.add_user(member, "accepted")
out["comm"] = comm.id
sis_cat = root.group_categories.create!(name: "gc #{tag}", sis_source_id: "gcsis_#{tag}")
sis_cat.groups.create!(sis_source_id: "gsis_#{tag}", context: root)
teacher, tp = mk.call("teacher"); out["teacher"] = tp.id
s1, s1p = mk.call("s1"); out["s1"] = s1p.id; out["s1_id"] = s1.id
s2, s2p = mk.call("s2"); out["s2"] = s2p.id; out["s2_id"] = s2.id
s3, s3p = mk.call("s3"); out["s3"] = s3p.id; out["s3_id"] = s3.id
course = root.courses.create!(name: "T #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
sec2 = course.course_sections.create!(name: "S2")
course.enroll_student(s1, enrollment_state: "active")
course.enroll_student(s2, enrollment_state: "active", section: sec2)
course.enroll_student(s3, enrollment_state: "active")
out["course"] = course.id
het = course.group_categories.create!(name: "het #{tag}")
hg = het.groups.create!(name: "HG", context: course); hg.add_user(s1, "accepted"); hg.add_user(s2, "accepted")
out["het"] = het.id
tags = course.group_categories.create!(name: "tags #{tag}", non_collaborative: true)
10.times { |i| tags.groups.create!(name: "v#{i}", context: course, non_collaborative: true) }
out["tags"] = tags.id
other = course.groups.create!(name: "Other G"); other.add_user(s3, "accepted")
out["other_group"] = other.id
%w[rails rust].each do |side|
  g = course.groups.create!(name: "Members #{side}")
  g.add_user(s1, "accepted"); g.add_user(s3, "accepted")
  out["mg_#{side}"] = g.id
  c = root.group_categories.create!(name: "sisupd #{side} #{tag}")
  out["sisupd_#{side}"] = c.id
end
# conferences for the bookmarked for_user list
3.times do |i|
  wc = course.web_conferences.build(title: "C#{i}", conference_type: "Wimba", duration: 60)
  wc.user = teacher; wc.save!; wc.add_initiator(teacher); wc.add_invitee(s1); wc.save!
end
# concluded course with a group
cc = root.courses.create!(name: "Concluded #{tag}", workflow_state: "available")
cc.enroll_teacher(teacher, enrollment_state: "active")
cc.enroll_student(s1, enrollment_state: "active")
cg = cc.groups.create!(name: "Concluded G"); cg.add_user(s1, "accepted")
cc.update!(conclude_at: 1.day.ago, workflow_state: "completed")
out["concluded_group"] = cg.id
# a group with upcoming events
ug = course.groups.create!(name: "Upc G"); ug.add_user(s1, "accepted")
5.times { |i| ug.calendar_events.create!(title: "E#{i} <i>x</i>", start_at: Time.zone.now + (i + 1).days, end_at: Time.zone.now + (i + 1).days + 1.hour) }
out["upc_group"] = ug.id
# a course with the new collaborations tab hidden from students
lc = root.courses.create!(name: "LTI collab #{tag}", workflow_state: "available")
lc.enroll_student(s1, enrollment_state: "active")
out["lti_course"] = lc.id
puts out.to_json
