# frozen_string_literal: true

# Gate 1 seed for wave 22 calendar-dash (from w21 calendar-notify):
# multi-course AG, section sub-context AG, group-category AG, slot delete &
# last-slot cascade, rrule series create/update, child_event_data create/update,
# and admin-edited user-context calendar events.
require "json"
conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Setting.reset_cache!
RequestStore.clear!
Account.clear_special_account_cache!(force: true)
root = Account.default(force_create: true)
Account.site_admin(force_create: true)
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})

def make_user(acct, name, channel: true)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: acct, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: "#{name.downcase.tr(" ", ".")}@example.com").confirm! if channel
  u.preferences
  u.save!
  [u, p]
end

# Seed the dashboard's lazy account so its random UUID is the same
# on both sides of a restored DB snapshot.
root.manually_created_courses_account if %w[dashboard_edges menu_invitations widget_allowed limited_dashboard agent_dashboard].include?(ENV["CALENDAR_DASH_SET"])
admin, admin_p = make_user(root, "Admin One")
root.account_users.create!(user: admin)
teacher, teacher_p = make_user(root, "Teacher One")
ta_sec2, ta_sec2_p = make_user(root, "TA Two")
s1, s1_p = make_user(root, "Student One")
s2, s2_p = make_user(root, "Student Two")
s3, s3_p = make_user(root, "Student Three")
obs, obs_p = make_user(root, "Observer Two")
outsider, outsider_p = make_user(root, "Outsider")

c1 = Course.create!(name: "Biology", course_code: "BIO", account: root, workflow_state: "available")
c2 = Course.create!(name: "Chemistry", course_code: "CHM", account: root, workflow_state: "available")
sec1 = c1.course_sections.create!(name: "Section A")
sec2 = c1.course_sections.create!(name: "Section B")

c1.enroll_teacher(teacher, enrollment_state: "active")
c2.enroll_teacher(teacher, enrollment_state: "active")
c1.enroll_ta(ta_sec2, section: sec2, enrollment_state: "active", limit_privileges_to_course_section: true)
c1.enroll_student(s1, section: sec1, enrollment_state: "active")
c1.enroll_student(s2, section: sec2, enrollment_state: "active")
c2.enroll_student(s2, enrollment_state: "active")
c2.enroll_student(s3, enrollment_state: "active")
c1.enroll_user(obs, "ObserverEnrollment", enrollment_state: "active", associated_user_id: s2.id)

gc = c1.group_categories.create!(name: "Lab Teams")
g1 = gc.groups.create!(name: "Team Alpha", context: c1)
g1.add_user(s1, "accepted")
g1.add_user(s2, "accepted")
g2 = gc.groups.create!(name: "Team Beta", context: c1)
c1.enroll_student(s3, section: sec1, enrollment_state: "active")
g2.add_user(s3, "accepted")

["Event Date Changed", "New Event Created", "Appointment Canceled By User", "Appointment Reserved By User",
 "Appointment Reserved For User", "Appointment Deleted For User", "Appointment Group Deleted",
 "Appointment Group Updated", "Appointment Group Published"].each do |n|
  Notification.create!(name: n, category: "TestImmediately")
end

# 1. Multi-course AG
mc_ag = AppointmentGroup.create!(
  title: "Multi Office Hours",
  participants_per_appointment: 3,
  new_appointments: [["2027-01-10 12:00:00", "2027-01-10 13:00:00"], ["2027-01-10 13:00:00", "2027-01-10 14:00:00"]],
  contexts: [c1, c2]
)
mc_ag.publish!
mc_slot1, mc_slot2 = mc_ag.appointments.order(:id).to_a
mc_res_s1 = mc_slot1.reserve_for(s1, s1)
mc_res_s2 = mc_slot1.reserve_for(s2, s2)

# 2. Section-restricted AG (sec1 only)
sec_ag = AppointmentGroup.create!(
  title: "Sec A Hours",
  participants_per_appointment: 2,
  new_appointments: [["2027-01-11 12:00:00", "2027-01-11 13:00:00"], ["2027-01-11 13:00:00", "2027-01-11 14:00:00"]],
  contexts: [c1],
  sub_context_codes: ["course_section_#{sec1.id}"]
)
sec_ag.publish!
sec_slot1, sec_slot2 = sec_ag.appointments.order(:id).to_a
sec_res_s1 = sec_slot1.reserve_for(s1, s1)

