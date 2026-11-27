# frozen_string_literal: true
# Blueprint fixtures for assignments#show/#edit MASTER_COURSE_DATA and
# date_details blueprint_date_locks: a master, a synced child, a plain course.
require "json"

account = Account.default
def user_with_login(account, name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(account:, unique_id: "bpp_#{u.id}_#{rand(100_000)}@example.com",
                           password: "password123", password_confirmation: "password123")
  [u, p]
end

master = account.courses.create!(name: "BPP Master", workflow_state: "available")
child = account.courses.create!(name: "BPP Child", workflow_state: "available")
plain = account.courses.create!(name: "BPP Plain", workflow_state: "available")
teacher, tp = user_with_login(account, "BPP Teacher")
student, sp = user_with_login(account, "BPP Student")
_outsider, op = user_with_login(account, "BPP Outsider")
[master, child, plain].each { |c| c.enroll_teacher(teacher, enrollment_state: "active") }
child.enroll_student(student, enrollment_state: "active")

template = MasterCourses::MasterTemplate.set_as_master_course(master)
template.add_child_course!(child)
template.update!(use_default_restrictions_by_type: true,
                 default_restrictions_by_type: { "Assignment" => { content: true, due_dates: true } })

a_lock = master.assignments.create!(title: "Locked", points_possible: 5, workflow_state: "published")
a_free = master.assignments.create!(title: "Free", points_possible: 5, workflow_state: "published")
a_dates = master.assignments.create!(title: "Dates", points_possible: 5, workflow_state: "published")
a_untagged = master.assignments.create!(title: "Untagged", points_possible: 5, workflow_state: "published")
template.content_tag_for(a_lock).update!(restrictions: { content: true, points: true })
template.content_tag_for(a_free)
template.content_tag_for(a_dates).update!(restrictions: { due_dates: true, availability_dates: true })

ids = { master: master.id, child: child.id, plain: plain.id,
        teacher: tp.id, student: sp.id, outsider: op.id,
        m_lock: a_lock.id, m_free: a_free.id, m_dates: a_dates.id, m_untagged: a_untagged.id }
[[a_lock, :c_lock], [a_free, :c_free], [a_dates, :c_dates]].each do |a, key|
  ids[key] = child.assignments.create!(title: a.title, points_possible: 5, workflow_state: "published",
                                       migration_id: template.migration_id_for(a)).id
end
ids[:c_own] = child.assignments.create!(title: "Child Own", points_possible: 1, workflow_state: "published").id
ids[:c_orphan] = child.assignments.create!(title: "Orphan", points_possible: 1, workflow_state: "published",
                                           migration_id: "mastercourse_0_1_nope").id
ids[:p_own] = plain.assignments.create!(title: "Plain", points_possible: 1, workflow_state: "published").id
# a child course with Mastery Paths on a locked assignment (conditional_release_spec)
cr_child = account.courses.create!(name: "BPP CR Child", workflow_state: "available", conditional_release: true)
cr_child.enroll_teacher(teacher, enrollment_state: "active")
template.add_child_course!(cr_child)
cr_trigger = cr_child.assignments.create!(title: "Locked", points_possible: 100, submission_types: "online_text_entry",
                                          migration_id: template.migration_id_for(a_lock))
cr_mp = cr_child.assignments.create!(title: "MP", points_possible: 10, migration_id: template.migration_id_for(a_free))
cr_child.conditional_release_rules.create!(
  trigger_assignment: cr_trigger,
  scoring_ranges: [ConditionalRelease::ScoringRange.new(lower_bound: 0.7, upper_bound: 1.0, assignment_sets: [
    ConditionalRelease::AssignmentSet.new(assignment_set_associations: [ConditionalRelease::AssignmentSetAssociation.new(assignment_id: cr_mp.id)])
  ])]
)
ids[:cr_child] = cr_child.id
ids[:cr_trigger] = cr_trigger.id
puts "BPP_FIXTURES=" + JSON.generate(ids)
