# frozen_string_literal: true

# Seeds canvas_test_<slot> for the wave 14 modules-migrations parity diff.
# Each case builds two identical courses: Rails gets "a", Rust gets "b".
require "json"

Account.ensure_dummy_root_account
Version.delete_all
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
root = Account.default

def make_user(name, unique_id, root)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id:, account: root, workflow_state: "active")
  [u, p.id]
end

teacher, teacher_pid = make_user("Prof W14", "prof_w14@example.com", root)
student, student_pid = make_user("Stud W14", "stud_w14@example.com", root)

def course_for(root, teacher, student, name)
  c = Course.create!(name:, account: root, root_account: root, workflow_state: "available")
  c.enroll_teacher(teacher, enrollment_state: "active")
  c.enroll_student(student, enrollment_state: "active")
  c
end

# batch_update with wiki page items (context_modules_api_spec "batch update")
batch = (0..1).map do |k|
  c = course_for(root, teacher, student, "Batch #{k}")
  mods = (1..4).map { |x| c.context_modules.create! name: "test module #{x}" }
  mods[2..3].each { |m| m.update_attribute(:workflow_state, "unpublished") }
  page = c.wiki_pages.create(title: "Wiki Page Title")
  page.unpublish!
  mods[3].add_item(id: page.id, type: "wiki_page")
  pub = c.wiki_pages.create!(title: "Published Page")
  mods[1].add_item(id: pub.id, type: "wiki_page")
  mods[1].add_item(type: "context_module_sub_header", title: "Hdr")
  front = c.wiki_pages.create!(title: "Front Page")
  c.wiki.set_front_page_url!(front.url)
  mods[1].add_item(id: front.id, type: "wiki_page")
  # the published page also sits in module 1, which the batch does not touch
  mods[0].add_item(id: pub.id, type: "wiki_page")
  { course: c.id, ids: [mods[1].id, mods[3].id] }
end

# gated contentless tags (context_module_items_api_spec "index including content details")
gated = (0..1).map do |k|
  c = course_for(root, teacher, student, "Gated #{k}")
  m1 = c.context_modules.create!(name: "Seq <1>", require_sequential_progress: true)
  a = c.assignments.create!(title: "Gate A", workflow_state: "published", submission_types: "online_text_entry", points_possible: 5)
  at = m1.add_item(id: a.id, type: "assignment")
  m1.add_item(type: "external_url", url: "http://example.com/x", title: "Ext").publish!
  m1.add_item(type: "context_module_sub_header", title: "Hdr").publish!
  m1.completion_requirements = { at.id => { type: "must_submit" } }
  m1.save!
  m2 = c.context_modules.create!(name: "Later", unlock_at: 3.days.from_now)
  m2.add_item(type: "external_url", url: "http://example.com/y", title: "Ext2").publish!
  m3 = c.context_modules.create!(name: "Prereq")
  m3.prerequisites = "module_#{m1.id}"
  m3.save!
  m3.add_item(type: "external_url", url: "http://example.com/z", title: "Ext3").publish!
  empty = c.context_modules.create!(name: "Empty \"<b>\"")
  hdr_only = c.context_modules.create!(name: "Headers")
  hdr_only.add_item(type: "context_module_sub_header", title: "Only").publish!
  { course: c.id, mods: [m1.id, m2.id, m3.id], empty: [empty.id, hdr_only.id] }
end

# module items API create with a discussion topic
disc = (0..1).map do |k|
  c = course_for(root, teacher, student, "Disc #{k}")
  pub = c.context_modules.create!(name: "Pub")
  unpub = c.context_modules.create!(name: "Unpub", workflow_state: "unpublished")
  t1 = c.discussion_topics.create!(title: "Topic One", message: "hi", user: teacher)
  t2 = c.discussion_topics.create!(title: "Topic Draft", message: "draft", user: teacher)
  t2.unpublish!
  t3 = c.discussion_topics.create!(title: "Topic Three", message: "x", user: teacher)
  { course: c.id, pub: pub.id, unpub: unpub.id, topics: [t1.id, t2.id, t3.id] }
end

