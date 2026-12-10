# w21 groups extra seed on top of groups-a/seed_conf.rb + w20-groups/seed_extra.rb.
# 1. Communities group needing approval
comm_cat = GroupCategory.communities_for(root)
comm_grp = comm_cat.groups.create!(name: "Study Comm", context: root, join_level: "parent_context_request")

# 2. Group with active conference that has start_at set and started_at = nil
g_nostart = course.groups.create!(name: "Team NoStart", group_category: cat)
g_nostart.wiki
g_nostart.add_user(s1, "accepted")
c_nostart = g_nostart.web_conferences.create!(title: "NoStartedAt Conf", conference_type: "BigBlueButton", user: s1)
c_nostart.add_initiator(s1)
c_nostart.update_columns(start_at: Time.zone.parse("2026-05-04 11:30:00"), started_at: nil, end_at: nil)

# 3. EtherPad plugin for collaborations#create
PluginSetting.where(name: "etherpad").delete_all
PluginSetting.create!(name: "etherpad", settings: { domain: "etherpad.test" })

# 4. Eportfolio with an existing `to_be_zipped` attachment (for export existing-zip cases)
ep_zip = Eportfolio.create!(user: s1, name: "S1 Zip Folio", public: false)
ep_zip_cat = ep_zip.eportfolio_categories.create!(name: "Home")
ep_zip_entry = ep_zip.eportfolio_entries.create!(name: "Entry", eportfolio_category: ep_zip_cat)
att_zipping = ep_zip.attachments.build(display_name: "eportfolio.zip")
att_zipping.workflow_state = "to_be_zipped"
att_zipping.file_state = "0"
att_zipping.user = s1
att_zipping.save!
ep_zip.update_columns(updated_at: Time.zone.parse("2026-05-04 11:00:00"))
ep_zip_entry.update_columns(updated_at: Time.zone.parse("2026-05-04 11:00:00"))
att_zipping.update_columns(created_at: Time.zone.parse("2026-05-04 11:50:00"), updated_at: Time.zone.parse("2026-05-04 11:50:00"))

# 5. Accessibility: educator_dashboard + account_statistics + course statistic + AI flags + issue id
site_admin.enable_feature!(:a11y_checker_account_statistics)
site_admin.enable_feature!(:a11y_checker_ai_alt_text_generation)
site_admin.enable_feature!(:a11y_checker_ai_table_caption_generation)
root.enable_feature!(:educator_dashboard)
root.enable_feature!(:a11y_checker_ga1)
root.enable_feature!(:a11y_checker_ignite_ai)
a11y_stat = AccessibilityCourseStatistic.create!(
  course: course,
  workflow_state: "active",
  active_issue_count: 3,
  resolved_issue_count: 1,
  closed_issue_count: 2
)
a11y_issue = AccessibilityIssue.where(course: course, workflow_state: "active").order(:id).first
a11y_page = course.wiki_pages.where("title LIKE 'A11y %'").order(:id).first
a11y_table_page = course.wiki_pages.create!(title: "A11y Table", body: "<table><tr><td>hi</td></tr></table>")

# 6. Microsoft Sync: course with feature + setting enabled, plus course with feature off, plus pre-existing running group
root.enable_feature!(:microsoft_group_enrollments_syncing)
root.settings[:microsoft_sync_enabled] = true
root.save!
ms_course = root.courses.create!(name: "MS Sync Course", workflow_state: "available")
ms_course.enroll_teacher(teacher, enrollment_state: "active")
ms_course.enroll_student(s1, enrollment_state: "active")

ms_running = root.courses.create!(name: "MS Running Course", workflow_state: "available")
ms_running.enroll_teacher(teacher, enrollment_state: "active")
MicrosoftSync::Group.create!(course: ms_running, workflow_state: "running")

ms_cooldown = root.courses.create!(name: "MS Cooldown Course", workflow_state: "available")
ms_cooldown.enroll_teacher(teacher, enrollment_state: "active")
MicrosoftSync::Group.create!(
  course: ms_cooldown,
  workflow_state: "completed",
  last_manually_synced_at: Time.zone.parse("2026-05-04 11:55:00")
)

ms_deleted = root.courses.create!(name: "MS Deleted Course", workflow_state: "available")
ms_deleted.enroll_teacher(teacher, enrollment_state: "active")
mg_del = MicrosoftSync::Group.create!(course: ms_deleted)
mg_del.destroy!

# Give admin site_admin account_user for cooldown bypass & view_error_reports
site_admin.account_users.create!(user: admin) unless site_admin.account_users.where(user: admin).exists?

puts($seed.merge(
  cat_id: cat.id,
  comm_grp: comm_grp.id,
  g_nostart: g_nostart.id,
  ep_zip: ep_zip.id,
  ep_zip_entry: ep_zip_entry.id,
  a11y_stat: a11y_stat.id,
  a11y_issue: a11y_issue.id,
  a11y_page: a11y_page.id,
  a11y_table_page: a11y_table_page.id,
  ms_course: ms_course.id,
  ms_running: ms_running.id,
  ms_cooldown: ms_cooldown.id,
  ms_deleted: ms_deleted.id,
  teacher_id: teacher.id,
).to_json)
