require "/gate/case_helper"
# Course#ingest_horizon_content for a horizon course (open-source PineClient
# has no allowed_attachment_content_types) and for a plain course (no-op).
gate_case do
  account = Account.default
  account.enable_feature!(:horizon_course_setting)
  horizon = Course.create!(account:, name: "Horizon", workflow_state: "available")
  horizon.update_columns(horizon_course: true)
  plain = Course.find(W[:course])
  Delayed::Job.delete_all
  horizon.delay.ingest_horizon_content
  plain.delay.ingest_horizon_content
end
