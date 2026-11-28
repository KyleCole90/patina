# frozen_string_literal: true
# Fixtures for quiz_lti (New Quizzes) assignment pages and creates: a course with
# the Quizzes 2 tool and quizzes_next, one without the tool, one without the flag.
require "json"

account = Account.default
tag = "#{Process.pid}_#{rand(100_000)}"
def mk(account, name, key, tag)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "qlt_#{key}_#{tag}@example.com", account:)
  u
end
teacher = mk(account, "QLT Teacher", "t", tag)
student = mk(account, "QLT Student", "s", tag)
out = { teacher: teacher.pseudonym.id, student: student.pseudonym.id }
{ tool: [true, true], notool: [true, false], noflag: [false, true] }.each do |kind, (flag, tool)|
  %w[rails rust].each do |side|
    course = account.courses.create!(name: "QLT #{kind} #{side}", workflow_state: "available")
    course.enroll_teacher(teacher, enrollment_state: "active")
    course.enroll_student(student, enrollment_state: "active")
    flag ? course.enable_feature!(:quizzes_next) : course.disable_feature!(:quizzes_next)
    course.require_assignment_group
    if tool
      course.context_external_tools.create!(name: "Quizzes.Next", consumer_key: "k", shared_secret: "s",
                                            tool_id: "Quizzes 2", url: "http://localhost:3000/quizzes_next")
    end
    out["#{kind}_#{side}"] = { course: course.id, group: course.assignment_groups.first.id }
  end
end
puts "QLT_FIXTURES=" + JSON.generate(out)
