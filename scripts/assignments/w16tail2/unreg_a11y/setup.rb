# frozen_string_literal: true
# Twin fixtures: assignments_api#accessibility_scan & #accessibility_queue_scan
require "json"
Account.site_admin(force_create: true)
root = Account.default(force_create: true)
tag = "w16at2_a11y_#{Time.now.to_i}_#{rand(100_000)}"

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: n, short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  s1, s1p = mk.call("s1")

  acct_on = root.sub_accounts.create!(name: "A11yOn_#{side}")
  acct_on.enable_feature!(:a11y_checker_ga1)
  c_on = acct_on.courses.create!(name: "A11yOn", course_code: "A11YON", workflow_state: "available")
  c_on.enroll_teacher(teacher, enrollment_state: "active")
  c_on.enroll_student(s1, enrollment_state: "active")

  a_clean = c_on.assignments.create!(title: "Clean Asg", description: "<p>Accessible text.</p>", workflow_state: "published")
  a_issue = c_on.assignments.create!(title: "Issue Asg", description: '<p><img src="/test.png"></p>', workflow_state: "published")
  a_queue = c_on.assignments.create!(title: "Queue Asg", description: "<p>To queue.</p>", workflow_state: "unpublished")

  acct_off = root.sub_accounts.create!(name: "A11yOff_#{side}")
  c_off = acct_off.courses.create!(name: "A11yOff", course_code: "A11YOFF", workflow_state: "available")
  c_off.enroll_teacher(teacher, enrollment_state: "active")
  a_off = c_off.assignments.create!(title: "Off Asg", description: "<p>Off.</p>", workflow_state: "published")

  {
    "teacher_pid" => tp.id, "s1_pid" => s1p.id,
    "c_on_id" => c_on.id, "c_off_id" => c_off.id,
    "a_clean_id" => a_clean.id, "a_issue_id" => a_issue.id, "a_queue_id" => a_queue.id, "a_off_id" => a_off.id,
  }
end

r = twin(root, tag, "r")
u = twin(root, tag, "u")
since = Time.now.utc.iso8601(6)
puts "FIXTURES=" + JSON.generate("rails" => r.merge("since" => since), "rust" => u.merge("since" => since))
