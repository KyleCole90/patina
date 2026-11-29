# frozen_string_literal: true
# Twin courses for assignment_groups include[]=all_dates: an observer of two students
# (section and ADHOC overrides, an only-visible-to-overrides assignment) and a
# checkpointed discussion (sub_assignments' dates).
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
def mk(name, key, tag)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "agd_#{key}_#{tag}@example.com", account: Account.default)
  u
end
teacher = mk("AGD Teacher", "t", tag)
observer = mk("AGD Observer", "o", tag)
lone_obs = mk("AGD Lone Observer", "lo", tag)
s1 = mk("AGD Student One", "s1", tag)
s2 = mk("AGD Student Two", "s2", tag)
s3 = mk("AGD Student Three", "s3", tag)
t0 = 2.days.from_now.change(min: 0, sec: 0)
Account.default.enable_feature!(:discussion_checkpoints)
out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "AGD", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  sec = course.course_sections.create!(name: "Sec A")
  course.enroll_student(s1, section: sec, enrollment_state: "active")
  course.enroll_student(s2, enrollment_state: "active")
  course.enroll_student(s3, enrollment_state: "active")
  [s1, s2].each do |s|
    course.enroll_user(observer, "ObserverEnrollment", associated_user_id: s.id, enrollment_state: "active", section: s == s1 ? sec : course.default_section)
  end
  course.enroll_user(lone_obs, "ObserverEnrollment", enrollment_state: "active")
  a1 = course.assignments.create!(title: "AGD Section", points_possible: 5, due_at: t0, workflow_state: "published")
  o1 = a1.assignment_overrides.create!(set: sec, due_at: t0 + 1.day, due_at_overridden: true)
  a2 = course.assignments.create!(title: "AGD Adhoc", points_possible: 5, due_at: t0, only_visible_to_overrides: true, workflow_state: "published")
  o2 = a2.assignment_overrides.create!(due_at: t0 + 2.days, due_at_overridden: true)
  o2.assignment_override_students.create!(user: s2)
  a3 = course.assignments.create!(title: "AGD Plain", points_possible: 5, due_at: t0 + 3.days, workflow_state: "published")
  cp = Account.default.courses.create!(name: "AGD CP", workflow_state: "available")
  cp.enroll_teacher(teacher, enrollment_state: "active")
  cpsec = cp.course_sections.create!(name: "Sec A")
  cp.enroll_student(s3, section: cpsec, enrollment_state: "active")
  topic = cp.discussion_topics.create!(title: "AGD Checkpointed", user: teacher)
  parent = cp.assignments.build(submission_types: "discussion_topic", title: topic.title)
  parent.saved_by = :discussion_topic
  topic.assignment = parent
  topic.save!
  Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: topic, checkpoint_label: CheckpointLabels::REPLY_TO_TOPIC,
                                                      dates: [{ type: "everyone", due_at: t0 + 4.days }], points_possible: 3)
  Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: topic, checkpoint_label: CheckpointLabels::REPLY_TO_ENTRY,
                                                      dates: [{ type: "override", set_type: "CourseSection", set_id: cpsec.id, due_at: t0 + 5.days },
                                                              { type: "everyone", due_at: t0 + 6.days }], points_possible: 2, replies_required: 1)
  parent = topic.reload.assignment
  parent.reload
  subs = parent.sub_assignments.order(:id).to_a
  ids = { course: course.id, sec: sec.id, dsec: course.default_section.id, group: a1.assignment_group_id, a1: a1.id, a2: a2.id, a3: a3.id, o1: o1.id, o2: o2.id,
          cp: cp.id, cpsec: cpsec.id, cpdsec: cp.default_section.id, cpgroup: parent.assignment_group_id, s3: s3.pseudonym.id, topic: topic.id, parent: parent.id, teacher: teacher.pseudonym.id, observer: observer.pseudonym.id, lone: lone_obs.pseudonym.id,
          s1: s1.pseudonym.id, s2: s2.pseudonym.id }
  subs.each_with_index { |sa, i| ids[:"sub#{i}"] = sa.id }
  parent.reload.sub_assignment_overrides.each_with_index { |o, i| ids[:"subov#{i}"] = o.id }
  parent.assignment_overrides.each_with_index { |o, i| ids[:"pov#{i}"] = o.id }
  out[side] = ids
end
puts "FIXTURES=" + JSON.generate(out)
