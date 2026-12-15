# frozen_string_literal: true

require "stringio"
output = StringIO.new
original = $stdout
begin
  $stdout = output
  load "/usr/src/app/rust/scripts/w25-calendar-groups/seed.rb"
ensure
  $stdout = original
end
s = JSON.parse(output.string.lines.grep(/\A\{/).last)
course = Course.find(s["c1"])
root = Account.find(s["root"])
root.settings[:allow_assign_to_differentiation_tags] = { value: true }
root.save!
course.account.reload
category = course.group_categories.create!(name: "Levels", non_collaborative: true)
tag = category.groups.create!(context: course, name: "Level A", non_collaborative: true)
tag.add_user(User.find(s["s1"]), "accepted")
assignment = course.assignments.create!(title: "Level work", workflow_state: "published", only_visible_to_overrides: true)
assignment.assignment_overrides.create!(set: tag, due_at: Time.utc(2026, 12, 22), due_at_overridden: true)
course.wiki_pages.create!(title: "Level page", body: "Text").assignment_overrides.create!(set: tag)
WebConference.find(s["g1_conf"]).update_columns(title: 'A\B *[x]* & <z> \\', start_at: Time.utc(2026, 12, 9, 11), started_at: Time.utc(2026, 12, 9, 11))
Group.find(s["g1"]).wiki
s.merge!(tag: tag.id, category: category.id)
if ENV["W25CG_SET"] == "drive"
  PluginSetting.create!(name: "google_drive", settings: { client_id: "fake-client", client_secret: "fake-secret" })
  [User.find(s["teacher"]), User.find(s["s1"])].each do |user|
    UserService.register(service: "google_drive", token: "drive-refresh", secret: "drive-access", user:,
                         service_domain: "drive.google.com", service_user_id: "id-#{user.id}", service_user_name: "drive#{user.id}@example.com")
  end
  %w[doc nodoc].each do |key|
    collab = Collaboration.typed_collaboration_instance("Google Docs")
    collab.context = course
    collab.title = key
    collab.user = User.find(s["teacher"])
    collab.define_singleton_method(:generate_document) { nil }
    collab.save!
    collab.update_columns(document_id: "document:doc1", url: "https://docs.google.com/document/d/doc1/edit", data: "{}") if key == "doc"
    s[key] = collab.id
  end
  external = ExternalToolCollaboration.create!(context: course, user: User.find(s["teacher"]), title: "External", url: "http://tool.example.com/launch", data: { "title" => "External" })
  User.find(s["s1"]).update_column(:lti_context_id, "learner")
  Group.find(s["g1"]).update_column(:lti_context_id, "team")
  s.merge!(external: external.id, lti_user: User.find(s["s1"]).lti_context_id, lti_group: Group.find(s["g1"]).lti_context_id)
end
if ENV["W25CG_SET"] == "calendar"
  CalendarEvent.find(s["single"]).update_columns(description: "<table><tr><td>One</td><td>Two</td></tr></table>")
  deleted = course.assignments.create!(title: "Deleted", workflow_state: "deleted")
  parent = course.assignments.create!(title: "Parent", workflow_state: "published")
  sub = parent.sub_assignments.create!(context: course, title: "Sub", sub_assignment_tag: "reply_to_topic", workflow_state: "published")
  parent.update_column(:has_sub_assignments, true)
  s.merge!(deleted: deleted.id, parent: parent.id, sub: sub.id)
  conf = WebConference.find(s["c2_conf"])
  WebConference.where(id: conf.id).update_all(context_type: "Account", context_id: root.id)
  CalendarEvent.find(s["g1_ev"]).update_column(:web_conference_id, conf.id)
end
if ENV["W25CG_SET"] == "locale"
  user = User.find(s["s1"])
  user.update_column(:locale, "es")
  topic = Group.find(s["g1"]).discussion_topics.create!(title: "Group stream", message: "Group news", user:, workflow_state: "active")
  StreamItem.generate_all(topic, [user.id])
end
puts s.to_json
