# Runs under `rails runner` (test env) for http_diff.py. Empties the slot's
# canvas_test DB, builds courses with the accessibility checker on, scans
# one with the real CourseScanService, varies the scan and issue states, and
# prints the ids as JSON.
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s

conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map do |t|
  "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})"
end
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear
LocalCache.reset
MultiCache.reset
Setting.reset_cache!
Account.clear_special_account_cache!(force: true)

root = Account.default
sub = root.sub_accounts.create!(name: "sub", root_account: root)
sub.enable_feature!(:a11y_checker)
Account.site_admin.enable_feature!(:a11y_checker_additional_resources)

def user(name)
  u = User.create!(name:, browser_locale: "en")
  p = u.pseudonyms.create!(unique_id: "#{name}@example.com", account: Account.default)
  [u, p]
end
teacher, teacher_p = user("teacher")
student, student_p = user("student")
admin, admin_p = user("admin")
root.account_users.create!(user: admin)

def course(account, teacher, student, name, eap: true)
  c = Course.create!(account:, root_account: Account.default, name:, workflow_state: "available")
  c.enable_feature!(:a11y_checker_eap) if eap
  c.enroll_teacher(teacher, enrollment_state: "active")
  c.enroll_student(student, enrollment_state: "active")
  c
end
scanned = course(sub, teacher, student, "scanned")
empty = course(sub, teacher, student, "empty")
off = course(sub, teacher, student, "off", eap: false)

html = ->(f) { File.read(Rails.root.join("spec/selenium/accessibility_checker/html", f)) }
fixtures = Dir[Rails.root.join("spec/selenium/accessibility_checker/html/{single_issues,multiple_issues,valid}/*.html")].sort
fixtures.each_with_index do |path, i|
  rel = path.split("/html/").last
  title = (i == 0) ? "Searchable Item" : "#{File.basename(path, ".html").titleize} #{i}"
  scanned.wiki_pages.create!(title:, body: html.(rel), workflow_state: i.even? ? "active" : "unpublished")
end
scanned.wiki_pages.create!(title: "50% off_sale \\ page", body: html.("single_issues/missing_alt_text.html"))
scanned.assignments.create!(title: "alt assignment", description: html.("single_issues/missing_alt_text.html"), workflow_state: "published")
scanned.discussion_topics.create!(title: "a topic", message: html.("single_issues/heading_sequence.html"), workflow_state: "active")
scanned.announcements.create!(title: "an announcement", message: html.("single_issues/table_no_headers.html"))

progress = Progress.create!(tag: Accessibility::CourseScanService::SCAN_TAG, context: scanned)
progress.start!
Accessibility::CourseScanService.scan(progress)

scans = AccessibilityResourceScan.where(course: scanned).order(:id).to_a
issues = AccessibilityIssue.where(course: scanned).order(:id).to_a
issues[0]&.update!(workflow_state: "resolved")
issues[1]&.update!(workflow_state: "dismissed")
issues[2]&.update!(workflow_state: "closed")
scans[1]&.update!(workflow_state: "failed", error_message: "boom <b>&</b>")
scans[2]&.update!(workflow_state: "queued")
scans[3]&.update!(closed_at: Time.zone.parse("2025-04-01 10:00:00.5"))
scans.each(&:update_issue_count!)

Account.site_admin.enable_feature!(:a11y_checker_account_statistics)
AccessibilityCourseStatistic.create!(course: scanned, active_issue_count: 3, resolved_issue_count: 1, workflow_state: "active")
AccessibilityCourseStatistic.create!(course: empty, active_issue_count: 7, resolved_issue_count: 2, workflow_state: "deleted")
other_term = root.enrollment_terms.create!(name: "other term")
off.update!(enrollment_term: other_term)

puts JSON.generate({
                     root: root.id, sub: sub.id, term: other_term.id,
                     teacher: teacher_p.id, student: student_p.id, admin: admin_p.id,
                     scanned: scanned.id, empty: empty.id, off: off.id,
                     scans: scans.size, issues: issues.size,
                     rule_types: issues.map(&:rule_type).uniq
                   })
