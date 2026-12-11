# w22 groups extra seed on top of groups-a/seed_conf.rb + w20-groups + w21-groups seeds.
# 1. Account group category with an unassigned account user (unassigned_members raise)
acct_cat = root.group_categories.create!(name: "Acct Cat")
acct_cat_g = root.groups.create!(name: "Acct Cat G", group_category: acct_cat)

# 2. Section-restricted TA in the course, and a second section with a student
sec2 = course.course_sections.create!(name: "Section Two")
ta, ta_p = make_user(root, "Sec Ta")
ta_e = course.enroll_ta(ta, section: sec2, enrollment_state: "active", limit_privileges_to_course_section: true)
s4, s4_p = make_user(root, "Student Four")
course.enroll_student(s4, section: sec2, enrollment_state: "active")

# 3. A category with auto_leader and a graded group assignment; an invited membership
lead_cat = course.group_categories.create!(name: "Leaders", auto_leader: "first")
lead_g = course.groups.create!(name: "Lead G", group_category: lead_cat)
lead_asg = course.assignments.create!(title: "Group Work", group_category: lead_cat, workflow_state: "published", due_at: Time.utc(2026, 6, 1))
inv = lead_g.group_memberships.create!(user: s2, workflow_state: "invited")
inv.update_columns(workflow_state: "invited")

# 4. Differentiation tag with an assignment override and a wiki page override
root.settings[:allow_assign_to_differentiation_tags] = { value: true }
root.save!
course.account.reload
tag_cat = course.group_categories.create!(name: "Tags", non_collaborative: true)
tag = course.groups.create!(name: "Tag A", group_category: tag_cat, non_collaborative: true)
tag.add_user(s1, "accepted")
tag_asg = course.assignments.create!(title: "Tagged Work", workflow_state: "published", only_visible_to_overrides: true)
tag_ov = tag_asg.assignment_overrides.create!(set: tag, due_at: Time.utc(2026, 7, 1), due_at_overridden: true)
tag_page = course.wiki_pages.create!(title: "Tagged Page", body: "x")
tag_page.assignment_overrides.create!(set: tag)
tag_page.update_columns(updated_at: Time.zone.parse("2026-05-01 00:00:00"))

# 5. Restricted self-signup category with a group whose member is in section one
rcat = course.group_categories.create!(name: "Restricted", self_signup: "restricted")
rgrp = course.groups.create!(name: "R G", group_category: rcat)
rgrp.add_user(s1, "accepted")

# 6. Groups index: a concluded-by-override course and a unicode-named group
term = root.enrollment_terms.create!(name: "Fall", end_at: Time.utc(2030, 1, 1))
term.enrollment_dates_overrides.create!(enrollment_type: "StudentEnrollment", end_at: Time.utc(2020, 1, 1), context: root)
course_old = root.courses.create!(name: "Old Course", workflow_state: "available", enrollment_term: term)
course_old.enroll_student(s1, enrollment_state: "active")
old_g = course_old.groups.create!(name: "Ölder Team")
old_g.add_user(s1, "accepted")
uni_g = course.groups.create!(name: "Éclair Team", group_category: course.group_categories.create!(name: "Uni"))
uni_g.add_user(s1, "accepted")

# 8. Group and course stream items (activity_stream filters are user-only)
uni_g.announcements.create!(title: "Group News", message: "hi", user: teacher)
course.discussion_topics.create!(title: "Course Talk", message: "hi", user: teacher)

# 9. groups#update/create with members, invitees and SIS stickiness
lead_g2 = course.groups.create!(name: "Lead G2", group_category: lead_cat)
lead_g2.add_user(s1, "accepted")
sis_g = course.groups.create!(name: "SIS G")
sis_g.update_columns(sis_source_id: "SG1", stuck_sis_fields: nil)
sis_g2 = course.groups.create!(name: "SIS G2")
sis_g2.update_columns(sis_source_id: "SG2", stuck_sis_fields: "name")
plain_cat = course.group_categories.create!(name: "Plain")
course.group_categories.create!(name: "SIS Cat", sis_source_id: "GC1")

# 7. browser_locale unset for the teacher (accessibility checker set_locale save)
teacher.update_columns(browser_locale: nil)

# 10. `unverified` set: require_confirmed_email with s2's email unconfirmed
if ENV["W22_SET"] == "unverified"
  root.settings[:require_confirmed_email] = true
  root.save!
  s2.communication_channels.update_all(workflow_state: "unconfirmed")
end

puts($seed.merge(
  acct_cat: acct_cat.id,
  sec2: sec2.id, ta_p: ta_p.id, ta_id: ta.id, s4_p: s4_p.id, s4_id: s4.id,
  lead_g: lead_g.id, inv_uuid: inv.uuid,
  tag: tag.id, tag_cat: tag_cat.id,
  rgrp: rgrp.id, rcat: rcat.id,
  course_old: course_old.id, uni_g: uni_g.id, old_g: old_g.id,
  lead_g2: lead_g2.id, lead_cat: lead_cat.id, sis_g: sis_g.id, sis_g2: sis_g2.id, plain_cat: plain_cat.id,
).to_json)
