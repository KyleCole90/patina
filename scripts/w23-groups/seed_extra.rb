if ENV["W22_SET"] == "portfolios"
  deleted = Eportfolio.create!(user: s1, name: "offer")
  deleted.destroy
  u_root.update_columns(locked: true)
  ep_entry.update!(content: [
    nil, false,
    "contains content attachment_id submission_id",
    { section_type: "weird<&", content: "not displayed" },
    { section_type: "rich_text", content: "equation", attachment_id: "no", submission_id: 4 },
    { section_type: "submission", submission_id: "missing" },
    { section_type: "submission" },
    { content: "<b>sample</b>" }
  ])
  Setting.set("eportfolio_title_spam_keywords", " , offer , x.y, abc.def , ")
  Setting.set("eportfolio_content_spam_keywords", "special")
  $seed.merge!(deleted: deleted.id)
end
$seed[:ep_cat] = ep_cat.id
root.disable_feature!(:a11y_checker_ga1) if ENV["W22_SET"] == "disabled"
if ENV["W22_SET"] == "issues"
  c_file.update_columns(updated_at: Time.utc(2026, 1, 1))
  attachment_issue = a11y_issue.dup
  attachment_issue.context = c_file
  attachment_issue.save!(validate: false)
  attachment_issue.update_columns(wiki_page_id: nil, assignment_id: nil, attachment_id: c_file.id,
                                  discussion_topic_id: nil, announcement_id: nil, is_syllabus: false,
                                  created_at: Time.utc(2026, 2, 1))
  $seed[:file_issue] = attachment_issue.id
  site_admin.enable_feature!(:a11y_checker_additional_resources)
  root.enable_feature!(:a11y_checker)
end
if ENV["W22_SET"] == "limit"
  pages = (1..1001).map do |i|
    a11y_page.attributes.except("id").merge("title" => "Page #{i}", "url" => "page-#{i}")
  end
  WikiPage.insert_all!(pages)
end
if ENV["W22_SET"] == "submissions"
  asg = course.assignments.create!(title: "Files", submission_types: "online_upload", workflow_state: "published")
  upload = asg.submit_homework(s1, submission_type: "online_upload", attachments: [u_file])
  text = asg2.submissions.find_by!(user: s1)
  text.update_columns(body: "<p>Student <b>text</b></p>", submission_type: "online_text_entry")
  $seed.merge!(upload: upload.id, text: text.id)
  %w[media_recording online_url basic_lti_launch].each do |kind|
    assignment = course.assignments.create!(title: kind, submission_types: "online_url", workflow_state: "published")
    sub = assignment.submit_homework(s1, submission_type: "online_url", url: "https://example.org/")
    sub.update_columns(submission_type: kind, media_comment_type: "audio", media_comment_id: "abc123") if kind == "media_recording"
    sub.update_columns(submission_type: kind) if kind == "basic_lti_launch"
    sub.update_columns(processed: true, attachment_id: u_file.id) if kind == "online_url"
    $seed[kind] = sub.id
  end
end
if ENV["W22_SET"] == "groups"
  sis_g2.update_columns(stuck_sis_fields: "name,description")
  $seed[:acct_group] = acct_cat_g.id
end
if ENV["W22_SET"] == "categories"
  Setting.set("max_groups_in_new_category", "2")
  course.group_categories.create!(name: "Existing", sis_source_id: "existing")
end
if ENV["W22_SET"] == "profiles"
  root.settings[:enable_profiles] = true
  root.save!
  $seed[:verifier] = ep.uuid
end
if ENV["W22_SET"] == "events"
  s1.update_columns(time_zone: "Eastern Time (US & Canada)")
  start = Time.utc(2026, 5, 5, 2)
  group = course.groups.create!(name: "Events group")
  group.add_user(s1, "accepted")
  group.wiki
  group.calendar_events.create!(title: "Group event", start_at: start, end_at: start + 1.hour)
  own = s1.calendar_events.create!(title: "My reservation", start_at: start + 2.hours, end_at: start + 3.hours)
  own.update_columns(effective_context_code: "course_#{course.id},group_#{group.id}")
  $seed[:event_group] = group.id
end
teacher.update_columns(time_zone: "Eastern Time (US & Canada)") if ENV["W22_SET"] == "conferences"
if ENV["W22_SET"] == "exports"
  root.settings[:require_confirmed_email] = true
  root.save!
  outsider.communication_channels.update_all(workflow_state: "unconfirmed")
  blank = Eportfolio.create!(user: s1, name: "No name")
  att_zipping.update_columns(filename: "missing.zip", workflow_state: "zipped")
  empty = att_zipping.dup
  empty.context = blank
  empty.filename = nil
  empty.save!(validate: false)
  empty.update_columns(created_at: att_zipping.created_at, workflow_state: "zipped", filename: nil)
  $seed[:blank_zip] = blank.id
end
if ENV["W22_SET"] == "placements"
  site_admin.enable_feature!(:conference_selection_lti_placement)
  conf.settings[:lti_settings] = { "title" => "scheduled" }
  conf.save!
end
if ENV["W22_SET"] == "roster"
  root.enable_service(:avatars)
  root.save!
  e_s1.update!(limit_privileges_to_course_section: true)
  other_teacher, = make_user(root, "Other Section")
  section = course.course_sections.create!(name: "Other Section")
  course.enroll_teacher(other_teacher, section:, enrollment_state: "active")
  group.add_user(s1, "accepted")
  group.add_user(s2, "accepted")
