# frozen_string_literal: true
# Setup for Batch 3 unregistered MediaObjects routes Gate 1 parity (slot 4).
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
  c = Course.create!(name: "RMC MediaObj #{side}", course_code: "RMCMO-#{side}", account: account, workflow_state: "available")
  t, tp = make_user("RMC MO teacher #{side}", "rmcmot#{side}")
  st, stp = make_user("RMC MO student #{side}", "rmcmos#{side}")
  out_u, out_p = make_user("RMC MO outsider #{side}", "rmcmoo#{side}")
  c.enroll_teacher(t, enrollment_state: "active")
  c.enroll_student(st, enrollment_state: "active")
  g = c.groups.create!(name: "RMC MO group #{side}", account: account)
  g.add_user(t)
  g.add_user(st)

  # Ensure root folders exist
  Folder.root_folders(c)
  Folder.root_folders(g)
  Folder.root_folders(t)

  # MediaObjects for user, course, group (create via Attachment + MediaObject)
  u_mo = MediaObject.create!(
    media_id: "m-rmc-u-#{side}-#{SecureRandom.hex(4)}",
    media_type: "video", title: "User Video #{side}", user: t, context: t, root_account: account
  )
  c_mo = MediaObject.create!(
    media_id: "m-rmc-c-#{side}-#{SecureRandom.hex(4)}",
    media_type: "video", title: "Course Video #{side}", user: t, context: c, root_account: account
  )
  g_mo = MediaObject.create!(
    media_id: "m-rmc-g-#{side}-#{SecureRandom.hex(4)}",
    media_type: "audio", title: "Group Audio #{side}", user: t, context: g, root_account: account
  )

  # Make attachments visible/unlocked for course/group
  [u_mo, c_mo, g_mo].each do |mo|
    mo.attachment&.update!(workflow_state: "active", file_state: "available")
  end

  out["course_#{side}"] = c.id
  out["group_#{side}"] = g.id
  out["teacher_#{side}"] = t.id
  out["teacher_#{side}_p"] = tp.id
  out["student_#{side}"] = st.id
  out["student_#{side}_p"] = stp.id
  out["outsider_#{side}"] = out_u.id
  out["outsider_#{side}_p"] = out_p.id
  out["u_mid_#{side}"] = u_mo.media_id
  out["u_att_#{side}"] = u_mo.attachment_id
  out["c_mid_#{side}"] = c_mo.media_id
  out["c_att_#{side}"] = c_mo.attachment_id
  out["g_mid_#{side}"] = g_mo.media_id
  out["g_att_#{side}"] = g_mo.attachment_id
  out["new_mid1_#{side}"] = "m-rmc-new1-#{side}-#{SecureRandom.hex(4)}"
  out["new_mid2_#{side}"] = "m-rmc-new2-#{side}-#{SecureRandom.hex(4)}"
  out["new_mid3_#{side}"] = "m-rmc-new3-#{side}-#{SecureRandom.hex(4)}"
end

puts JSON.generate(out)
