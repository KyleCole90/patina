# UI operations from inbox, speed_grader, discussion_topics_post and widget_dashboard.
# Use graphql/w22/probe.py after settings.rb.
import base64
CASES = []
notification = """INSERT INTO account_notifications
 (id, subject, message, account_id, user_id, start_at, end_at, created_at, updated_at)
 VALUES (45321,'Reminder','Message',%d,%d,'2026-01-01','2027-01-01','2026-01-01','2026-01-01')""" % (S['root'], S['teacher_id'])
for role in ['teacher_pid', 'student_pid', 'outsider_pid', 'logged_out']:
    def add(label,doc,vars,pre=''):
        CASES.append((label+'-'+role,None,doc,vars,S.get(role),'w',pre))
    inbox = '''mutation UpdateMyInboxSettings($input: UpdateMyInboxSettingsInput!) {
      updateMyInboxSettings(input:$input) {
        myInboxSettings { _id useSignature signature useOutOfOffice outOfOfficeFirstDate
                          outOfOfficeLastDate outOfOfficeSubject outOfOfficeMessage }
        errors { message }
      }
    }'''
    basic = {'useSignature': False,'useOutOfOffice': False}
    enabled = {'useSignature':True,'signature':'Thank you', 'useOutOfOffice':True,
               'outOfOfficeFirstDate':'2026-07-03T12:33:01-04:00','outOfOfficeLastDate':'2026-07-06',
               'outOfOfficeSubject':'Away','outOfOfficeMessage':'I will reply next week.'}
    add('inbox',inbox,{'input':enabled})
    add('inbox-wide',inbox,{'input':dict(enabled,outOfOfficeLastDate='270000-03-01T01:02:03Z')})
    add('inbox-blank',inbox,{'input':basic})
    add('inbox-invalid',inbox,{'input':{'useSignature':True}})
    add('inbox-inline','''mutation {
      changed:updateMyInboxSettings(input:{useOutOfOffice:false,useSignature:true,signature:"name"}) {
        __typename myInboxSettings { __typename userId signature outOfOfficeFirstDate }
      }
    }''',{})
    if role in ('teacher_pid','student_pid'):
        seed = """INSERT INTO inbox_settings (user_id,root_account_id,signature,created_at,updated_at)
                  VALUES ('%d',%d,'old','2024-01-01','2024-01-01')""" % (S[role.replace('_pid','_id')],S['root'])
        add('inbox-reset',inbox,{'input':basic},seed)
        add('inbox-change',inbox,{'input':enabled},seed)
    dismiss = '''mutation DismissAccountNotification($notificationId: ID!) {
      dismissAccountNotification(input: {notificationId:$notificationId}) { errors {message} }
    }'''
    for name, value in [('legacy',45321),('relay',base64.b64encode(b'AccountNotification-45321').decode()),
                        ('invalid','!'),('missing','1234'),('wrong','VXNlci0x')]:
        add('dismiss-'+name,dismiss,{'notificationId':value},notification)
    for flag in [True,False]:
        add('grade-'+str(flag),'''mutation UpdateSpeedGraderSettingsPlatformSG($gradeByQuestion: Boolean!) {
          __typename
          updateSpeedGraderSettings(input: {gradeByQuestion: $gradeByQuestion}) {
            speedGraderSettings { gradeByQuestion }
          }
        }''',{'gradeByQuestion':flag})
        add('alert-'+str(flag),'''mutation UpdateSplitScreenViewDeeplyNestedAlert($splitScreenViewDeeplyNestedAlert: Boolean!) {
          updateSplitScreenViewDeeplyNestedAlert(input:{splitScreenViewDeeplyNestedAlert:$splitScreenViewDeeplyNestedAlert}) {
            user { ...DiscussionPostUser }
          }
        }
        fragment DiscussionPostUser on User {id _id avatarUrl displayName:shortName htmlUrl courseRoles pronouns}''',
            {'splitScreenViewDeeplyNestedAlert':flag})
