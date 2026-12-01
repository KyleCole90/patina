# frozen_string_literal: true
# Setup for Batch 2 unregistered Collaborations routes Gate 1 parity (slot 4).
require "json"

account = Account.default
PluginSetting.find_or_create_by!(name: "google_drive") { |ps| ps.settings = {} }
PluginSetting.where(name: "google_drive").update_all(settings: {}, disabled: false)
# Also enable new_collaborations so lti_collaborations tab is enabled
account.enable_feature!(:new_collaborations)

def make_user(name, prefix)
  u = User.create!(name: name)
  p = u.pseudonyms.create!(
    unique_id: "#{prefix}_#{SecureRandom.hex(4)}@example.com",
    password: "password123", password_confirmation: "password123",
    account: Account.default
  )
  [u, p]
end

out = {}
%w[a b].each do |side|
  c = Course.create!(name: "RMC CollabRoutes #{side}", course_code: "RMCCR-#{side}", account: account, workflow_state: "available")
  t, tp = make_user("RMC CR teacher #{side}", "rmccrt#{side}")
  st, stp = make_user("RMC CR student #{side}", "rmccrs#{side}")
  out_u, out_p = make_user("RMC CR outsider #{side}", "rmccro#{side}")
  c.enroll_teacher(t, enrollment_state: "active")
  t.user_services.create!(service: "google_drive", token: "fake-access-token", secret: "fake-refresh-token", service_user_id: "rmccr_#{side}_#{SecureRandom.hex(4)}")
  c.enroll_student(st, enrollment_state: "active")
  g = c.groups.create!(name: "RMC CR group #{side}", account: account)
  g.add_user(t)
  g.add_user(st)

  # Collaborations to update and delete (for both course and group)
  make_collab = lambda do |ctx, title, doc_id|
    col = Collaboration.typed_collaboration_instance("Google Docs")
    col.context = ctx
    col.user = t
    col.title = title
    col.define_singleton_method(:generate_document) { nil }
    col.save!
    col.update_columns(document_id: doc_id, data: "{}")
    col
  end
  cc_upd = make_collab.call(c, "CR Course Upd #{side}", "doc_cu_#{side}")
  cc_del = make_collab.call(c, "CR Course Del #{side}", "doc_cd_#{side}")
  gc_upd = make_collab.call(g, "CR Group Upd #{side}", "doc_gu_#{side}")
  gc_del = make_collab.call(g, "CR Group Del #{side}", "doc_gd_#{side}")

  out["course_#{side}"] = c.id
  out["group_#{side}"] = g.id
  out["teacher_#{side}"] = t.id
  out["teacher_#{side}_p"] = tp.id
  out["student_#{side}"] = st.id
  out["student_#{side}_p"] = stp.id
  out["outsider_#{side}"] = out_u.id
  out["outsider_#{side}_p"] = out_p.id
  out["cc_upd_#{side}"] = cc_upd.id
  out["cc_del_#{side}"] = cc_del.id
  out["gc_upd_#{side}"] = gc_upd.id
  out["gc_del_#{side}"] = gc_del.id
end

puts JSON.generate(out)
