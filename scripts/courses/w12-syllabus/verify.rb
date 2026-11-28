# frozen_string_literal: true
t0 = Time.parse(ARGV[1])
ARGV[0].split(",").map(&:to_i).each do |cid|
  c = Course.find(cid)
  audits = ActiveRecord::Base.connection.select_all(
    "SELECT event_type, data FROM public.auditor_course_records WHERE course_id = #{cid} ORDER BY created_at, id"
  ).to_a
  puts({ course: cid, body: c.syllabus_body, stamped: c.syllabus_updated_at.present? && Time.parse(c.syllabus_updated_at.to_s) >= t0 - 1,
         audits:, assoc: AttachmentAssociation.where(context: c).count,
         settings: ActiveRecord::Base.connection.select_value("SELECT settings FROM public.courses WHERE id = #{cid}")&.gsub(/\d{4}-\d\d-\d\d \d\d:\d\d:\d\d UTC/, "<stamp>"),
         versions: Version.where(versionable: c).order(:number).map { |v| [v.number, v.yaml.gsub(/\d{4}-\d\d-\d\d \d\d:\d\d:\d\d UTC/, "<stamp>").gsub(/Syl \w+ \d/, "<name>")] } }.to_json)
end
