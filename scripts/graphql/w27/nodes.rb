# Run after graphql/exec/setup.rb with its fixture path as ARGV[0].
seed = JSON.parse(File.read(ARGV.fetch(0)))
course = Course.find(seed.fetch("course"))
teacher = User.find(seed.fetch("teacher_id"))
student = User.find(seed.fetch("student_id"))
enrollment = course.enrollments.find_by!(user: student)
file = course.attachments.create!(uploaded_data: StringIO.new("example"), filename: "example.txt", display_name: "example.txt")
conversation = Conversation.initiate([teacher, student], false)
seed.merge!(section: enrollment.course_section_id, enrollment: enrollment.id, file: file.id,
            folder: file.folder_id, conversation: conversation.id)
File.write(ARGV.fetch(0), JSON.generate(seed))