# 3. Group-signup AG
grp_ag = AppointmentGroup.create!(
  title: "Group Demos",
  participants_per_appointment: 2,
  new_appointments: [["2027-01-12 12:00:00", "2027-01-12 13:00:00"], ["2027-01-12 13:00:00", "2027-01-12 14:00:00"]],
  contexts: [c1],
  sub_context_codes: ["group_category_#{gc.id}"]
)
grp_ag.publish!
grp_slot1, grp_slot2 = grp_ag.appointments.order(:id).to_a
grp_res = grp_slot1.reserve_for(g1, s1)

# 4. Single-slot AG (to test last-slot delete cascading to AG delete)
one_ag = AppointmentGroup.create!(
  title: "Final Slot",
  participants_per_appointment: 2,
  new_appointments: [["2027-01-13 12:00:00", "2027-01-13 13:00:00"]],
  contexts: [c1]
)
one_ag.publish!
one_slot = one_ag.appointments.order(:id).first
one_slot.reserve_for(s1, s1)

# 5. Series & single & child-event parent & user event
uuid = SecureRandom.uuid
series = (0..2).map do |i|
  c1.calendar_events.create!(
    title: "Weekly Lab",
    start_at: Time.utc(2026, 12, 14 + (7 * i), 10),
    end_at: Time.utc(2026, 12, 14 + (7 * i), 11),
    series_uuid: uuid,
    rrule: "FREQ=WEEKLY;INTERVAL=1;COUNT=3",
    series_head: i.zero? || nil
  )
end
single = c1.calendar_events.create!(
  title: "Single Lecture",
  start_at: Time.utc(2026, 12, 16, 10),
  end_at: Time.utc(2026, 12, 16, 11)
)
parent_ev = c1.calendar_events.new(
  title: "Sectioned Exam",
  start_at: Time.utc(2026, 12, 18, 10),
  end_at: Time.utc(2026, 12, 18, 11),
  child_event_data: [
    { context_code: "course_section_#{sec1.id}", start_at: "2026-12-18T10:00:00Z", end_at: "2026-12-18T11:00:00Z" }
  ]
)
parent_ev.updating_user = teacher
parent_ev.save!

user_ev = s1.calendar_events.create!(
  title: "Personal Note",
  start_at: Time.utc(2026, 12, 20, 10),
  end_at: Time.utc(2026, 12, 20, 11)
)

[series, single, parent_ev, user_ev, mc_ag, sec_ag, grp_ag, one_ag].flatten.each do |r|
  r.update_columns(created_at: 2.days.ago, updated_at: 2.days.ago)
end
del_ev = c1.calendar_events.create!(title: "Gone", start_at: Time.utc(2026, 12, 20, 10), end_at: Time.utc(2026, 12, 20, 11))
del_ev.destroy
# a teacher and a student in Denver, with dates on either side of a local midnight
tzt, tzt_p = make_user(root, "Zone Teacher")
tzs, tzs_p = make_user(root, "Zone Student")
tzt.update!(time_zone: "Mountain Time (US & Canada)")
tzs.update!(time_zone: "America/Denver")
c2.enroll_teacher(tzt, enrollment_state: "active")
c2.enroll_student(tzs, enrollment_state: "active")
tz_asg = c2.assignments.create!(title: "Late night lab", due_at: Time.utc(2026, 12, 10, 3, 30), points_possible: 10,
                                submission_types: "online_text_entry", workflow_state: "published")
tz_asg.submit_homework(tzs, submission_type: "online_text_entry", body: "done")
c2.assignments.create!(title: "Next year quiz", due_at: Time.utc(2027, 1, 1, 6, 0), points_possible: 5,
                       submission_types: "online_text_entry", workflow_state: "published")
