# Append to grading-lti/setup_originality_attempt.rb.
Lti::V1p1::Asset.opaque_identifier_for(course)
services = %w[vnd.Canvas.OriginalityReport vnd.Canvas.submission vnd.Canvas.webhooksSubscription].map do |name|
  IMS::LTI::Models::RestServiceProfile.new(service: "http://example.com/endpoint##{name}", action: %w[get put delete post])
end
ims_tp.security_contract = IMS::LTI::Models::SecurityContract.new(tool_service: services)
ims_tp.enabled_capability = ["Canvas.placements.similarityDetection"]
[tp, tp2].each { |proxy| proxy.update_column(:raw_data, ims_tp.as_json) }
sub1.reload
sub1.versions.find { |v| v.model.attempt == 1 }.tap do |version|
  old = version.model
  old.submitted_at -= 10.seconds
  version.update_column(:yaml, old.attributes.to_yaml)
end
sub1.update!(turnitin_data: { eula_agreement_timestamp: "2024-10-31" })
file = Attachment.create!(context: student, filename: "demo.txt", display_name: "demo.txt", size: 5, content_type: "text/plain", workflow_state: "available")
sub2.update_columns(attachment_ids: file.id.to_s, submitted_at: Time.zone.parse("2024-11-07T09:10:11Z"))
version = sub2.versions.find { |v| v.model.attempt == 1 }
version.update_column(:yaml, version.model.attributes.merge("submitted_at" => "bad date").to_yaml)
puts({other_aid: a2.id, cid: course.id, aid: a1.id, sid: sub1.id, upload: sub2.id, file: file.id, jwt_ok: jwt_ok.to_s, jwt_bad: jwt_bad.to_s}.to_json)
