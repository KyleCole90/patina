# Seeds canvas_test_$SLOT for the conditional release gate 1: per server a
# course with conditional release on, a trigger assignment `t` (rule: 70-100%
# assigns `m`, 0-70% assigns `r`) in a module with min_score 5, a teacher, two
# students, and a stranger.
require "json"
tag = SecureRandom.hex(4)
root = Account.default
out = { "root_id" => root.id }
%w[rails rust].each do |side|
  course = root.courses.create!(name: "CR #{side} #{tag}", workflow_state: "available")
  course.conditional_release = true
  course.save!
  teacher = User.create!(name: "CR Teacher")
  course.enroll_teacher(teacher, enrollment_state: "active")
  s1, s2 = (1..2).map { |i| User.create!(name: "CR Student #{i}").tap { |u| course.enroll_student(u, enrollment_state: "active") } }
  t = course.assignments.create!(title: "CR t", points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
  m = course.assignments.create!(title: "CR m", points_possible: 10, submission_types: "online_text_entry", workflow_state: "published", only_visible_to_overrides: true)
  r = course.assignments.create!(title: "CR r", points_possible: 10, submission_types: "online_text_entry", workflow_state: "published", only_visible_to_overrides: true)
  rule = course.conditional_release_rules.create!(trigger_assignment: t)
  hi = rule.scoring_ranges.create!(lower_bound: 0.7, upper_bound: 1.0, position: 1)
  hi.assignment_sets.create!(position: 1).assignment_set_associations.create!(assignment: m, position: 1)
  lo = rule.scoring_ranges.create!(lower_bound: 0.0, upper_bound: 0.7, position: 2)
  lo.assignment_sets.create!(position: 1).assignment_set_associations.create!(assignment: r, position: 1)
  mod = course.context_modules.create!(name: "CR mod")
  tt = mod.add_item(type: "assignment", id: t.id)
  mod.add_item(type: "assignment", id: m.id)
  mod.completion_requirements = [{ id: tt.id, type: "min_score", min_score: 5 }]
  mod.save!
  x = User.create!(name: "CR Stranger")
  root.courses.create!(name: "CR other", workflow_state: "available").enroll_student(x, enrollment_state: "active")
  tok = lambda do |u|
    u.pseudonyms.create!(unique_id: "cr#{u.id}-#{tag}@example.com", account: root) if u.pseudonyms.empty?
    u.access_tokens.create!(purpose: "cr").full_token
  end
  subs = t.submissions.to_h { |sb| ["t_#{sb.user_id == s1.id ? 's1' : 's2'}", sb.id] }
  enr = course.enrollments.to_h { |e| ["enr_#{e.user_id == teacher.id ? 't' : (e.user_id == s1.id ? 's1' : 's2')}", e.id] }
  out[side] = subs.merge(enr).merge({ course: course.id, t: t.id, m: m.id, r: r.id, rule: rule.id, mod: mod.id, tt: tt.id,
                s1: s1.id, s2: s2.id, teacher: teacher.id, x: x.id, sec: course.default_section.id, ag: t.assignment_group_id,
                wiki: course.wiki_id, name: course.name, tok_t: tok.(teacher), tok_s1: tok.(s1), tok_x: tok.(x) })
end
puts JSON.generate(out)
