raise unless ActiveRecord::Base.connection.current_database == "canvas_test_5"
PluginSetting.where(name: %w[canvadocs inst_fs]).delete_all
root = Account.default
course = Course.create!(name: "Documents", account: root, workflow_state: "available")
users = %w[teacher student other].to_h do |name|
  user = User.create!(name:, workflow_state: "registered")
  user.pseudonyms.create!(account: root, unique_id: "gate5-#{user.id}@example.com",
                          password: "pass12345", password_confirmation: "pass12345")
  [name, user]
end
course.enroll_teacher(users["teacher"], enrollment_state: "active")
course.enroll_student(users["student"], enrollment_state: "active")
Account.site_admin.allow_feature!(:smart_search) rescue nil
root.allow_feature!(:smart_search) rescue nil
course.enable_feature!(:smart_search)
file = course.attachments.create!(uploaded_data: StringIO.new("fixture"), filename: "photo.png",
                                  content_type: "image/png", folder: Folder.root_folders(course).first)
file.update_columns(instfs_uuid: SecureRandom.uuid, display_name: "A photo.png")
data = {root: root.id, course: course.id, teacher: users["teacher"].id, file: file.id, uuid: file.uuid}
users.each { |name, user| data["#{name}_p"] = user.pseudonyms.first.id }
doc = course.attachments.create!(uploaded_data: StringIO.new("fixture pdf"), filename: "file.pdf",
                                 content_type: "application/pdf", folder: Folder.root_folders(course).first)
assignment = course.assignments.create!(title: "Annotate", submission_types: "student_annotation",
                                        workflow_state: "published", annotatable_attachment_id: doc.id)
submission = assignment.find_or_create_submission(users["student"])
submission.canvadocs_annotation_contexts.create!(attachment: doc, launch_id: "draft-#{submission.id}")
submission.canvadocs_annotation_contexts.create!(attachment: doc, submission_attempt: 1, launch_id: "attempt-#{submission.id}")
PluginSetting.create!(name: "canvadocs", settings: {"api_key" => "gate5", "base_url" => "http://fake-canvadocs-5:8080/1",
                                                     "annotations_supported" => true})
data.merge!(doc: doc.id, submission: submission.id, doc_url: doc.canvadoc_url(users["teacher"]), anon: doc.canvadoc_url(nil))
data[:safe] = Canvas::Security.create_jwt({ attachment_id: file.global_id.to_s, permission: ["read","download"],
                                          root_account_id: root.global_id.to_s }, Time.utc(2026,5,5), nil, :HS512)
data[:expired] = Canvas::Security.create_jwt({ attachment_id: file.global_id.to_s, permission: "download" },
                                            Time.utc(2026,5,3), nil, :HS512)
unless ENV["S3"] || Attachment.file_store_config["storage"] == "s3"
  %w[missing blank].each do |name|
    stub = course.attachments.create!(uploaded_data: StringIO.new(name), filename: "#{name}.pdf",
                                      content_type: "application/pdf", folder: doc.folder)
    stub.update_columns(filename: name == "blank" ? "" : "absent-#{stub.id}.pdf")
    data[name] = stub.id
  end
end
if ENV["LINKED"].present?
  InstAccessSupport.configure_inst_access!
  PluginSetting.create!(name: "inst_fs", settings: { "migration_rate" => 0 })
  raise "InstFS unavailable" unless InstFS.enabled?
  data[:instfs] = file.instfs_uuid
  %w[linked mismatch].each do |which|
    id = which == "linked" ? file.id : doc.id
    data[which] = JSON::JWT.new(
      iss: InstAccess::Token::ISSUER, jti: SecureRandom.uuid, iat: Time.utc(2026, 5, 4).to_i,
      exp: Time.utc(2026, 5, 5).to_i, sub: users["other"].uuid, acct: root.uuid,
      resource: "/api/v1/files/#{id}", tenant_auth: { account: root.uuid }
    ).sign(InstAccess.config.signing_key).to_s
  end
end
puts data.to_json
