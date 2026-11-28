# frozen_string_literal: true
# Gate 1 fixture for the modules tail: mastery paths, usage rights, locked quiz/topic
# content_details, API tool items, invalid completion requirement, public horizon, DA show.
require "json"
def mk(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name}_#{SecureRandom.hex(3)}@x.com", account: Account.default)
  [u, p]
end
teacher, teacher_p = mk("tteacher")
student, student_p = mk("tstudent")
other, other_p = mk("tother")

c = Course.create!(name: "Tail", account: Account.default)
c.offer!
c.enroll_teacher(teacher, enrollment_state: "active")
c.enroll_student(student, enrollment_state: "active")
c.enroll_student(other, enrollment_state: "active")

# 1. mastery paths (rule triggered by a graded quiz), in its own CR course
crc = Course.create!(name: "CR", account: Account.default)
crc.offer!
crc.enroll_teacher(teacher, enrollment_state: "active")
crc.enroll_student(student, enrollment_state: "active")
crc.enroll_student(other, enrollment_state: "active")
quiz = crc.quizzes.create!(title: "trigger quiz", quiz_type: "assignment", points_possible: 10)
quiz.publish!
follow = crc.assignments.create!(title: "follow up", submission_types: "online_text_entry", points_possible: 5)
follow.publish! if follow.unpublished?
mp = crc.context_modules.create!(name: "Mastery")
mp.add_item(id: quiz.id, type: "quiz")
mp.add_item(id: follow.id, type: "assignment")
range = ConditionalRelease::ScoringRange.new(lower_bound: 0.0, upper_bound: 1.0, assignment_sets: [
  ConditionalRelease::AssignmentSet.new(assignment_set_associations: [
    ConditionalRelease::AssignmentSetAssociation.new(assignment_id: follow.id)
  ])
])
crc.conditional_release_rules.create!(trigger_assignment_id: quiz.assignment_id, scoring_ranges: [range])
crc.conditional_release = true
crc.save!
quiz.assignment.grade_student(student, grade: 8, grader: teacher)

# 2. usage rights
ur = c.usage_rights.create!(use_justification: "creative_commons", legal_copyright: "(C) me", license: "cc_by")
att = Attachment.create!(context: c, filename: "u.txt", display_name: "u.txt", uploaded_data: StringIO.new("x"))
att.usage_rights = ur
att.save!
fm = c.context_modules.create!(name: "Files")
fm.add_item(id: att.id, type: "attachment")

# 3. sequentially locked quiz and ungraded topic
sq = c.context_modules.create!(name: "Seq")
a1 = c.assignments.create!(title: "first", submission_types: "online_text_entry")
a1.publish! if a1.unpublished?
t1 = sq.add_item(id: a1.id, type: "assignment")
q2 = c.quizzes.create!(title: "second quiz")
q2.publish!
t2 = sq.add_item(id: q2.id, type: "quiz")
topic = c.discussion_topics.create!(title: "third topic", message: "x")
t3 = sq.add_item(id: topic.id, type: "discussion_topic")
sq.completion_requirements = { t1.id => { type: "must_submit" }, t2.id => { type: "must_submit" } }
sq.require_sequential_progress = true
sq.save!

# 4/5. API tool items and invalid completion requirement (twin modules: Rails A, Rust B)
tool = c.context_external_tools.create!(name: "Tool", consumer_key: "k", shared_secret: "s",
                                        url: "http://tool.example.com/launch", privacy_level: "public")
ma = c.context_modules.create!(name: "API A")
mb = c.context_modules.create!(name: "API B")
asg = c.assignments.create!(title: "for invalid req", submission_types: "online_text_entry")
ua = ma.add_item(type: "context_external_tool", id: tool.id, url: "http://tool.example.com/launch", title: "T")
ub = mb.add_item(type: "context_external_tool", id: tool.id, url: "http://tool.example.com/launch", title: "T")

# 6. public horizon course
Account.default.enable_feature!(:horizon_course_setting)
h = Course.create!(name: "Horizon", account: Account.default, is_public: true, horizon_course: true)
h.offer!
hm = h.context_modules.create!(name: "H mod")
hp = h.wiki_pages.create!(title: "hp", body: "x")
hp_tag = hm.add_item(id: hp.id, type: "wiki_page")
hp_tag.publish! if hp_tag.unpublished?
hm.publish! if hm.unpublished?
h.enroll_student(student, enrollment_state: "active")
hm.completion_requirements = { hp_tag.id => { type: "must_view" } }
hm.save!

# 7. DA: an assignment only visible to an override for "other"
dm = c.context_modules.create!(name: "DA")
da = c.assignments.create!(title: "only other", submission_types: "online_text_entry", only_visible_to_overrides: true)
da.publish! if da.unpublished?
o = da.assignment_overrides.create!(set_type: "ADHOC")
o.assignment_override_students.create!(user: other)
da_tag = dm.add_item(id: da.id, type: "assignment")
da_tag.publish! if da_tag.unpublished?

puts({ crc: crc.id, course: c.id, mp: mp.id, fm: fm.id, sq: sq.id, ma: ma.id, mb: mb.id, ua: ua.id, ub: ub.id,
       tool: tool.id, asg: asg.id, h: h.id, hm: hm.id, hp_tag: hp_tag.id, dm: dm.id, da_tag: da_tag.id,
       teacher_p: teacher_p.id, student_p: student_p.id, other_p: other_p.id }.to_json)
