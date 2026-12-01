# frozen_string_literal: true

# Twin fixtures: Mastery Paths pages given a noop override (the page gets an Assignment).
require "json"
Account.site_admin(force_create: true)
root = Account.default(force_create: true)
tag = "w16mp_#{Time.now.to_i}_#{rand(100_000)}"

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: n, short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  s1, s1p = mk.call("s1")
  s2, = mk.call("s2")
  course = root.courses.create!(name: "MP", course_code: "MP", workflow_state: "available")
  course.conditional_release = true
  course.save!
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(s1, enrollment_state: "active")
  course.enroll_student(s2, enrollment_state: "active")
  p1 = course.wiki_pages.create!(title: "wikiwiki", body: "a very cool page body")
  p2 = course.wiki_pages.create!(title: "new_page")
  p3 = course.wiki_pages.create!(title: "third page")
  { "teacher_pid" => tp.id, "s1_pid" => s1p.id, "teacher_id" => teacher.id, "s1_id" => s1.id, "s2_id" => s2.id,
    "course_id" => course.id, "p1" => p1.id, "p2" => p2.id, "p3" => p3.id }
end

r = twin(root, tag, "r")
u = twin(root, tag, "u")
since = (Time.now.utc + 1).iso8601
sleep 1.1
puts "FIXTURES=#{JSON.generate({ "rails" => r.merge("since" => since), "rust" => u.merge("since" => since) })}"
