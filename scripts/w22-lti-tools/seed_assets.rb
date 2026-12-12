root.enable_feature!(:lti_asset_processor)
root.enable_feature!(:lti_asset_processor_discussions)
tool = course.context_external_tools.create!(name: "Assets", url: "https://assets.example.org/", consumer_key: "key", shared_secret: "secret")
make_ap = lambda do |name|
  a = course.assignments.create!(title: name, submission_types: "online_text_entry", workflow_state: "published")
  s = a.submit_homework(s1, submission_type: "online_text_entry", body: "<p>Earlier #{name}</p>")
  s = a.submit_homework(s1, submission_type: "online_text_entry", body: "<p>Latest #{name}</p>")
  ap = Lti::AssetProcessor.create!(assignment: a, context_external_tool: tool, url: "https://assets.example.org/ap", title: "AP")
  [a, s, ap]
end
a, s, ap = make_ap.call("Essay")
g = course.groups.create!(name: "Asset group")
g.add_user(s1)
_, gs, group_ap = make_ap.call("Group")
gs.update_columns(group_id: g.id, real_submitter_id: nil)
_, rs, real_ap = make_ap.call("Own group")
rs.update_columns(group_id: g.id, real_submitter_id: s1.id)
_, us, upload_ap = make_ap.call("No file")
us.update_columns(submission_type: "online_upload", attachment_ids: "")
discussion = course.assignments.create!(title: "Discussion", submission_types: "discussion_topic", workflow_state: "published")
topic = discussion.discussion_topic
entry = topic.discussion_entries.create!(user: s1, message: "Test")
DiscussionEntryVersion.create!(discussion_entry: entry, root_account: root, user: s1, message: "newest", version: 4)
dap = Lti::AssetProcessor.create!(assignment: discussion, context_external_tool: tool, url: "https://assets.example.org/ap", title: "AP")
Lti::Asset.where(discussion_entry_version_id: entry.discussion_entry_versions.select(:id)).delete_all
Lti::Asset.where(submission_id: [s.id, gs.id, rs.id, us.id]).delete_all
puts JSON.generate(root: root.id, teacher_p: teacher_p.id, s1_p: s1_p.id, student: s1.id, anonymous: s.anonymous_id,
                   a: a.id, ap: ap.id, group: group_ap.id, real: real_ap.id, upload: upload_ap.id, disc: discussion.id, dap: dap.id)