c2.calendar_events.create!(title: "Evening review", start_at: Time.utc(2026, 12, 11, 2), end_at: Time.utc(2026, 12, 11, 3))
tzconv = tzt.initiate_conversation([tzs])
tzmsg = tzconv.add_message("hello zone", root_account_id: root.id)
inv, inv_p = make_user(root, "Invited Ivy")
c2.enroll_student(inv, enrollment_state: "invited")
c1.enroll_student(inv, enrollment_state: "invited")
c1.enroll_ta(inv, enrollment_state: "invited", allow_multiple_enrollments: true)
conv = teacher.initiate_conversation([s1])
conv.add_message("hi", root_account_id: root.id)
conv.update!(workflow_state: "read")
pending = AppointmentGroup.create!(title: "Unpublished", contexts: [c1])
broken = AppointmentGroup.create!(title: "Missing section", contexts: [c1],
                                  sub_context_codes: ["course_section_999999"])
broken.update_column(:workflow_state, "active")
if ENV["CALENDAR_DASH_SET"] == "timetable_edges"
  c1.update_columns(start_at: Time.utc(2027, 1, 1), conclude_at: Time.utc(2027, 1, 26))
end
if ENV["CALENDAR_DASH_SET"] == "feed_edges"
  root.enable_feature!(:discussion_checkpoints)
  single.update_columns(title: "कैलेंडर " * 13, location_name: "入口\r\n第二階", description: "An\u0001example\rwith controls")
  mc_res_s1.update_column(:effective_context_code, "course_#{c2.id},course_#{c1.id}")
  user_ev.update_column(:effective_context_code, "course_9999999")
  c1.assignments.create!(title: "Locked", due_at: Time.utc(2026, 12, 18), unlock_at: Time.utc(2026, 12, 15),
                             description: "hidden until the 15th", workflow_state: "published")
  parent = c1.assignments.create!(title: "Discussion", workflow_state: "published")
  %w[reply_to_topic reply_to_entry].each_with_index do |tag, index|
    parent.sub_assignments.create!(context: c1, title: "Discussion", sub_assignment_tag: tag,
                                   due_at: Time.utc(2026, 12, 19 + index), workflow_state: "published")
  end
  parent.update_column(:has_sub_assignments, true)
end
course_conv = nil
if ENV["CALENDAR_DASH_SET"] == "inbox_options"
  root.enable_feature!(:restrict_student_access)
  Account.site_admin.enable_feature!(:inbox_settings)
  course_conv = teacher.initiate_conversation([s1], false, context_type: "Course", context_id: c1.id)
  course_conv.add_message("start", root_account_id: root.id)
  root.settings[:enable_inbox_auto_response] = true
  root.settings[:enable_inbox_signature_block] = true
  root.save!
  Inbox::InboxService.update_inbox_settings_for_user(
    user_id: s2.id, root_account_id: root.id, use_signature: true, signature: "Student Two",
    use_out_of_office: true, out_of_office_first_date: Time.utc(2026, 12, 1),
    out_of_office_last_date: Time.utc(2026, 12, 31), out_of_office_subject: "Away",
    out_of_office_message: "Back in January"
  )
elsif ENV["CALENDAR_DASH_SET"] == "inbox_delay"
  Setting.set("max_immediate_conversation_participants", "1")
