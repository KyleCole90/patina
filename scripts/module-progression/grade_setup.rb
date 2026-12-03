# Seeds canvas_test_$SLOT for the module-progression gate 1: per server a
# course whose module A holds two assignments (min_score 5 on `a`,
# must_submit on `b`) and module B (prerequisite A) a page; a teacher, two
# students, and a student of another course (refused).
require "json"
tag = SecureRandom.hex(4)
root = Account.default
out = { "root_id" => root.id }
%w[rails rust].each do |side|
  course = root.courses.create!(name: "MP #{side} #{tag}", workflow_state: "available")
  teacher = User.create!(name: "MP Teacher")
  course.enroll_teacher(teacher, enrollment_state: "active")
  s1, s2 = (1..2).map { |i| User.create!(name: "MP Student #{i}").tap { |u| course.enroll_student(u, enrollment_state: "active") } }
  a = course.assignments.create!(title: "MP a", points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
  b = course.assignments.create!(title: "MP b", points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
  c = course.assignments.create!(title: "MP c", points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
  dt = course.discussion_topics.create!(title: "MP d", message: "x", workflow_state: "active",
                                       assignment: course.assignments.create!(title: "MP d", points_possible: 10, submission_types: "discussion_topic"))
  dt2 = course.discussion_topics.create!(title: "MP e", message: "x", workflow_state: "active",
                                        assignment: course.assignments.create!(title: "MP e", points_possible: 10, submission_types: "discussion_topic"))
  page = course.wiki_pages.create!(title: "MP page", body: "x")
  ma = course.context_modules.create!(name: "MP A")
  ta = ma.add_item(type: "assignment", id: a.id)
  tb = ma.add_item(type: "assignment", id: b.id)
  td = ma.add_item(type: "discussion_topic", id: dt.id)
  ma.completion_requirements = [{ id: ta.id, type: "min_score", min_score: 5 }, { id: tb.id, type: "must_submit" }, { id: td.id, type: "must_contribute" }]
  ma.save!
  mb = course.context_modules.create!(name: "MP B")
  tp = mb.add_item(type: "wiki_page", id: page.id)
  mb.completion_requirements = [{ id: tp.id, type: "must_view" }]
  mb.prerequisites = "module_#{ma.id}"
  mb.save!
  other = root.courses.create!(name: "MP other #{side} #{tag}", workflow_state: "available")
  x = User.create!(name: "MP Stranger")
  other.enroll_student(x, enrollment_state: "active")
  tok = lambda do |u|
    u.pseudonyms.create!(unique_id: "mp#{u.id}-#{tag}@example.com", account: root) if u.pseudonyms.empty?
    u.access_tokens.create!(purpose: "mp").full_token
  end
  subs = ->(asg) { asg.submissions.order(:user_id).to_h { |sb| ["#{asg.title[-1]}_#{sb.user_id == s1.id ? 's1' : (sb.user_id == s2.id ? 's2' : 'o')}", sb.id] } }
  enr = course.enrollments.to_h { |e| ["enr_#{e.user_id == teacher.id ? 't' : (e.user_id == s1.id ? 's1' : 's2')}", e.id] }
  extra = subs.(a).merge(subs.(b)).merge(subs.(c)).merge(enr).merge(sec: course.default_section.id, ag: a.assignment_group_id, wiki: course.wiki_id, name: course.name)
  out[side] = extra.merge({ course: course.id, a: a.id, b: b.id, c: c.id, dt: dt.id, dt2: dt2.id, de: dt2.assignment_id, da: dt.assignment_id, td: td.id, page: page.id, ma: ma.id, mb: mb.id, ta: ta.id, tb: tb.id, tp: tp.id,
                s1: s1.id, s2: s2.id, t: teacher.id, x: x.id,
                tt: tok.(teacher), st1: tok.(s1), st2: tok.(s2), xt: tok.(x) })
end
puts JSON.generate(out)
