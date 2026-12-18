require "/gate/case_helper"
# MediaObject#request_captions -> VideoCaptionService chain against the Kaltura fake: 0_ready walks
# poll -> request -> check -> media track; 0_pending stops at a queued
# caption (check reschedules); 0_busy reschedules the poll; audio fails
# initial validation. Also update_title_on_kaltura and
# updated_viewed_at_and_retrieve_details.
gate_case do
  PluginSetting.where(name: "kaltura").delete_all
  PluginSetting.create!(name: "kaltura", settings: {
    "partner_id" => "100", "subpartner_id" => "10000", "secret_key" => "adminsecret",
    "user_secret_key" => "usersecret", "domain" => "198.18.246.10:9007",
    "resource_domain" => "198.18.246.10:9007", "rtmp_domain" => "198.18.246.10",
    "protocol" => "http", "kcw_ui_conf" => "1", "player_ui_conf" => "1", "upload_ui_conf" => "1"
  })
  course = Course.find(W[:course]); teacher = User.find(W[:teacher])
  %w[0_ready 0_pending 0_busy].each do |mid|
    MediaObject.insert({media_id: mid, context_type: "Course", context_id: course.id, user_id: teacher.id,
                        media_type: "video", title: mid, root_account_id: course.root_account_id,
                        workflow_state: "active", created_at: Time.now, updated_at: Time.now})
  end
  MediaObject.insert({media_id: "0_audio", context_type: "Course", context_id: course.id, user_id: teacher.id,
                      media_type: "audio", title: "audio", root_account_id: course.root_account_id,
                      workflow_state: "active", created_at: Time.now, updated_at: Time.now})
  MediaObject.where(media_id: %w[0_ready 0_pending 0_busy 0_audio]).order(:id).each do |mo|
    mo.delay.request_captions(attempt: 1)
  end
  busy = MediaObject.where(media_id: "0_busy").take
  MediaObject.where(id: busy).update_all(user_entered_title: "Renamed")
  busy.reload.delay.update_title_on_kaltura
  MediaObject.where(media_id: "0_audio").take.delay.updated_viewed_at_and_retrieve_details(Time.now)
end
