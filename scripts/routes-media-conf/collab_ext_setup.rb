# frozen_string_literal: true
# Fixture for XHR + group Google Docs collaboration update (w16 routes-media-conf).
require "json"
tag = SecureRandom.hex(4)
PluginSetting.find_or_create_by!(name: "google_drive") { |ps| ps.settings = {} }
PluginSetting.where(name: "google_drive").update_all(settings: {}, disabled: false)
out = {}
%w[a b].each do |k|
  c = Course.create!(name: "RMC collab #{k}", account: Account.default)
  c.offer!
  t = User.create!(name: "RMC collab teacher #{k}")
  t.pseudonyms.create!(unique_id: "rmcct#{k}_#{tag}@example.com", account: Account.default)
  t.communication_channels.create!(path: "rmcct#{k}_#{tag}@example.com", path_type: "email").confirm!
  c.enroll_teacher(t, enrollment_state: "active")
  t.user_services.create!(service: "google_drive", token: "fake-access-token", secret: "fake-refresh-token", service_user_id: "rmc_#{k}_#{tag}")

  s = User.create!(name: "RMC collab student #{k}")
  s.pseudonyms.create!(unique_id: "rmccs#{k}_#{tag}@example.com", account: Account.default)
  c.enroll_student(s, enrollment_state: "active")

  g = c.groups.create!(name: "RMC group #{k}")
  g.add_user(t)
  g.add_user(s)

  mk = lambda do |ctx, title, doc_id, doc_url|
    collab = Collaboration.typed_collaboration_instance("Google Docs")
    collab.context = ctx
    collab.title = title
    collab.user = t
    collab.define_singleton_method(:generate_document) { nil }
    collab.save!
    collab.update_columns(document_id: doc_id, url: doc_url, data: "{}") if doc_id
    collab
  end

  cc_doc = mk.call(c, "Course Doc #{k}", "doc_c_#{k}", "https://docs.google.com/d/c_#{k}")
  gc_doc = mk.call(g, "Group Doc #{k}", "doc_g_#{k}", "https://docs.google.com/d/g_#{k}")
  gc_nodoc = mk.call(g, "Group NoDoc #{k}", nil, nil)

  out["course_#{k}"] = c.id
  out["group_#{k}"] = g.id
  out["teacher_#{k}"] = t.id; out["teacher_#{k}_p"] = t.pseudonyms.first.id
  out["student_#{k}"] = s.id; out["student_#{k}_p"] = s.pseudonyms.first.id
  out["cc_doc_#{k}"] = cc_doc.id
  out["gc_doc_#{k}"] = gc_doc.id
  out["gc_nodoc_#{k}"] = gc_nodoc.id
end
puts out.to_json
