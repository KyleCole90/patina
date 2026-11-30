# frozen_string_literal: true
# w14 batch 3: reports_tab with report history (complete with a file,
# extra_text, an in-progress report, an errored report at progress 100).
require Rails.root.join("rust/scripts/accounts/w14_reset.rb").to_s
root = Account.default
admin, pa = w14_user(root, "Ad Min")
root.account_users.create!(user: admin)
stu, ps = w14_user(root, "Stu Dent")
tz, ptz = w14_user(root, "Tz Admin")
tz.update!(time_zone: "America/Denver")
root.account_users.create!(user: tz)
root.account_reports.create!(user: admin, report_type: "course_storage_csv").run_report(synchronous: true)
root.account_reports.create!(user: admin, report_type: "zero_activity_csv", workflow_state: "created")
r = root.account_reports.create!(user: admin, report_type: "last_user_access_csv", workflow_state: "error", progress: 100)
r.update_columns(parameters: { "extra_text" => "Term: <All> & co" }, created_at: Time.utc(2024, 3, 5, 6, 30))
root.account_reports.where(report_type: "course_storage_csv").update_all(created_at: Time.utc(Time.now.utc.year, 1, 2, 7, 0))
old = root.account_reports.create!(user: admin, report_type: "grade_export_csv", workflow_state: "running", progress: 40)
old.update_columns(created_at: Time.utc(2024, 3, 5, 14, 0))
sub = root.sub_accounts.create!(name: "Sub")
puts({ term: root.default_enrollment_term.id, account_id: root.id, sub: sub.id, admin: pa.id, stu: ps.id, tz: ptz.id, u_admin: admin.id, u_stu: stu.id,
       att: root.account_reports.where(report_type: "course_storage_csv").first.attachment_id }.merge(w14_more_ids).to_json)
