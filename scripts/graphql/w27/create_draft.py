"""CreateSubmissionDraft in student assignment attempts, with typed and inline inputs."""
from pathlib import Path
from base64 import b64encode
CASES = []
compare_reports = True
directory = Path('ui/shared/assignments/graphql/student')
def source(file, marker):
    return (directory/(file+'.js')).read_text().split(marker,1)[1].split('`',1)[0].split('${',1)[0]
ui = source('Mutations','export const CREATE_SUBMISSION_DRAFT = gql`')
for file in ('SubmissionDraft','ExternalTool','MediaObject','MediaSource','MediaTrack','File','Error'):
    ui+=source(file,'fragment: gql`')
query = '''mutation Draft($input:CreateSubmissionDraftInput!) {
  write:createSubmissionDraft(input:$input){ __typename submissionDraft {
    __typename _id body activeSubmissionType url submissionAttempt
    meetsAssignmentCriteria meetsUploadCriteria meetsTextEntryCriteria meetsUrlCriteria
    meetsStudentAnnotationCriteria meetsBasicLtiLaunchCriteria meetsMediaRecordingCriteria
    attachments {_id displayName mimeClass}
  } errors {__typename attribute message}}
}'''
sid,aid,fid,uid = S['submission'],S['assignment'],S['file'],S['student_id']
init = f"""UPDATE submissions SET attempt=1 WHERE id={sid};
UPDATE assignments SET submission_types='online_text_entry,online_upload,online_url' WHERE id={aid};"""
previous = f"""INSERT INTO submission_drafts (submission_id,submission_attempt,body,active_submission_type)
VALUES ({sid},2,'previous','online_text_entry');"""
own = f"""UPDATE attachments SET context_type='User',context_id={uid},user_id={uid},
filename='notes.txt',display_name='notes.txt',file_state='available' WHERE id={fid};"""
for role in ('student_pid','teacher_pid','admin_pid','outsider_pid','logged_out'):
    for label,kind,args,sql in [
        ('ui','online_text_entry',dict(body='Here is a draft.'),''),
        ('typed','online_text_entry',dict(body='<p>Draft<script>x</script></p>'),''),
        ('edit','online_text_entry',dict(body='new'),previous),
        ('duplicate','online_text_entry',dict(body='replace'),previous*2),
        ('clear','online_text_entry',dict(body=None),previous),
        ('stale','online_text_entry',dict(attempt=1,body='stale'),''),
        ('ahead','online_text_entry',dict(attempt=3,body='ahead'),''),
        ('upload','online_upload',dict(fileIds=[fid,fid]),own),
        ('replace','online_upload',dict(fileIds=[951867]),own+f"""INSERT INTO attachments(id,filename,display_name,context_id,context_type,user_id,file_state,workflow_state,root_account_id,replacement_attachment_id,created_at,updated_at)
VALUES (951867,'old.txt','old.txt',{uid},'User',{uid},'deleted','deleted',{S['root']},{fid},now(),now());"""),
        ('remove','online_upload' ,dict(fileIds=[]),previous+f'INSERT INTO submission_draft_attachments(submission_draft_id,attachment_id) SELECT id,{fid} FROM submission_drafts WHERE submission_id={sid};'),
        ('extension','online_upload',dict(fileIds=[fid]),own+f"UPDATE assignments SET allowed_extensions='---\n- pdf\n' WHERE id={aid};"),
        ('foreign','online_upload',dict(fileIds=[fid]),''),
        ('absent','online_upload',dict(fileIds=[957812]),''),
        ('media','media_recording',dict(mediaId='nonexistent'),''),
        ('media-empty','media_recording',{},''),
        ('tool','basic_lti_launch',dict(externalToolId=956789,ltiLaunchUrl='https://example.invalid/launch'),''),
        ('missing-tool','basic_lti_launch',{},''),
        ('annotation','student_annotation',{},''),
        ('url','online_url',dict(url='www.example.com/path'),previous),
        ('invalid-url','online_url',dict(url='http://'), ''),
        ('relay','online_url',dict(url='https://example.com',id=b64encode(f'Submission-{sid}'.encode()).decode()),''),
        ('missing','online_text_entry',dict(id=956789),''),
        ('wrong','online_text_entry',dict(id=b64encode(f'Assignment-{sid}'.encode()).decode()),''),
        ('invalid','online_text_entry',dict(id='!'),'')]:
        variables = dict(id=sid,activeSubmissionType=kind,attempt=2)
        variables.update(args)
        doc=ui
        if label=='typed':
            doc=query
            variables['submissionId']=variables.pop('id')
            variables.pop('attempt')
            variables=dict(input=variables)
        CASES.append(('create-draft-'+label+'-'+role,None,doc,variables,S.get(role),'w',init+sql))
