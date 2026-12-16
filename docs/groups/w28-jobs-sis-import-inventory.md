# SIS import jobs

At db1baeb76ee, all CSV types share one segment job. A job for the
account prepares files, then queues segments one importer type at a
time. Diff generation and removal of prior imports run inside these
jobs. The restore operation has its own progress job.

| Enqueue site | Job | Scheduling |
|---|---|---|
| app/models/sis_batch.rb:182 | SisBatch.process_all_for_account | singleton sis_batch:account:birth_id |
| app/models/sis_batch.rb:196 | Account#update_account_associations on permanent failure | singleton account:update_account_associations:birth_id |
| lib/sis/csv/import_refactored.rb:271,374 | SIS::CSV::ImportRefactored#run_parallel_importer | strand sis_account_import:root for accounts, otherwise n_strand sis_parallel_import/strand_account, retry after 3^attempt seconds |
| lib/sis/change_sis_id_importer.rb:104 | ensure_global_lookup_record | production only, unstranded |
| lib/sis/enrollment_importer.rb:79 | Enrollment.batch_add_to_favorites | strand batch_add_to_favorites_root |
| app/models/sis_batch.rb:423 | SisBatch#do_batch_end_work | unstranded |
| app/models/sis_batch.rb:438 | SisBatch#write_errors_to_file | production only, unstranded |
| app/models/sis_batch.rb:953 | SisBatch#restore_states_for_batch | Progress::Work, n_strand restore_states_for_batch/account |
| app/models/sis_batch.rb:933 | Enrollment::BatchStateUpdater.run_call_backs_for | n_strand restore_states_batch_updater/account |

An AFTER INSERT trigger on slot 15 counted 39 account import jobs and
one restore job. All other jobs in the table had zero inserts across
the 49 passing Rails examples from sis_imports_api, sis_import_errors_api
and account_admin_sis_imports. The worker was stopped during the run.
These counts exclude other spec files and any work a worker would enqueue.
