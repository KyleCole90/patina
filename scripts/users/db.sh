#!/usr/bin/env bash
# Snapshot, restore, or print rows mutated by `users` route group writes in slot SLOT's DB.
set -euo pipefail
db=canvas_test_${SLOT:-14}
psql() { docker exec -i canvas-lms-postgres-1 psql -U postgres -d "$db" -v ON_ERROR_STOP=1 -qAt "$@"; }
case $1 in
snap) psql <<'SQL'
DROP SCHEMA IF EXISTS users_snap CASCADE; CREATE SCHEMA users_snap;
CREATE TABLE users_snap.users AS SELECT id, name, short_name, sortable_name, time_zone, locale, preferences, pronouns, avatar_state, last_logged_out FROM public.users;
CREATE TABLE users_snap.user_preference_values AS SELECT * FROM public.user_preference_values;
CREATE TABLE users_snap.user_profiles AS SELECT * FROM public.user_profiles;
CREATE TABLE users_snap.custom_data AS SELECT * FROM public.custom_data;
CREATE TABLE users_snap.user_observers AS SELECT * FROM public.user_observers;
CREATE TABLE users_snap.observer_alerts AS SELECT * FROM public.observer_alerts;
CREATE TABLE users_snap.observer_alert_thresholds AS SELECT * FROM public.observer_alert_thresholds;
CREATE TABLE users_snap.observer_pairing_codes AS SELECT * FROM public.observer_pairing_codes;
CREATE TABLE users_snap.notification_policies AS SELECT * FROM public.notification_policies;
CREATE TABLE users_snap.access_tokens AS SELECT id, permanent_expires_at FROM public.access_tokens;
CREATE TABLE users_snap.max_ids AS
  SELECT COALESCE(MAX(id), 0) AS max_u FROM public.users;
CREATE TABLE users_snap.max_pids AS
  SELECT COALESCE(MAX(id), 0) AS max_p FROM public.pseudonyms;
CREATE TABLE users_snap.max_ccids AS
  SELECT COALESCE(MAX(id), 0) AS max_cc FROM public.communication_channels;
CREATE TABLE users_snap.max_uaids AS
  SELECT COALESCE(MAX(id), 0) AS max_ua FROM public.user_account_associations;
CREATE TABLE users_snap.seqs AS
  SELECT 'user_preference_values_id_seq'::text AS s, last_value, is_called FROM public.user_preference_values_id_seq
  UNION ALL SELECT 'custom_data_id_seq', last_value, is_called FROM public.custom_data_id_seq
  UNION ALL SELECT 'user_observers_id_seq', last_value, is_called FROM public.user_observers_id_seq
  UNION ALL SELECT 'observer_alert_thresholds_id_seq', last_value, is_called FROM public.observer_alert_thresholds_id_seq
  UNION ALL SELECT 'observer_pairing_codes_id_seq', last_value, is_called FROM public.observer_pairing_codes_id_seq
  UNION ALL SELECT 'notification_policies_id_seq', last_value, is_called FROM public.notification_policies_id_seq;
SQL
;;
restore) psql <<'SQL'
BEGIN; SET LOCAL session_replication_role = replica;
DELETE FROM public.user_preference_values;
DELETE FROM public.user_profiles;
DELETE FROM public.custom_data;
DELETE FROM public.user_observers;
DELETE FROM public.observer_alerts;
DELETE FROM public.observer_alert_thresholds;
DELETE FROM public.observer_pairing_codes;
DELETE FROM public.notification_policies;
INSERT INTO public.user_preference_values SELECT * FROM users_snap.user_preference_values;
INSERT INTO public.user_profiles SELECT * FROM users_snap.user_profiles;
INSERT INTO public.custom_data SELECT * FROM users_snap.custom_data;
INSERT INTO public.user_observers SELECT * FROM users_snap.user_observers;
INSERT INTO public.observer_alerts SELECT * FROM users_snap.observer_alerts;
INSERT INTO public.observer_alert_thresholds SELECT * FROM users_snap.observer_alert_thresholds;
INSERT INTO public.observer_pairing_codes SELECT * FROM users_snap.observer_pairing_codes;
INSERT INTO public.notification_policies SELECT * FROM users_snap.notification_policies;
DELETE FROM public.user_account_associations WHERE id > (SELECT max_ua FROM users_snap.max_uaids);
DELETE FROM public.communication_channels WHERE id > (SELECT max_cc FROM users_snap.max_ccids);
DELETE FROM public.pseudonyms WHERE id > (SELECT max_p FROM users_snap.max_pids);
DELETE FROM public.users WHERE id > (SELECT max_u FROM users_snap.max_ids);
UPDATE public.users u
  SET name = s.name, short_name = s.short_name, sortable_name = s.sortable_name,
      time_zone = s.time_zone, locale = s.locale, preferences = s.preferences,
      pronouns = s.pronouns, avatar_state = s.avatar_state, last_logged_out = s.last_logged_out
  FROM users_snap.users s WHERE u.id = s.id;
UPDATE public.access_tokens t
  SET permanent_expires_at = s.permanent_expires_at
  FROM users_snap.access_tokens s WHERE t.id = s.id;
SELECT setval('public.' || s, last_value, is_called) FROM users_snap.seqs \g /dev/null
COMMIT;
SQL
;;
state) psql <<'SQL'
SELECT 'u', id, name, short_name, sortable_name, time_zone, locale, preferences, pronouns, avatar_state FROM public.users ORDER BY id;
SELECT 'upv', user_id, key, sub_key, value FROM public.user_preference_values ORDER BY user_id, key, sub_key;
SELECT 'up', user_id, title, bio, pronunciation FROM public.user_profiles ORDER BY user_id;
SELECT 'cd', user_id, namespace, data_json FROM public.custom_data ORDER BY user_id, namespace;
SELECT 'uo', user_id, observer_id, root_account_id, workflow_state FROM public.user_observers ORDER BY user_id, observer_id, root_account_id;
SELECT 'oa', id, workflow_state FROM public.observer_alerts ORDER BY id;
SELECT 'oat', user_id, observer_id, alert_type, threshold, workflow_state FROM public.observer_alert_thresholds ORDER BY user_id, observer_id, alert_type;
SELECT 'np', communication_channel_id, notification_id, frequency FROM public.notification_policies ORDER BY communication_channel_id, notification_id;
SQL
;;
esac