end
generated = {}
topics = {}
tag = nil
if %w[inbox_edges inbox_avatars].include?(ENV["CALENDAR_DASH_SET"])
  root.enable_service(:avatars) if ENV["CALENDAR_DASH_SET"] == "inbox_avatars"
  root.enable_feature!(:file_association_access)
  root.enable_feature!(:temporary_enrollments)
  s1.update_columns(avatar_image_url: "/files/789/download?verifier=one", avatar_image_source: "attachment")
  s2.update_columns(avatar_image_url: "http://localhost/images/thumbnails/32", avatar_image_source: "external")
  teacher.update_columns(avatar_image_url: nil, avatar_image_source: "gravatar")
  s3.enrollments.where(course: c1).update_all(temporary_enrollment_source_user_id: s2.id)
  EnrollmentState.where(enrollment_id: s3.enrollments.where(course: c1).select(:id)).update_all(state: "pending_active")
  root.settings[:allow_assign_to_differentiation_tags] = { value: true }
  root.save!
  category = c1.group_categories.create!(name: "Levels", non_collaborative: true)
  tag = c1.groups.create!(name: "Advanced", group_category: category)
  tag.add_user(s1, "accepted")
  topics = { course: c1, section: c1, override: c1, group: g1 }.to_h do |name, context|
    topic = context.discussion_topics.create!(title: "Topic #{name}", user: teacher, message: "Question", workflow_state: "active")
    if name == :section
      topic.update_column(:is_section_specific, true)
      DiscussionTopicSectionVisibility.create!(discussion_topic: topic, course_section: sec1)
    elsif name == :override
      topic.assignment_overrides.create!(set: sec2, title: "Section B")
      topic.update_column(:only_visible_to_overrides, true)
    end
    [name, topic.id]
  end
  generated = {
    added: { event_type: :users_added, user_ids: [s2.id, s1.id, s2.id] }.to_yaml,
    unknown: { event_type: :missing }.to_yaml,
    string_key: { "event_type" => "users_added", "user_ids" => [s1.id] }.to_yaml,
    list: [1, 2].to_yaml,
    broken: "--- ["
  }.transform_values do |body|
    cp = teacher.initiate_conversation([s1, s2], false)
    cp.add_message("start", root_account_id: root.id)
    msg = cp.add_message("event", root_account_id: root.id)
    msg.update_columns(generated: true, body:)
    cp.conversation_id
  end
end
links = {}
if %w[planner_edges horizon_edges assignment_moves].include?(ENV["CALENDAR_DASH_SET"])
  due = Time.utc(2026, 12, 10, 16)
  links[:assignment] = c1.assignments.create!(title: "Lab", workflow_state: "published")
  links[:unpublished] = c1.assignments.create!(title: "Hidden lab", workflow_state: "unpublished")
  links[:announcement] = c1.announcements.create!(title: "Change", message: "Lecture", user: teacher, workflow_state: "active")
  links[:discussion_topic] = c1.discussion_topics.create!(user: teacher, title: "Question", message: "?", todo_date: due, workflow_state: "active")
  links[:wiki_page] = c1.wiki_pages.create!(title: "Read", todo_date: due, workflow_state: "active")
  c1.wiki_pages.create!(title: "Read again", todo_date: due + 1.day, workflow_state: "active")
  links[:quiz] = c1.quizzes.create!(title: "Quiz")
  links[:quiz].publish!
  teacher.planner_notes.create!(title: "Old", todo_date: due, course: c1, linked_object: links[:assignment])
  c1.enroll_user(outsider, "ObserverEnrollment", enrollment_state: "active", associated_user_id: s1.id)
end
Message.delete_all
DelayedMessage.delete_all
StreamItem.delete_all
doc = nil
if ENV["CALENDAR_DASH_SET"] == "event_files"
  root.enable_feature!(:allow_attachment_association_creation)
  doc = Attachment.create!(context: c1, filename: "notes.txt", uploaded_data: StringIO.new("Lecture"))
elsif ENV["CALENDAR_DASH_SET"] == "horizon_edges"
  root.enable_feature!(:horizon_course_setting)
  c1.update_column(:horizon_course, true)
elsif ENV["CALENDAR_DASH_SET"] == "stale_stream"
  [
    [s1, "DiscussionEntry", { "discussion_topic_id" => 999999 }],
    [s2, "DiscussionEntry", {}],
    [s3, "AssessmentRequest", { "asset_type" => "Submission", "asset_id" => 999999 }],
    [teacher, "Course", { "type" => "Course" }]
  ].each do |viewer, kind, attributes|
    topic = c1.discussion_topics.create!(title: kind, message: "Mention", user: teacher, workflow_state: "active")
    StreamItem.generate_all(topic, [viewer.id])
    item = StreamItem.find_by!(asset: topic)
    item.stream_item_instances.where.not(user_id: viewer.id).delete_all
    item.update_columns(asset_type: kind, asset_id: topic.id + 900000,
                        data: { "id" => topic.id + 900000, "type" => kind }.merge(attributes))
  end