# files API show for a file in a gated module (locked_examples "not yet complete")
gfile = (0..1).map do |k|
  c = course_for(root, teacher, student, "GFile #{k}")
  att = c.attachments.create!(uploaded_data: StringIO.new("hello"), filename: "g#{k}.txt", display_name: "g.txt")
  pre = c.context_modules.create!(name: "pre_module")
  ext = pre.add_item(type: "external_url", url: "http://example.com", title: "example")
  ext.publish!
  pre.completion_requirements = { ext.id => { type: "must_view" } }
  pre.save!
  locked = c.context_modules.create!(name: "locked_module", require_sequential_progress: true)
  tag = locked.add_item(id: att.id, type: "attachment")
  tag.publish! if tag.unpublished?
  locked.prerequisites = "module_#{pre.id}"
  locked.save!
  # an open copy: the same gating, but its prerequisite is already met
  att2 = c.attachments.create!(uploaded_data: StringIO.new("hi2"), filename: "o#{k}.txt", display_name: "o.txt")
  seq = c.context_modules.create!(name: "seq", require_sequential_progress: true)
  t2 = seq.add_item(id: att2.id, type: "attachment")
  t2.publish! if t2.unpublished?
  seq.completion_requirements = { t2.id => { type: "must_view" } }
  seq.save!
  { course: c.id, files: [att.id, att2.id] }
end

# legacy import page with migration_selection tools
Account.site_admin.disable_feature!(:instui_for_import_page)
imp = Course.create!(name: "Import Course", account: root, root_account: root, workflow_state: "available")
imp.enroll_teacher(teacher, enrollment_state: "active")
%w[zeta Alpha].each do |n|
  t = imp.context_external_tools.new(name: "#{n} import tool", consumer_key: "k", shared_secret: "s",
                                     url: "http://www.example.com/ims/lti")
  t.migration_selection = { url: "http://www.example.com/sel", text: "#{n} text", selection_width: 500, selection_height: 500 }
  t.save!
end
other = imp.context_external_tools.new(name: "other lti tool", consumer_key: "k", shared_secret: "s",
                                       url: "http://www.example.com/ims/lti")
other.resource_selection = { url: "http://www.example.com/sel", text: "res" }
other.save!
plain_imp = Course.create!(name: "Import Plain", account: root, root_account: root, workflow_state: "available")
plain_imp.enroll_teacher(teacher, enrollment_state: "active")

# module API content_details for wiki pages in gated modules
gpage = (0..1).map do |k|
  c = course_for(root, teacher, student, "GPage #{k}")
  m1 = c.context_modules.create!(name: "Seq pages", require_sequential_progress: true)
  p1 = c.wiki_pages.create!(title: "First Page")
  p2 = c.wiki_pages.create!(title: "Second Page")
  t1 = m1.add_item(id: p1.id, type: "wiki_page")
  m1.add_item(id: p2.id, type: "wiki_page")
  m1.completion_requirements = { t1.id => { type: "must_view" } }
  m1.save!
  m2 = c.context_modules.create!(name: "After")
  p3 = c.wiki_pages.create!(title: "Third Page")
  m2.add_item(id: p3.id, type: "wiki_page")
  m2.prerequisites = "module_#{m1.id}"
  m2.save!
  { course: c.id, mods: [m1.id, m2.id] }
end

# module_item_sequence with an active mastery path rule on the item
cyoe = (0..1).map do |k|
  c = course_for(root, teacher, student, "Cyoe #{k}")
  m = c.context_modules.create!(name: "cyoe")
  target = c.assignments.create!(title: "Path target", submission_types: "online_text_entry", points_possible: 20, workflow_state: "published")
  trigger = c.assignments.create!(title: "Trigger", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published")
  m.add_item(id: target.id, type: "assignment")
  m.add_item(id: trigger.id, type: "assignment")
  range = ConditionalRelease::ScoringRange.new(lower_bound: 0.0, upper_bound: 1.0, assignment_sets: [
    ConditionalRelease::AssignmentSet.new(assignment_set_associations: [
      ConditionalRelease::AssignmentSetAssociation.new(assignment_id: target.id)
    ])
  ])
  c.conditional_release_rules.create!(trigger_assignment_id: trigger.id, scoring_ranges: [range])
  c.conditional_release = true
  c.save!
  trigger.grade_student(student, score: 8, grader: teacher) if k.zero? || true
  { course: c.id, trigger: trigger.id }
end

puts({ teacher_pid:, student_pid:, batch:, gated:, disc:, gfile:, imp: [imp.id, plain_imp.id], gpage:, cyoe: }.to_json)
