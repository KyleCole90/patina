require "/gate/case_helper"

gate_case do
  course = Course.find(W[:course])
  course.context_external_tools.create!(name: "Studio", domain: "arc.instructure.com",
                                        url: "http://fakes/launch", consumer_key: "test", shared_secret: "test")
  src = "https://www.youtube.com/embed/test"
  page = course.wiki_pages.create!(title: "Recorded lesson", body: %(<iframe src="#{src}"></iframe>),
                                   user_id: W[:teacher], workflow_state: "active")
  embed = { resource_type: "WikiPage", id: page.id, src:, path: "iframe", field: "body" }
  scan = Progress.create!(context: course, tag: "youtube_embed_scan",
                          results: { resources: { "WikiPage|#{page.id}" => { embeds: [embed], converted_count: 0 } },
                                     total_count: 1, total_converted: 0 })
  progress = Progress.create!(context: course, tag: "youtube_embed_convert")
  Delayed::Job.delete_all
  YoutubeMigrationService.delay.perform_conversion(progress, course.id, scan.id, embed)
end
