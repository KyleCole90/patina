# frozen_string_literal: true
# Fixture for collaborations#update on a Google Docs collaboration with no document
# (w16 media-tail): twins a (Rails) and b (Rust). The author has a google_drive
# UserService, as collaborations_teacher_spec's setup_google_drive (without its stubs).
require "json"
tag = SecureRandom.hex(4)
PluginSetting.find_or_create_by!(name: "google_drive") { |ps| ps.settings = {} }
out = {}
%w[a b].each do |k|
  c = Course.create!(name: "MT16 collab #{k}", account: Account.default)
  c.offer!
  t = User.create!(name: "MT16 collab teacher #{k}")
  t.pseudonyms.create!(unique_id: "mt16c#{k}_#{tag}@example.com", account: Account.default)
  c.enroll_teacher(t, enrollment_state: "active")
  s = User.create!(name: "MT16 collab student #{k}")
  s.pseudonyms.create!(unique_id: "mt16cs#{k}_#{tag}@example.com", account: Account.default)
  c.enroll_student(s, enrollment_state: "active")
  UserService.register(service: "google_drive", token: "token", secret: "secret", user: t,
                       service_domain: "drive.google.com", service_user_id: "service_user_id", service_user_name: "service_user_name")
  # `generate_document` (after_commit on create) would call Google: the spec stubs it
  # in-process to set a document, so the rows are made as its stub leaves them
  mk = lambda do |title, doc|
    collab = Collaboration.typed_collaboration_instance("Google Docs")
    collab.context = c
    collab.title = title
    collab.user = t
    collab.define_singleton_method(:generate_document) { nil }
    collab.save!
    collab.update_columns(document_id: "1", url: "http://localhost/googleDoc", data: "{}") if doc
    collab
  end
  collab = mk.call("changeable collab", true)
  nodoc = mk.call("no document yet", false)
  out["nodoc_#{k}"] = nodoc.id
  out["teacher_#{k}_p"] = t.pseudonyms.first.id
  out["student_#{k}_p"] = s.pseudonyms.first.id
  out["teacher_#{k}"] = t.id
  out["student_#{k}"] = s.id
  out["course_#{k}"] = c.id
  out["collab_#{k}"] = collab.id
end
puts out.to_json
