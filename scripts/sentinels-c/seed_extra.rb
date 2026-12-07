# frozen_string_literal: true

# Cat'ed after sentinels-b/seed.rb: rows the w19 sentinels-c cases need.
extra = {}
# a user whose only enrollment in the course is rejected (limit_user)
rejected = User.create!(name: "Rejected One")
course.enroll_student(rejected, enrollment_state: "rejected")
extra[:rejected_id] = rejected.id
# the seed's outcome, linked into the course (outcomes#show finds it)
course.root_outcome_group.add_outcome(outcome)
# course3's late policy (late_policy#update validations)
course3.create_late_policy!(late_submission_deduction: 5)
# an outcome linked into the root account (account outcomes#show)
acct_outcome = root.created_learning_outcomes.create!(title: "Account Outcome", short_description: "ao")
root.root_outcome_group.add_outcome(acct_outcome)
extra[:acct_outcome] = acct_outcome.id
seeded = JSON.parse($seed_lines.reverse.find { |l| l.start_with?("{") })
$stdout.puts(seeded.merge(extra.transform_keys(&:to_s)).to_json)
