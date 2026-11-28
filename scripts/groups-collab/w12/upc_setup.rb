# frozen_string_literal: true
# Fixtures for wave 12 groups#show with upcoming events (read-only page).
require "json"
root = Account.default
tag = "w12u_#{Time.now.to_i}_#{rand(100_000)}"
mk = lambda do |n|
  u = User.create!(name: n, short_name: n, sortable_name: n)
  [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}@example.com", account: root)]
end
teacher, tp = mk.call("teacher")
student, sp = mk.call("student")
course = root.courses.create!(name: "UPC", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
group = course.groups.create!(name: "UG")
group.add_user(student, "accepted")
now = Time.zone.now
group.calendar_events.create!(title: "Group meeting", start_at: now + 2.days, end_at: now + 2.days + 1.hour)
group.calendar_events.create!(title: "Second <b>thing</b>", start_at: now + 3.days, end_at: now + 3.days + 1.hour)
many = course.groups.create!(name: "UG many")
many.add_user(student, "accepted")
5.times { |i| many.calendar_events.create!(title: "E#{i}", start_at: now + (i + 1).days, end_at: now + (i + 1).days + 1.hour) }
puts({ "teacher" => tp.id, "student" => sp.id, "group" => group.id, "many" => many.id }.to_json)
