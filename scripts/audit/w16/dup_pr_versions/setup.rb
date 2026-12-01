# frozen_string_literal: true
# Twin courses for the version paths wave 15 left unverified: peer review
# sub-assignments (assignment create/update with peer_review params), and
# duplicating an assignment and a module (`duplicate_content`).
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
teacher = User.create!(name: "DV Teacher")
teacher.pseudonyms.create!(unique_id: "dv_t_#{tag}@example.com", account: Account.default)
out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "DV", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enable_feature!(:peer_review_allocation_and_grading)
  ag = course.assignment_groups.create!(name: "G")
  pr = course.assignments.create!(title: "PR", points_possible: 10, submission_types: "online_text_entry", peer_reviews: true, assignment_group: ag)
  dup = course.assignments.create!(title: "Dup", points_possible: 3, submission_types: "online_text_entry", assignment_group: ag)
  mod = course.context_modules.create!(name: "M")
  ma = course.assignments.create!(title: "ModA", points_possible: 2, submission_types: "online_text_entry", assignment_group: ag)
  page = course.wiki_pages.create!(title: "ModP", body: "<p>b</p>")
  topic = course.discussion_topics.create!(title: "ModT", message: "m")
  mod.add_item(type: "assignment", id: ma.id)
  mod.add_item(type: "wiki_page", id: page.id)
  mod.add_item(type: "discussion_topic", id: topic.id)
  out[side] = { course: course.id, ag: ag.id, pr: pr.id, dup: dup.id, mod: mod.id, ma: ma.id, page: page.id, topic: topic.id,
                teacher: teacher.pseudonym.id }
end
puts "FIXTURES=" + JSON.generate(out)
