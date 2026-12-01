# frozen_string_literal: true
# Twin courses: learning_object_dates#update on an assignment (dates, then
# overrides) versions the assignment and its overrides like update_api_assignment.
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
teacher = User.create!(name: "LOD Teacher")
teacher.pseudonyms.create!(unique_id: "lod_t_#{tag}@example.com", account: Account.default)
out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "LOD", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  sec = course.course_sections.create!(name: "S2")
  asg = course.assignments.create!(title: "LOD asg", points_possible: 5)
  ov = asg.assignment_overrides.create!(set: course.default_section, due_at: Time.utc(2031, 1, 2, 3, 4, 5))
  page = course.wiki_pages.create!(title: "LOD page", body: "b")
  topic = course.discussion_topics.create!(title: "LOD topic", message: "m")
  pov = page.assignment_overrides.create!(set: course.default_section, unlock_at: Time.utc(2031, 1, 2, 3, 4, 5))
  out[side] = { wiki: course.wiki_id, ag: asg.assignment_group_id, lookup: page.reload.current_lookup_id, page: page.id, topic: topic.id, pov: pov.id, course: course.id, asg: asg.id, sec: sec.id, sec0: course.default_section.id, ov: ov.id,
                teacher: teacher.pseudonym.id }
end
puts "FIXTURES=" + JSON.generate(out)
