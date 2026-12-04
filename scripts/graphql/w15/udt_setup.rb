# frozen_string_literal: true
# Twin fixtures for UpdateDiscussionTopic (wave 15: future unlock, initial post).
require "json"
tag = "w15udt_#{Time.now.to_i}_#{rand(100_000)}"
root = Account.default
# phase "ann" makes the announcement notification (the announcement spec does);
# phase "plain" has none (the edit page spec), and the verify step removes it
ANN = ARGV[0] == "ann"
Notification.find_or_create_by!(name: "New Announcement") { |n| n.category = "Announcement" } if ANN

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: "#{n} #{side}", short_name: n, sortable_name: n)
    u.register!
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  student, sp = mk.call("student")
  cc = student.communication_channels.create!(path: "#{tag}_s_#{side}@example.com", path_type: "email") { |c| c.workflow_state = "active" }
  if ANN
    n = Notification.find_by(name: "New Announcement")
    NotificationPolicy.find_or_initialize_by(notification: n, communication_channel: cc).update!(frequency: "immediately")
  end
  course = root.courses.create!(name: "UDT #{side}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  a1 = course.announcements.create!(title: "A1", message: "<p>a1</p>", user: teacher)
  a1.delayed_post_at = 1.day.from_now
  a1.save!
  a2 = course.announcements.create!(title: "A2", message: "<p>a2</p>", user: teacher)
  a2.delayed_post_at = 10.days.from_now
  a2.save!
  a3 = course.announcements.create!(title: "A3", message: "<p>a3</p>", user: teacher)
  a3.delayed_post_at = 3.days.from_now
  a3.save!
  folder = Folder.root_folders(teacher).first
  att0 = course.attachments.create!(uploaded_data: StringIO.new("old"), filename: "old.txt", display_name: "old.txt")
  att = teacher.attachments.create!(uploaded_data: StringIO.new("new file"), filename: "new.zip", display_name: "new.zip", folder:, user: teacher)
  t4 = course.discussion_topics.create!(
    title: "T4", message: "<p>T4</p>", user: teacher, is_anonymous_author: false, anonymous_state: "full_anonymity",
    todo_date: "Thu, 12 Oct 2023 15:59:59 UTC +00:00", allow_rating: true, only_graders_can_rate: true,
    podcast_enabled: true, podcast_has_student_posts: true, require_initial_post: true, discussion_type: "side_comment",
    delayed_post_at: "Tue, 10 Oct 2023 16:00:00 UTC +00:00", lock_at: "Wed, 11 Nov 2023 15:59:59.999999 UTC +00:00",
    attachment: att0
  )
  t5 = course.discussion_topics.create!(title: "T5", message: "<p>T5</p>", user: teacher, require_initial_post: true)
  # post_delayed topics, as the new page leaves a topic with a future date
  pd = (6..11).to_h do |i|
    t = course.discussion_topics.create!(title: "T#{i}", message: "<p>T#{i}</p>", user: teacher,
                                         delayed_post_at: 2.days.from_now, workflow_state: "post_delayed")
    ["t#{i}", t]
  end
  att1 = course.attachments.create!(uploaded_data: StringIO.new("kept"), filename: "kept.txt", display_name: "kept.txt")
  pd["t11"].update!(attachment: att1)
  att2 = teacher.attachments.create!(uploaded_data: StringIO.new("new2"), filename: "new2.txt", display_name: "new2.txt", folder:, user: teacher)
  {
    "teacher_pid" => tp.id, "student_pid" => sp.id, "teacher_id" => teacher.id, "student_id" => student.id,
    "course_id" => course.id, "a1_id" => a1.id, "a2_id" => a2.id, "a3_id" => a3.id, "t4_id" => t4.id, "t5_id" => t5.id,
    "att_id" => att.id, "att0_id" => att0.id,
    "att1_id" => att1.id, "att2_id" => att2.id, "t6_delayed" => pd["t6"].delayed_post_at.utc.iso8601(6),
    **pd.transform_keys { |k| "#{k}_id" }.transform_values(&:id),
    "a1_delayed" => a1.delayed_post_at.utc.iso8601, "a3_delayed" => a3.delayed_post_at.utc.iso8601(6),
    "since" => Time.now.utc.iso8601(6)
  }
end

puts JSON.generate("rails" => twin(root, tag, "r"), "rust" => twin(root, tag, "u"))