end
if ENV["W22_SET"] == "collaborations"
  pad = EtherpadCollaboration.create!(context: course, user: s1, title: "Review", collaboration_type: "EtherPad")
  pad.update_members([s2], [])
  $seed[:pad] = pad.id
  members_pad = EtherpadCollaboration.create!(context: course, user: s1, title: "Members", collaboration_type: "EtherPad")
  members_pad.update_members([s2], [group])
  $seed[:members_pad] = members_pad.id
  empty_pad = EtherpadCollaboration.create!(context: group, user: s1, title: "Group review", collaboration_type: "EtherPad")
  empty_pad.collaborators.delete_all
  empty_pad.update_columns(uuid: nil)
  $seed[:empty_pad] = empty_pad.id
end
if ENV["W22_SET"] == "career"
  root.enable_feature!(:horizon_course_setting)
  root.settings[:horizon_account_ids] = [root.id]
  root.settings[:horizon_account] = { value: true }
  root.save!
end
if ENV["W22_SET"] == "sections"
  ep_entry.update_columns(content: [["shape"]])
end
course.update_columns(horizon_course: true) if ENV["W22_SET"] == "horizon"
if ENV["W22_SET"] == "tabs"
  course.update!(tab_configuration: [Course::TAB_COLLABORATIONS, Course::TAB_CONFERENCES, Course::TAB_COLLABORATIONS_NEW].map { |id| { id:, hidden: true } })
end
if ENV["W22_SET"] == "unconfigured"
  PluginSetting.where(name: %w[etherpad google_drive]).delete_all
  root.disable_feature!(:new_collaborations)
end
if %w[distribution syncbatch].include?(ENV["W22_SET"])
  # Give each shuffled pool one eligible student. The section batch
  # still exercises two groups and both membership notifications.
  eligible = ENV["W22_SET"] == "syncbatch" ? [s1.id, s2.id] : [s1.id]
  course.enrollments.where(type: "StudentEnrollment").where.not(user_id: eligible).update_all(workflow_state: "deleted")
  section = course.course_sections.create!(name: "Other Section")
  course.enrollments.where(user_id: s2.id).update_all(course_section_id: section.id)
  course.groups.create!(name: "Test group", group_category: plain_cat)
  if ENV["W22_SET"] == "syncbatch"
    course.groups.create!(name: "Second group", group_category: plain_cat)
    plain_cat.update_columns(auto_leader: "first")
  end
end
if ENV["W22_SET"] == "pages"
  admin.set_preference(:course_nicknames, course.id, "Study <Course>")
  $seed[:account_page] = root.id
  $seed[:section_page] = course.default_section.id
  $seed[:acct_group] = acct_cat_g.id
end
if ENV["W22_SET"] == "people"
  full = course.groups.create!(name: "Full", group_category: plain_cat, max_membership: 2)
  full.add_user(s1, "accepted")
  full.add_user(teacher, "accepted")
  $seed[:full] = full.id
  acct_cat_g.add_user(s1, "accepted")
  group.add_user(s1, "accepted")
  $seed[:acct_group] = acct_cat_g.id
end
if ENV["W22_SET"] == "refusals"
  fake = course.student_view_student
  $seed[:fake_p] = fake.pseudonyms.create!(account: root, unique_id: "student_view@example.org").id
  community = GroupCategory.communities_for(root)
  community.update_columns(self_signup: "enabled")
  $seed[:community] = community.id
end
if ENV["W22_SET"] == "meeting_events"
  existing = course.web_conferences.create!(title: "Linked", user: teacher, conference_type: "BigBlueButton")
  existing.add_initiator(teacher)
  course.calendar_events.create!(title: "Linked", web_conference: existing, start_at: Time.utc(2026, 4, 7, 12))
  $seed[:existing] = existing.id
end
if ENV["W22_SET"] == "activity"
  group.add_user(s1, "accepted")
  group.wiki
  root.enable_feature!(:instui_nav)
  group.announcements.create!(title: "Group announcement", message: "<p>Message</p>", user: teacher)
  gconf.update_columns(start_at: Time.utc(2026, 5, 4, 11), end_at: Time.utc(2026, 5, 4, 13), settings: { scheduled_date: Time.utc(2027) })
end
if ENV["W22_SET"] == "event_api"
  ended = course.web_conferences.create!(title: "Finished", user: teacher, conference_type: "BigBlueButton")
  ended.add_initiator(teacher)
  ended.update_columns(started_at: Time.utc(2020, 1, 1), ended_at: Time.utc(2020, 1, 2),
                       start_at: Time.utc(2020, 1, 1), end_at: Time.utc(2020, 1, 2))
  $seed[:ended] = ended.id
  PluginSetting.create!(name: "wimba", settings: {}) unless PluginSetting.exists?(name: "wimba")
end
if ENV["W22_SET"] == "drive"
  PluginSetting.create!(name: "google_drive", settings: {}) unless PluginSetting.exists?(name: "google_drive")
  doc = EtherpadCollaboration.create!(context: course, user: s1, title: "Review", collaboration_type: "EtherPad")
  Collaboration.where(id: doc.id).update_all(type: "GoogleDocsCollaboration", collaboration_type: "Google Docs", document_id: "doc-id")
  doc.collaborators.delete_all
  $seed[:doc] = doc.id
  orphan = EtherpadCollaboration.create!(context: course, user: s1, title: "No author", collaboration_type: "EtherPad")
  Collaboration.where(id: orphan.id).update_all(type: "GoogleDocsCollaboration", collaboration_type: "Google Docs",
                                                user_id: nil, document_id: "orphan-id")
  $seed[:orphan] = orphan.id
end
puts $seed.to_json
