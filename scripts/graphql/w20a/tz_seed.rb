# frozen_string_literal: true
# w20 graphql-a: put the exec fixtures in zones and lock the fixture topic.
# ARGV: setup json, user zone ("utc" clears), root account zone ("keep")
require "json"
s = JSON.parse(File.read(ARGV[0]))
zone = (ARGV[1] == "utc") ? nil : ARGV[1]
ids = [s["teacher_id"], s["student_id"], Pseudonym.find(s["outsider_pid"]).user_id]
User.where(id: ids).find_each { |u| u.update_column(:time_zone, zone) }
root = Account.find(s["root"])
root.update!(default_time_zone: ARGV[2]) unless ARGV[2] == "keep"
course = Course.find(s["course"])
course.update_column(:time_zone, "Asia/Tokyo")
topic = DiscussionTopic.find(s["topic"])
topic.update_columns(lock_at: Time.utc(2026, 1, 15, 3, 30), locked: false)
unless topic.discussion_entries.exists?
  e1 = topic.discussion_entries.create!(message: "e1", user: User.find(s["teacher_id"]))
  e2 = topic.discussion_entries.create!(message: "e2", user: User.find(s["teacher_id"]))
  e2.destroy
end

# differentiated visibility for the student (only once per fixture course)
unless course.quizzes.where(title: "w20 hidden").exists?
  other = course.course_sections.create!(name: "w20 other")
  q1 = course.quizzes.create!(title: "w20 visible"); q1.publish!
  q2 = course.quizzes.create!(title: "w20 hidden", only_visible_to_overrides: true); q2.publish!
  q2.assignment_overrides.create!(set: other)
  course.quizzes.create!(title: "w20 unpublished")
  q3 = course.quizzes.create!(title: "w20 open"); q3.publish!
  p1 = course.wiki_pages.create!(title: "w20 hidden page", body: "x", only_visible_to_overrides: true)
  p1.assignment_overrides.create!(set: other)
  course.wiki_pages.create!(title: "w20 open page", body: "x")
  d1 = course.discussion_topics.create!(title: "w20 other section", message: "m", user: User.find(s["teacher_id"]),
                                        is_section_specific: true, course_sections: [other])
  course.discussion_topics.create!(title: "w20 unpublished topic", message: "m", user: User.find(s["teacher_id"]), workflow_state: "unpublished")
  ga = course.assignments.create!(title: "w20 graded", submission_types: "discussion_topic", only_visible_to_overrides: true, workflow_state: "published")
  ga.assignment_overrides.create!(set: other)
  m2 = course.context_modules.create!(name: "w20 module for other")
  m2.add_item(type: "quiz", id: q1.id)
  m2.assignment_overrides.create!(set: other)
end

# extra viewers: a section-limited TA, a student in the other section, observers
other = course.course_sections.find_by(name: "w20 other")
extra = JSON.parse(File.read(ARGV[0].sub(".json", "_extra.json"))) rescue nil
unless extra
  mk = lambda do |name|
    u = User.create!(name: "W20 #{name}")
    u.update_column(:time_zone, zone)
    [u, u.pseudonyms.create!(unique_id: "w20_#{name.downcase.tr(" ", "_")}_#{u.id}", account: root)]
  end
  ta, tap = mk.call("Limited TA")
  course.enroll_ta(ta, section: other, enrollment_state: "active", limit_privileges_to_course_section: true)
  st2, _ = mk.call("Other Student")
  course.enroll_student(st2, section: other, enrollment_state: "active")
  inactive, _ = mk.call("Inactive Student")
  course.enroll_student(inactive, enrollment_state: "active").deactivate
  obs, obp = mk.call("Observer")
  course.enroll_user(obs, "ObserverEnrollment", enrollment_state: "active", associated_user_id: s["student_id"])
  lone, lonep = mk.call("Lone Observer")
  course.enroll_user(lone, "ObserverEnrollment", enrollment_state: "active")
  extra = { "limited_ta_pid" => tap.id, "observer_pid" => obp.id, "lone_observer_pid" => lonep.id }
  File.write(ARGV[0].sub(".json", "_extra.json"), JSON.generate(extra))
end
dead = topic.discussion_entries.where(workflow_state: "deleted").pick(:id)
live = topic.discussion_entries.where.not(workflow_state: "deleted").pick(:id)
File.write(ARGV[0].sub(".json", "_tz.json"), JSON.generate({ dead_entry: dead, live_entry: live }))
puts [User.where(id: ids).pluck(:id, :time_zone), root.reload.default_time_zone, course.reload.time_zone, dead, live].inspect
