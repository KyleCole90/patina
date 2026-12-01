# frozen_string_literal: true
# Setup for Batch 3 unregistered MediaTracks routes Gate 1 parity (slot 4).
require "json"

account = Account.default
PluginSetting.where(name: "kaltura").delete_all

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
  c = Course.create!(name: "RMC MediaTrk #{side}", course_code: "RMCMT-#{side}", account: account, workflow_state: "available")
  t, tp = make_user("RMC MT teacher #{side}", "rmcmtt#{side}")
  st, stp = make_user("RMC MT student #{side}", "rmcmts#{side}")
  out_u, out_p = make_user("RMC MT outsider #{side}", "rmcmto#{side}")
  c.enroll_teacher(t, enrollment_state: "active")
  c.enroll_student(st, enrollment_state: "active")
  Folder.root_folders(c)

  mo = MediaObject.create!(
    media_id: "m-rmc-trk-#{side}-#{SecureRandom.hex(4)}",
    media_type: "video", title: "Track Video #{side}", user: t, context: c, root_account: account
  )
  mo.attachment&.update!(workflow_state: "active", file_state: "available")

  tr_en = mo.media_tracks.create!(
    user: t, attachment: mo.attachment, locale: "en", kind: "subtitles",
    content: "1\n00:00:00,000 --> 00:00:01,500\nHello world\n"
  )
  tr_del = mo.media_tracks.create!(
    user: t, attachment: mo.attachment, locale: "de", kind: "captions",
    content: "WEBVTT\n\n00:00:00.000 --> 00:00:01.000\nHallo\n"
  )

  out["course_#{side}"] = c.id
  out["teacher_#{side}"] = t.id
  out["teacher_#{side}_p"] = tp.id
  out["student_#{side}"] = st.id
  out["student_#{side}_p"] = stp.id
  out["outsider_#{side}"] = out_u.id
  out["outsider_#{side}_p"] = out_p.id
  out["mo_id_#{side}"] = mo.id
  out["mid_#{side}"] = mo.media_id
  out["att_#{side}"] = mo.attachment_id
  out["tr_en_#{side}"] = tr_en.id
  out["tr_del_#{side}"] = tr_del.id
end

puts JSON.generate(out)
