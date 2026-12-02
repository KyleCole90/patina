# frozen_string_literal: true
# Twin fixtures: unregistered read routes
# - GET /api/v1/users/:user_id/courses/:course_id/assignments (assignments_api#user_index)
# - GET /api/v1/courses/:course_id/assignments/:assignment_id/users/:user_id/group_members (assignments_api#student_group_members)
# - GET /courses/:course_id/assignments/:assignment_id/rubric_data (assignments#rubric_data)
require "json"
Account.site_admin(force_create: true)
root = Account.default(force_create: true)
tag = "w16at2_ur_#{Time.now.to_i}_#{rand(100_000)}"

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: n, short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  s1, s1p = mk.call("s1")
  s2, s2p = mk.call("s2")
  obs, obsp = mk.call("obs")
  outsider, outp = mk.call("outsider")

  course = root.courses.create!(name: "UnregReads", course_code: "UR", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(s1, enrollment_state: "active")
  course.enroll_student(s2, enrollment_state: "active")
  obs_enr = course.enroll_user(obs, "ObserverEnrollment", enrollment_state: "active")
  obs_enr.update!(associated_user_id: s1.id)

  gc = course.group_categories.create!(name: "Teams")
  grp = gc.groups.create!(name: "Team Alpha", context: course)
  grp.add_user(s1)
  grp.add_user(s2)

  a_pub = course.assignments.create!(title: "Pub Asg", points_possible: 10, workflow_state: "published")
  a_unpub = course.assignments.create!(title: "Unpub Asg", points_possible: 5, workflow_state: "unpublished")
  a_grp = course.assignments.create!(title: "Group Asg", points_possible: 20, workflow_state: "published", group_category: gc)

  rubric = Rubric.create!(
    context: course,
    title: "Essay Rubric",
    points_possible: 10,
    data: [{ id: "c1", description: "Clarity", long_description: "", points: 10, ratings: [{ id: "r1", description: "Good", long_description: "", points: 10 }] }]
  )
  ra = RubricAssociation.create!(rubric:, association_object: a_pub, context: course, purpose: "grading", use_for_grading: true)

  {
    "teacher_pid" => tp.id, "s1_pid" => s1p.id, "s2_pid" => s2p.id, "obs_pid" => obsp.id, "out_pid" => outp.id,
    "teacher_id" => teacher.id, "s1_id" => s1.id, "s2_id" => s2.id, "obs_id" => obs.id,
    "course_id" => course.id, "ag_id" => a_pub.assignment_group_id,
    "a_pub_id" => a_pub.id, "a_unpub_id" => a_unpub.id, "a_grp_id" => a_grp.id,
    "gc_id" => gc.id, "grp_id" => grp.id, "rubric_id" => rubric.id, "ra_id" => ra.id,
  }
end

r = twin(root, tag, "r")
u = twin(root, tag, "u")
puts "FIXTURES=" + JSON.generate("rails" => r, "rust" => u)
