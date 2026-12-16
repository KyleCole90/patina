# Messaging and media queue inventory at 436e786701f

Paths without a directory are under app/models and all sources are Ruby.
P means delay_if_production, which runs inline in test mode (zero
asynchronous enqueues with the default test settings). C means periodic
scheduling, outside the example runner. U means unconditional or conditional
explicit queueing. Counts come from an AFTER INSERT trigger on slot 16 for
117 conversation API, 35 stream item API and two media API examples.
Rails and Rust matched by tag. U with no number means zero in this
sample. Full-suite frequencies remain unknown. A dash means no explicit
strand or singleton.

|Site|Target|Serialization|Suite|
|---|---|---|---|
|notifier:23|DelayedNotification.process|n_strand delayed_notification/root global ID only for New Account User|P|
|app/helpers/broken_link_helper:42, attachment:1251|DelayedNotification.process|–|P|
|group:543|Notifier#send_notification|–|U|
|account_notification:66,357|create_alert, broadcast_messages|singleton create_notification_alert:global_id, account_notification_broadcast_messages:global_id (overwrite)|U|
|lib/message_dispatcher:39,53|DeliverWorker#perform, MessageDispatcher.deliver_batch|– (dispatch_at, 15 attempts)|U|
|lib/services/submit_homework_service:216|Services::SubmitHomeworkService::EmailWorker#perform|–|U|
|lib/summary_message_consolidator:57|DelayedMessage.summarize|serial batch|U|
|communication_channel:335|send_otp_via_sms_gateway!|–|P|
|communication_channel/bulk_actions:120|ResetBounceCounts#reset_bounce_counts!|–|U|
|bounce_notification_processor:44|BounceNotificationProcessor#process|–|U|
|gems/incoming_mail_processor/lib/incoming_mail_processor/incoming_message_processor:176,181|IncomingMessageProcessor#process|singleton class#process:worker_id with optional :address|U|
|app/helpers/conversations_helper:107,123,134|ConversationParticipant#process_new_message|strand add_message_global_conversation_id|U|
|conversation:323|reset_unread_counts|–|P|
|conversation_batch:133|deliver|– unless synchronous|U 4|
|conversation_message:279|trigger_out_of_office_auto_responses|n_strand inbox_auto_response/id|P|
|conversation_participant:373|StreamItem.generate_or_update|–|P|
|conversation_participant:616|ConversationParticipant.do_batch_update|– (ignore transaction)|U 11|
|stream_item:487|StreamItemCache.invalidate_all_recent_stream_items|–|P|
|lib/send_to_stream:49,80,101|create_stream_items, generate_stream_items, StreamItem.delete_all_for|–|P|
|discussion_topic:1284,1287|partially_clear_stream_items, clear_invalid_stream_items|–|P|
|discussion_entry:663|broadcast_report_notification|–|U|
|app/controllers/media_objects_controller:397|MediaObject#retrieve_details|singleton retrieve_media_details:media_id|U|
|media_object:74|update_title_on_kaltura|–|U|
|kaltura_media_file_handler:85, media_object:127,188|MediaObject.refresh_media_files|–|U|
|media_object:207|MediaObject.create_if_id_exists|–|U|
|media_object:230,241|retrieve_details_ensure_codecs|–|U 8|
|media_object:342,353|request_captions|–|U|
|media_object:364|updated_viewed_at_and_retrieve_details|–|U|
|app/services/video_caption_service:37,67,69,79,81,93|VideoCaptionService#poll_if_we_can_request_captions_yet, request_to_start_caption_generation, check_if_captions_are_ready|– (attempt⁴ + 5 seconds)|U|
|media_track:94|sync_asr_subtitles|strand asr_subtitle_sync:global_id|U|
|config/initializers/periodic_jobs:118,130,166|SummaryMessageConsolidator.process, StreamItem.destroy_stream_items_using_setting, Attachment.do_notifications|per shard|C|
|config/initializers/periodic_jobs:134,196,208|IncomingMessageProcessor.queue_processors, BounceNotificationProcessor.process, NotificationFailureProcessor.process|regional, first and last use full method singleton|C|
|config/initializers/periodic_jobs:143|IncomingMailProcessor::Instrumentation.process|per cron|C|
|config/initializers/periodic_jobs:188,192|DelayedMessageScrubber.scrub, ConversationBatchScrubber.scrub|per shard, local offset|C|
|config/initializers/periodic_jobs:244,248|Messages::Partitioner.process and prune|per shard, local offset and jitter|C|

SendToStream receivers include Announcement, AssessmentRequest, Collaboration,
Conversation,
ConversationMessage, DiscussionEntry, DiscussionTopic, Mention, Message,
Submission, SubmissionComment and WebConference. LTI asset processing,
MicrosoftSync user mappings and data fixups are separate producers.
