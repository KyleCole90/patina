# frozen_string_literal: true
# Fixture for submissions#resubmit_to_turnitin (w16 media-tail): speedgrader_teacher_submission_spec's
# "successfully schedules resubmit when button is clicked", on twin sub-accounts a (Rails) and b
# (Rust) so the Turnitin settings stay off the default account. A second pair of courses has
# Turnitin settings nowhere (the assets reset, no job).
require "json"
tag = SecureRandom.hex(4)
out = {}
%w[a b].each do |k|
  sub_account = Account.default.sub_accounts.create!(name: "MT16 tii #{k}")
  sub_account.update!(turnitin_account_id: "test_account", turnitin_shared_secret: "skeret",
                      settings: sub_account.settings.merge(enable_turnitin: true))
  [["on", sub_account], ["off", Account.default]].each do |kind, acct|
    c = Course.create!(name: "MT16 tii #{kind} #{k}", account: acct)
    c.offer!
    t = User.create!(name: "MT16 tii teacher #{kind} #{k}")
    t.pseudonyms.create!(unique_id: "mt16t#{kind}#{k}_#{tag}@example.com", account: Account.default)
    c.enroll_teacher(t, enrollment_state: "active")
    s = User.create!(name: "MT16 tii student #{kind} #{k}")
    s.pseudonyms.create!(unique_id: "mt16ts#{kind}#{k}_#{tag}@example.com", account: Account.default)
    c.enroll_student(s, enrollment_state: "active")
    a = c.assignments.create!(name: "Essay", submission_types: "online_text_entry", workflow_state: "published")
    a.turnitin_enabled = true
    a.save!
    sub = a.submit_homework(s, submission_type: "online_text_entry", body: "first student submission text")
    sub.turnitin_data ||= {}
    sub.turnitin_data[sub.asset_string] = { status: "error" }
    sub.turnitin_data_changed!
    sub.save!
    out["teacher_#{kind}_#{k}_p"] = t.pseudonyms.first.id
    out["course_#{kind}_#{k}"] = c.id
    out["asg_#{kind}_#{k}"] = a.id
    out["student_#{kind}_#{k}"] = s.id
    out["sub_#{kind}_#{k}"] = sub.id
  end
end
puts out.to_json
