# frozen_string_literal: true
# Twin fixtures for UpdateDiscussionTopic group categories (w15 group overrides).
require "json"
Account.site_admin(force_create: true)
root = Account.default(force_create: true)
tag = "w15go_#{Time.now.to_i}_#{rand(100_000)}"

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: "#{n} #{side}", short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  s1, s1p = mk.call("s1")
  course = root.courses.create!(name: "GC #{side}", course_code: "GC", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(s1, enrollment_state: "active")
  g1 = course.assignment_groups.create!(name: "G1")
  s2 = User.create!(name: "s2 #{side}", short_name: "s2", sortable_name: "s2")
  course.enroll_student(s2, enrollment_state: "active")
  gc = course.group_categories.create!(name: "GC #{side}")
  gr1 = course.groups.create!(name: "Team A", group_category: gc); gr1.add_user(s1, "accepted")
  gr2 = course.groups.create!(name: "Team B", group_category: gc); gr2.add_user(s2, "accepted")
  ids = {}
  { "u1" => nil, "gt1" => gc, "gt2" => gc }.each do |t, cat|
    topic = course.discussion_topics.create!(title: t.upcase, message: "<p>#{t} body</p>", user: teacher, discussion_type: "threaded", group_category: cat)
    ids["#{t}_id"] = topic.id
  end
  a3 = course.assignments.create!(title: "GT3", submission_types: "discussion_topic", points_possible: 10, assignment_group: g1)
  a3.discussion_topic.update!(message: "<p>gt3 body</p>", discussion_type: "threaded", user: teacher, group_category: gc)
  ids["gt3_id"] = a3.discussion_topic.id
  a4 = course.assignments.create!(title: "GT4", points_possible: 10, assignment_group: g1, only_visible_to_overrides: false)
  t4 = course.discussion_topics.create!(user: teacher, title: "GT4", message: "<p>gt4 body</p>", discussion_type: "threaded", assignment: a4)
  ids["gt4_id"] = t4.id
  att = Attachment.create!(context: teacher, filename: "f #{side}.txt", display_name: "f.txt", uploaded_data: StringIO.new("hi"), user: teacher)
  ids["att_id"] = att.id
  ids.merge("gc_id" => gc.id, "gr1_id" => gr1.id, "gr2_id" => gr2.id, "s2_id" => s2.id,
    "teacher_pid" => tp.id, "s1_pid" => s1p.id, "teacher_id" => teacher.id, "s1_id" => s1.id,
    "course_id" => course.id, "g1_id" => g1.id)
end

r = twin(root, tag, "r")
u = twin(root, tag, "u")
since = Time.now.utc.iso8601(6)
puts JSON.generate("rails" => r.merge("since" => since), "rust" => u.merge("since" => since))
