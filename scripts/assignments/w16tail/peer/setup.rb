# frozen_string_literal: true

# Twin fixtures: assignments_peer_reviews_spec "automatically assigns peer reviews".
require "json"
Account.site_admin(force_create: true)
root = Account.default(force_create: true)
tag = "w16pr_#{Time.now.to_i}_#{rand(100_000)}"

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: n, short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  course = root.courses.create!(name: "PR", course_code: "PR", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  studs = %w[s1 s2 s3 s4].map { |n| mk.call(n) }
  studs.each { |(s, _)| course.enroll_student(s, enrollment_state: "active") }
  asg = course.assignments.create!(title: "PR", peer_reviews: true, automatic_peer_reviews: false, submission_types: "online_text_entry")
  asg2 = course.assignments.create!(title: "PR2", peer_reviews: true, automatic_peer_reviews: false, submission_types: "online_text_entry")
  studs.first(2).each do |(s, _)|
    sub = asg.submit_homework(s, body: "hi")
    sub.submission_type = "online_text_entry"
    sub.save!
  end
  studs.each { |(s, _)| asg2.submit_homework(s, body: "hi") }
  { "teacher_pid" => tp.id, "teacher_id" => teacher.id, "s1_pid" => studs[0][1].id,
    "s1_id" => studs[0][0].id, "s2_id" => studs[1][0].id, "s3_id" => studs[2][0].id, "s4_id" => studs[3][0].id,
    "course_id" => course.id, "asg_id" => asg.id, "asg2_id" => asg2.id }
end

r = twin(root, tag, "r")
u = twin(root, tag, "u")
since = (Time.now.utc + 1).iso8601
sleep 1.1
puts "FIXTURES=#{JSON.generate({ "rails" => r.merge("since" => since), "rust" => u.merge("since" => since) })}"