elsif ENV["CALENDAR_DASH_SET"] == "anonymous_stream"
  %w[full_anonymity partial_anonymity].each do |mode|
    topic = c1.discussion_topics.create!(title: mode, message: "News", user: teacher, workflow_state: "active")
    topic.update_column(:anonymous_state, mode)
    [s1, teacher].each do |author|
      reply = topic.discussion_entries.create!(user: author, message: "Hello", is_anonymous_author: author == s1)
      mention = Mention.new(user: s2, discussion_entry: reply, root_account: root)
      StreamItem.generate_all(mention, [teacher.id, s1.id, s2.id])
    end
  end
elsif ENV["CALENDAR_DASH_SET"] == "observer_overrides"
  c1.enroll_user(outsider, "ObserverEnrollment", enrollment_state: "active")
  assignment = c1.assignments.create!(title: "Group work", group_category: gc, due_at: Time.utc(2026, 12, 13),
                                      workflow_state: "published")
  [g2, g1].each_with_index do |group, index|
    assignment.assignment_overrides.create!(set: group, title: group.name, due_at_overridden: true,
                                             due_at: Time.utc(2026, 12, 10 + index))
  end
elsif ENV["CALENDAR_DASH_SET"] == "conference_sync"
  PluginSetting.find_or_create_by!(name: "big_blue_button") { |setting| setting.settings = { key: "value" } }
  conf = WebConference.create!(context: c1, user: teacher, conference_type: "BigBlueButton", title: "Existing")
  single.update_column(:web_conference_id, conf.id)
elsif ENV["CALENDAR_DASH_SET"] == "upcoming_edges"
  root.enable_feature!(:discussion_checkpoints)
  parent = c1.assignments.create!(title: "Discussion", workflow_state: "published")
  topic = c1.discussion_topics.create!(title: "Discussion", message: "Your view?", user: teacher, workflow_state: "active",
                                       assignment: parent, reply_to_entry_required_count: 2)
  %w[reply_to_topic reply_to_entry].each_with_index do |tag, index|
    parent.sub_assignments.create!(context: c1, title: topic.title, sub_assignment_tag: tag,
                                   due_at: Time.utc(2026, 12, 11 + index), workflow_state: "published")
  end
  parent.update_column(:has_sub_assignments, true)
  [[11, 15], [24, 14], [12, 29]].each do |base_day, override_day|
    a = c1.assignments.create!(title: "Class #{base_day}", workflow_state: "published", due_at: Time.utc(2026, 12, base_day))
    a.assignment_overrides.create!(set: sec1, title: "Section A", due_at: Time.utc(2026, 12, override_day), due_at_overridden: true)
  end
elsif ENV["CALENDAR_DASH_SET"] == "agent_dashboard"
  root.allow_feature!(:athena_learning_agent_button)
  c1.enable_feature!(:athena_learning_agent_button)
elsif ENV["CALENDAR_DASH_SET"] == "limited_dashboard"
  root.enable_feature!(:allow_limited_access_for_students)
  root.settings[:enable_limited_access_for_students] = true
  root.save!
elsif ENV["CALENDAR_DASH_SET"] == "widget_allowed"
  root.allow_feature!(:widget_dashboard)
  [s1, teacher, obs].each do |person|
    person.preferences[:widget_dashboard_user_preference] = true
    person.save!
  end
  c2.enroll_teacher(s2, enrollment_state: "active")
elsif ENV["CALENDAR_DASH_SET"] == "menu_invitations"
  pending_user = User.create!(name: "Pending User", workflow_state: "creation_pending")
  pending_user.communication_channels.create!(path: "outsider@example.com", path_type: "email",
                                               workflow_state: "unconfirmed")
  c1.enroll_student(pending_user, enrollment_state: "invited")
elsif ENV["CALENDAR_DASH_SET"] == "dashboard_edges"
  avatar = Attachment.create!(context: g1, uploaded_data: StringIO.new("group avatar"), filename: "group.txt")
  g1.update_columns(leader_id: s1.id, avatar_attachment_id: avatar.id)
  a = c1.assignments.create!(title: "Activity", workflow_state: "published", submission_types: "online_text_entry")
  sub = a.submit_homework(s1, submission_type: "online_text_entry", body: "work")
  sub.add_comment(author: teacher, comment: "feedback")
  StreamItem.generate_all(sub, [s1.id, teacher.id])
  topic = c1.discussion_topics.create!(title: "News", message: "News", user: teacher, workflow_state: "active")
  StreamItem.generate_all(topic, [s1.id, teacher.id])
