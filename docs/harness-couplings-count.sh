#!/usr/bin/env bash
# Counts oracle spec files (spec/selenium + spec/apis *_spec.rb) per
# in-process coupling. Read-only. Run from anywhere.
#   harness-couplings-count.sh            -> table of counts
#   harness-couplings-count.sh --list KEY -> files matching KEY
set -euo pipefail
cd "$(dirname "$0")/../.."
mapfile -t S < <(find spec/selenium -name '*_spec.rb' | sort)
mapfile -t A < <(find spec/apis -name '*_spec.rb' | sort)

declare -A P=(
  [before_once]='before\(:once\)|before :once|let_once'
  [sel_login]='_logged_in\b|_logged_in\(|create_session|user_session\(|site_admin_logged_in|admin_logged_in'
  [api_call]='\b(api_call|raw_api_call|api_call_as_user)\b'
  [api_user_session]='user_session\('
  [integration_verb]='^\s*(get|post|put|delete|patch)\(? ?["/@a-z]'
  [response_obj]='response\.(body|status|headers?|location)|assert_status|expect\(response\)|follow_redirect!'
  [controller_assigns]='assigns\(|assigns\[|\bcontroller\.|@controller'
  [session_cookies_request]='\bsession\[|cookies\[|\bcookies\.|request\.(env|headers|host)'
  [domain_root_account_opt]='domain_root_account:'
  [rspec_stub]='receive\(|receive_messages|have_received|and_wrap_original'
  [any_instance]='allow_any_instance_of|expect_any_instance_of|any_instantiation_of'
  [stub_const]='stub_const'
  [timecop]='Timecop\.|travel_to|freeze_time|travel_back'
  [webmock]='stub_request|WebMock|MockStaticSite|a_request\('
  [run_jobs]='run_jobs|run_job\(|Delayed::Testing'
  [enable_cache]='enable_cache|specs_require_cache|set_cache\('
  [feature_flag_db]='enable_feature!|disable_feature!|set_feature_flag!|allow_feature!'
  [setting_set]='Setting\.set'
  [dynamic_settings]='override_dynamic_settings|DynamicSettings'
  [plugin_kaltura]='PluginSetting|Canvas::Plugin|stub_kaltura|CanvasKaltura'
  [account_default]='Account\.default'
  [site_admin]='Account\.site_admin|site_admin_user|site_admin_logged_in'
  [s3_storage]='s3_storage!|local_storage!|StubS3|InstFS'
  [attachments]='attachment_model|fixture_file_upload|upload_file|Rack::Test::UploadedFile|Attachment\.create'
  [messages_db]='Message\.|messages_sent'
  [redis]='\b[Rr]edis\b'
  [sharding]='specs_require_sharding'
  [mock_lti]='mock_lti'
  [jwt_instaccess]='JWT setup|InstAccess setup'
  [host_url]='HostUrl'
  [db_reload]='\.reload\b'
)
# union of patterns whose examples cannot run out of process unchanged
EXCL='receive\(|receive_messages|have_received|and_wrap_original|allow_any_instance_of|expect_any_instance_of|any_instantiation_of|stub_const|stub_request|WebMock|MockStaticSite|enable_cache|specs_require_cache|set_cache\(|s3_storage!|override_dynamic_settings|assigns\(|\bcontroller\.|@controller'

count() { local pat=$1; shift; { grep -lE -- "$pat" "$@" || true; } | wc -l; }

if [[ ${1:-} == --list ]]; then
  key=$2; pat=${P[$key]:-}; [[ $key == excluded ]] && pat=$EXCL
  [[ -n $pat ]] || { echo "unknown key $key" >&2; exit 1; }
  grep -lE -- "$pat" "${S[@]}" "${A[@]}" || true; exit 0
fi

printf "%-26s %5s %5s %5s\n" key sel api total
printf "%-26s %5s %5s %5s\n" files "${#S[@]}" "${#A[@]}" $(( ${#S[@]} + ${#A[@]} ))
for k in $(printf '%s\n' "${!P[@]}" | sort); do
  s=$(count "${P[$k]}" "${S[@]}"); a=$(count "${P[$k]}" "${A[@]}")
  printf "%-26s %5s %5s %5s\n" "$k" "$s" "$a" $((s + a))
done
s=$(count "$EXCL" "${S[@]}"); a=$(count "$EXCL" "${A[@]}")
printf "%-26s %5s %5s %5s\n" excluded_union "$s" "$a" $((s + a))
