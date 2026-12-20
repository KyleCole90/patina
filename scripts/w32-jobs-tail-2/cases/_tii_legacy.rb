require "/gate/case_helper"
# SupportHelpers::Tii fixers that use the legacy Turnitin::Client API, against
# the TLS fake api.turnitin.fake.test (fake_tii.py on 443). TII_MODE picks the
# fixer and the broken state it finds; the job mails the fixer result.
gate_case do
  mode = ENV.fetch("TII_MODE")
  delayed = ENV["TII_DELAYED"]
  account = Account.default
  account.turnitin_account_id = "100"
  account.turnitin_shared_secret = "legacy-secret"
  account.turnitin_host = "api.turnitin.fake.test"
  account.settings[:enable_turnitin] = true
  account.save!
  course = Course.find(W[:course]); s1 = User.find(W[:s1]); s2 = User.find(W[:s2])
  assignment = course.assignments.create!(title: "Turnitin essay", submission_types: "online_text_entry",
                                          points_possible: 10, workflow_state: "published")
  settings = Turnitin::Client.default_assignment_turnitin_settings
  case mode
  when "md5" then settings[:error] = { error_code: 1, error_message: "MD5 not authenticated" }
  when "2305", "2305_broken" then settings[:error] = { error_code: 2305, error_message: "2305 duplicate" }
  when "assignment" then settings[:created] = true
  end
  assignment.update_columns(turnitin_enabled: true, turnitin_settings: settings, updated_at: 1.day.ago)
  # turnitin_data in the raw YAML forms the fixers' LIKE patterns match
  data = case mode
         when "md5", "2305", "2305_broken" then { status: "error", assignment_error: { error_code: 206 } }
         when "shard" then { status: "error", student_error: { error_code: 204, error_message: "no course" } }
         when "assignment" then { status: "error", assignment_error: { error_code: 419, error_message: "exists" } }
         end
  raw = case mode
        when "pending" then "--- \n:last_processed_attempt: 1\n"
        when "expired" then "--- \n:status: pending\n:status: error\n:assignment_error: !ruby/hash:ActiveSupport::HashWithIndifferentAccess\n  error_code: 217\n"
        end
  [s1, s2].each_with_index do |u, i|
    sub = assignment.submissions.find_by!(user: u)
    sub.update_columns(submission_type: "online_text_entry", body: "<p>An essay with enough words to submit.</p>",
                       submitted_at: 3.hours.ago, workflow_state: "submitted", attempt: 1)
    # a real submitted row: an lti_id and its first version
    sub.with_versioning(explicit: true) { sub.save! }
    updated = 2.hours.ago
    updated = mode == "shard" ? 4.hours.ago : 4.days.ago if delayed && i.zero?
    sub.update_columns(updated_at: updated)
    if raw
      text = (mode == "pending" && i == 1) ? "--- \n:last_processed_attempt: 1\nattachment_12345678: \n  :status: pending\n  :object_id: \"900100200\"\n" : raw
      Submission.where(id: sub).update_all(["turnitin_data = ?", text])
    elsif i.zero? || mode != "shard" || delayed
      sub.update_columns(turnitin_data: data)
    end
  end
  if delayed && mode == "shard"
    # Only the first assignment has an error old enough at enqueue. Both
    # of its submissions are eligible when the nested AssignmentFixer runs.
    Submission.find(W[:sub]).update_columns(turnitin_data: data, updated_at: 2.hours.ago)
  end
  Delayed::Job.delete_all
  name = { "md5" => "MD5Fixer", "2305" => "Error2305Fixer", "2305_broken" => "Error2305Fixer", "shard" => "ShardFixer",
           "assignment" => "AssignmentFixer", "pending" => "StuckInPendingFixer", "expired" => "ExpiredAccountFixer" }.fetch(mode)
  klass = SupportHelpers::Tii.const_get(name)
  # A delayed worker must use the cutoff captured by TiiFixer#initialize.
  Timecop.freeze(delayed ? 2.hours.ago : Time.now) do
    args = ["support@example.com", 3.days.ago]
    args << assignment.id if mode == "assignment"
    klass.new(*args).delay.monitor_and_fix
  end
end