elsif ENV["CALENDAR_DASH_SET"] == "stream_edges"
  c1.update_column(:time_zone, "America/New_York")
  s1.update_column(:time_zone, "America/Denver")
  s2.update_column(:time_zone, "Asia/Tokyo")
  users = [s1.id, s2.id, teacher.id]
  topic = c1.discussion_topics.create!(title: "Course stream", message: "News", user: teacher, workflow_state: "active")
  topic.update_column(:updated_at, Time.utc(2026, 12, 9, 6, 15))
  StreamItem.generate_all(topic, users)
  topic.update_column(:workflow_state, "unpublished")
  group_topic = g1.discussion_topics.create!(title: "Group stream", message: "Group news", user: s1, workflow_state: "active")
  StreamItem.generate_all(group_topic, users)
  entry = group_topic.discussion_entries.create!(user: s1, message: "Mention")
  mention = Mention.new(user: s2, discussion_entry: entry, root_account: root)
  StreamItem.generate_all(mention, [s2.id])
  note = c1.discussion_topics.create!(title: "Section stream", message: "Section A", user: teacher, workflow_state: "active")
  note.update_column(:is_section_specific, true)
  DiscussionTopicSectionVisibility.create!(discussion_topic: note, course_section: sec1)
  StreamItem.generate_all(note, users)
  [true, false].each do |anonymous|
    a = c1.assignments.create!(title: "Review #{anonymous}", workflow_state: "published",
                               submission_types: "online_text_entry", peer_reviews: true, anonymous_peer_reviews: anonymous)
    asset = a.submit_homework(s1, body: "Submission")
    reviewer = anonymous ? a.find_or_create_submission(s2) : a.submit_homework(s2, body: "Presenter")
    ar = AssessmentRequest.create!(assessor: s2, user: s1, asset:, assessor_asset: reviewer)
    StreamItem.generate_all(ar, users)
  end
end

puts({
  doc: doc&.id, links: links.transform_values(&:id), course_conv: course_conv&.conversation_id, generated:, topics:, tag: tag&.id, teacher: teacher.id, uuid: s1.uuid,
  child_ev: parent_ev.child_events.first.id, c1_feed: c1.feed_code, teacher_feed: teacher.feed_code, s1_feed: s1.feed_code,
  pending: pending.id, broken: broken.id,
  root: root.id, c1: c1.id, c2: c2.id, sec1: sec1.id, sec2: sec2.id, gc: gc.id, g1: g1.id, g2: g2.id,
  mc_ag: mc_ag.id, mc_slot1: mc_slot1.id, mc_slot2: mc_slot2.id, mc_res_s1: mc_res_s1.id, mc_res_s2: mc_res_s2.id,
  sec_ag: sec_ag.id, sec_slot1: sec_slot1.id, sec_slot2: sec_slot2.id, sec_res_s1: sec_res_s1.id,
  grp_ag: grp_ag.id, grp_slot1: grp_slot1.id, grp_slot2: grp_slot2.id, grp_res: grp_res.id,
  one_ag: one_ag.id, one_slot: one_slot.id,
  head: series[0].id, mid: series[1].id, single: single.id, parent_ev: parent_ev.id, user_ev: user_ev.id,
  s1: s1.id, s2: s2.id, conv: conv.conversation_id, del_ev: del_ev.id, tzconv: tzconv.conversation_id, tzmsg: tzmsg.id, tzs: tzs.id,
  obs_p: obs_p.id, admin_p: admin_p.id, teacher_p: teacher_p.id, ta_sec2_p: ta_sec2_p.id,
  inv_p: inv_p.id, tzt_p: tzt_p.id, tzs_p: tzs_p.id, s1_p: s1_p.id, s2_p: s2_p.id, s3_p: s3_p.id, outsider_p: outsider_p.id
}.to_json)
