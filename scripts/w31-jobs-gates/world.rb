# W31 jobs-gates world: one course with the records the ungated job tags read.
# Seeded once; every case starts from this snapshot and enqueues its jobs.
require "timecop"
Timecop.freeze(Time.iso8601("2026-06-15T12:00:00Z")) do
  if Shard.default(reload: true).is_a?(Switchman::DefaultShard)
    Shard.create!(default: true)
    Shard.default(reload: true)
  end
  categories = YAML.safe_load(ERB.new(File.read(Canvas::MessageHelper.find_message_path("notification_types.yml"))).result)
  categories.each do |c|
    c["notifications"].each { |n| Canvas::MessageHelper.create_notification(name: n["name"], delay_for: n["delay_for"], category: c["category"]) }
  end
  root = Account.default
  root.settings[:enable_alerts] = true
  root.save!
  teacher = User.create!(name: "Tara Teacher")
  teacher.communication_channels.create!(path: "tara@example.com", path_type: "email").confirm!
  s1 = User.create!(name: "Sam Student")
  s1.communication_channels.create!(path: "sam@example.com", path_type: "email").confirm!
  s2 = User.create!(name: "Sue Student")
  s2.communication_channels.create!(path: "sue@example.com", path_type: "email").confirm!
  s3 = User.create!(name: "Ned Newbie")
  s3.communication_channels.create!(path: "ned@example.com", path_type: "email")
  admin = User.create!(name: "Ada Admin")
  root.account_users.create!(user: admin)
  [teacher, s1, s2, s3, admin].each_with_index do |u, i|
    u.pseudonyms.create!(unique_id: "user#{i}@example.com", account: root, password: "asdfasdf1", password_confirmation: "asdfasdf1")
  end

  term = root.enrollment_terms.create!(name: "Fall", start_at: 30.days.ago, end_at: 60.days.from_now)
  course = root.courses.create!(name: "Gates 101", enrollment_term: term)
  course.offer!
  sec2 = course.course_sections.create!(name: "Section B")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(s1, enrollment_state: "active")
  course.enroll_student(s2, enrollment_state: "active", section: sec2)
  course.enroll_student(s3, enrollment_state: "invited")
  other = root.courses.create!(name: "Other 202", enrollment_term: term)
  other.offer!

  a1 = course.assignments.create!(title: "Essay", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published")
  sub = a1.submit_homework(s1, submission_type: "online_text_entry", body: "my essay")
  comment = sub.add_comment(author: teacher, comment: "nice work")
  peer = a1.submissions.find_by!(user: s2)
  areq = AssessmentRequest.create!(user: s1, asset: sub, assessor_asset: peer, assessor: s2)

  ann = course.announcements.create!(title: "Welcome", message: "hello class", user: teacher, workflow_state: "active")
  topic = course.discussion_topics.create!(title: "Chat", message: "discuss", user: teacher, workflow_state: "active")
  entry = topic.discussion_entries.create!(message: "first", user: s1)
  WebConference.insert({ title: "Office hours", conference_type: "Wimba", context_id: course.id, context_type: "Course",
                         user_id: teacher.id, uuid: "w31conf0000000000000000000000000000000001", root_account_id: root.id,
                         created_at: Time.now, updated_at: Time.now })
  conf = WebConference.last
  collab = Collaboration.new(context: course, user: teacher, title: "Notes")
  collab.save!(validate: false)
  conv = Conversation.initiate([teacher, s1, s2], false, context_type: "Course", context_id: course.id)
  cmsg = conv.add_message(teacher, "hello all", root_account_id: root.id)

  AccountNotification.create!(account: root, subject: "Maintenance", message: "Down at noon", user: admin,
                              start_at: 1.hour.ago, end_at: 1.day.from_now, send_message: true)
  puts "SEED_OK " + {
    course: course.id, other: other.id, sec2: sec2.id, term: term.id, teacher: teacher.id, s1: s1.id, s2: s2.id, s3: s3.id,
    admin: admin.id, a1: a1.id, sub: sub.id, comment: comment.id, areq: areq.id, ann: ann.id, topic: topic.id,
    entry: entry.id, conf: conf.id, collab: collab.id, conv: conv.id, cmsg: cmsg.id
  }.to_json
end
