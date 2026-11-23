# frozen_string_literal: true
# Seeds slot DB with courses, groups, users, wikis, pages, revisions, and an eportfolio
# for the `pages` HTTP parity gate. Outputs one JSON line to stdout.
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s

conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map do |t|
  "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})"
end
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear
LocalCache.reset
MultiCache.reset
Setting.reset_cache!
Account.clear_special_account_cache!(force: true)

Account.site_admin
root = Account.default
root.enable_feature!(:a11y_checker_ga1)
Account.site_admin.enable_feature!(:permanent_page_links)

def mk_user(root, name)
  u = User.create!(name: name, short_name: name)
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.gsub(/\s+/, '_')}@example.com")
  u.reload
  UserAccountAssociation.find_or_create_by!(user: u, account: root, depth: 0)
  token = u.access_tokens.create!(purpose: "http_diff").full_token
  { id: u.id, token: token, pseudonym: p.id, user: u }
end

teacher = mk_user(root, "Teacher One")
ta = mk_user(root, "TA One")
student = mk_user(root, "Student One")
outsider = mk_user(root, "Outsider One")

course = Course.create!(name: "Pages Course", account: root, root_account: root, workflow_state: "available")
course.enroll_teacher(teacher[:user], enrollment_state: "active")
course.enroll_ta(ta[:user], enrollment_state: "active")
course.enroll_student(student[:user], enrollment_state: "active")

# Course 2: no front page set
course_no_fp = Course.create!(name: "No Front Page Course", account: root, root_account: root, workflow_state: "available")
course_no_fp.enroll_teacher(teacher[:user], enrollment_state: "active")
course_no_fp.enroll_student(student[:user], enrollment_state: "active")

# Group in course
group = course.groups.create!(name: "Study Group", root_account: root, account: root)
group.add_user(student[:user])

# Pages in course
front = course.wiki_pages.create!(title: "Front Page", body: "Welcome home", workflow_state: "active", user: teacher[:user])
front.set_as_front_page!

hidden = course.wiki_pages.create!(title: "Hidden Page", body: "Secret body", workflow_state: "unpublished", user: teacher[:user])
student_edit = course.wiki_pages.create!(
  title: "Editable By Students",
  body: "Collaborative text",
  workflow_state: "active",
  editing_roles: "teachers,students",
  user: teacher[:user]
)

# Multi-revision page
rev_page = course.wiki_pages.create!(title: "Revision Page", body: "First draft", workflow_state: "active", user: teacher[:user])
rev_page.update!(body: "Second revision", user: ta[:user])
rev_page.update!(body: "Third revision", user: teacher[:user])

# A11y scan page (missing alt text + skipped heading)
a11y_page = course.wiki_pages.create!(
  title: "A11y Page",
  body: "<h3>Heading</h3><img src=\"https://example.com/pic.png\">",
  workflow_state: "active",
  user: teacher[:user]
)

# Deleted page
deleted_page = course.wiki_pages.create!(title: "Deleted Page", body: "Gone", workflow_state: "active", user: teacher[:user])
deleted_page.destroy!

# Group pages
gpage = group.wiki_pages.create!(title: "Group Page", body: "Group body", workflow_state: "active", user: student[:user])
gpage.update!(body: "Group body v2", user: student[:user])

# Eportfolio + entry + comment (for page_comments)
ep = Eportfolio.create!(user_id: student[:id], name: "Student Portfolio", public: true)
ep_cat = ep.ensure_defaults
ep_entry = ep_cat.eportfolio_entries.first
ep_entry.update!(allow_comments: true)
ep_comment = ep_entry.page_comments.create!(user_id: student[:id], message: "Existing comment")

def pub(u) = { id: u[:id], token: u[:token], pseudonym: u[:pseudonym] }

puts JSON.generate({
  root_id: root.id,
  teacher: pub(teacher),
  ta: pub(ta),
  student: pub(student),
  outsider: pub(outsider),
  course_id: course.id,
  course_no_fp_id: course_no_fp.id,
  group_id: group.id,
  front_url: front.url,
  front_id: front.id,
  hidden_url: hidden.url,
  hidden_id: hidden.id,
  student_edit_url: student_edit.url,
  rev_url: rev_page.url,
  a11y_url: a11y_page.url,
  deleted_url: deleted_page.url,
  group_page_url: gpage.url,
  ep_id: ep.id,
  ep_entry_id: ep_entry.id,
  ep_comment_id: ep_comment.id,
})
