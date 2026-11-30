# frozen_string_literal: true
# Twin fixtures: UpdateDiscussionTopic removing an assignment, ungraded overrides (wave 13, plus topic attachments).
require "json"
Account.site_admin(force_create: true)
root = Account.default(force_create: true)
tag = "w13ue_#{Time.now.to_i}_#{rand(100_000)}"

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: "#{n} #{side}", short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  s1, s1p = mk.call("s1")
  course = root.courses.create!(name: "UE #{side}", course_code: "UE", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(s1, enrollment_state: "active")
  g1 = course.assignment_groups.create!(name: "G1")
  out = { "teacher_pid" => tp.id, "s1_pid" => s1p.id, "teacher_id" => teacher.id, "s1_id" => s1.id,
          "course_id" => course.id, "g1_id" => g1.id }
  a = course.assignments.create!(title: "R1", submission_types: "discussion_topic", points_possible: 10, assignment_group: g1)
  a.discussion_topic.update!(message: "<p>R1 body</p>", discussion_type: "threaded", user: teacher)
  out["r1_id"] = a.discussion_topic.id
  out["ra1_id"] = a.id
  %w[U1 U2 U3 U4 U5].each_with_index do |t, i|
    topic = course.discussion_topics.create!(title: t, message: "<p>#{t} body</p>", user: teacher, discussion_type: "threaded")
    out["u#{i + 1}_id"] = topic.id
  end
  att = Attachment.create!(context: teacher, filename: "f #{side}.txt", display_name: "f.txt", uploaded_data: StringIO.new("hi"), user: teacher)
  out["att_id"] = att.id
  %w[U6 U7 U8 U9].each do |t|
    old = Attachment.create!(context: course, filename: "#{t} old #{side}.txt", display_name: "#{t} old.txt", uploaded_data: StringIO.new("old"), user: teacher)
    topic = course.discussion_topics.create!(title: t, message: "<p>#{t} body</p>", user: teacher, discussion_type: "threaded",
                                             attachment: (t == "U9" ? nil : old))
    out["#{t.downcase}_id"] = topic.id
    out["#{t.downcase}_old_id"] = old.id
  end
  out["att2_id"] = Attachment.create!(context: teacher, filename: "g #{side}.txt", display_name: "g.txt", uploaded_data: StringIO.new("g"), user: teacher).id
  out["attc_id"] = Attachment.create!(context: course, filename: "c #{side}.txt", display_name: "c.txt", uploaded_data: StringIO.new("c"), user: teacher).id
  o = DiscussionTopic.find(out["u2_id"]).assignment_overrides.create!(set_type: "ADHOC", unlock_at: Time.utc(2026, 1, 1), unlock_at_overridden: true)
  o.assignment_override_students.create!(user: s1)
  out
end

r = twin(root, tag, "r")
u = twin(root, tag, "u")
since = Time.now.utc.iso8601(6)
puts JSON.generate("rails" => r.merge("since" => since), "rust" => u.merge("since" => since))
