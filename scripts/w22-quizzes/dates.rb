# frozen_string_literal: true

root = Account.default
course = Course.create!(name: "Quiz dates", account: root, workflow_state: "available")
out = { root: root.id, course: course.id }
users = {}
%i[t s o].each do |role|
  user = users[role] = User.create!(name: "Quiz #{role}", workflow_state: "registered")
  out[:"#{role}_p"] = user.pseudonyms.create!(unique_id: "#{SecureRandom.hex(10)}@example.com", account: root).id
  course.enroll_teacher(user, enrollment_state: "active") if role == :t
  course.enroll_student(user, enrollment_state: "active") if role == :s
end
root.settings[:allow_assign_to_differentiation_tags] = true
root.save!
def make_quiz(course, title)
  course.quizzes.create!(title:, quiz_type: "practice_quiz").tap(&:publish!)
end
regular = make_quiz(course, "Module dates")
mod = course.context_modules.create!(name: "Quiz set")
mod.add_item(type: "quiz", id: regular.id)
mod.assignment_overrides.create!(set: course.default_section)
out[:module] = regular.id
tagged = make_quiz(course, "Tagged")
category = course.group_categories.create!(name: "Tags", non_collaborative: true)
group = category.groups.create!(context: course, name: "Tag 1", non_collaborative: true)
group.add_user(users[:s])
tagged.assignment_overrides.create!(set: group, due_at: Time.utc(2026, 5, 16), due_at_overridden: true)
tagged.update_columns(only_visible_to_overrides: true)
out[:tag] = tagged.id
limited = make_quiz(course, "Individual")
adhoc = limited.assignment_overrides.create!(set_type: "ADHOC", title: "Student", due_at: Time.utc(2026, 5, 17), due_at_overridden: true)
adhoc.assignment_override_students.create!(user: users[:s])
out[:limited] = limited.id
t2 = User.create!(name: "Limited", workflow_state: "registered")
out[:l_p] = t2.pseudonyms.create!(unique_id: "#{SecureRandom.hex(10)}@example.com", account: root).id
sec = course.course_sections.create!(name: "Other")
course.enroll_teacher(t2, section: sec, enrollment_state: "active").update!(limit_privileges_to_course_section: true)
puts out.to_json
