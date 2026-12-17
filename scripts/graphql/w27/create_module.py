"""CreateModule, including the validation cases in create_module_spec.rb."""
from base64 import b64encode
CASES = []
compare_reports = True
doc = '''mutation CreateModule($input:CreateModuleInput!){
  change:createModule(input:$input){
    __typename module{__typename id _id name position published unlockAt
      requireSequentialProgress requirementCount createdAt updatedAt}
    errors {__typename attribute message}
  }
}'''
cid = S['course']
for role in ('teacher_pid','student_pid','admin_pid','outsider_pid','logged_out'):
    for label,key,name in [
        ('basic',cid,'zxcv'), ('empty',cid,''), ('blank',cid,' \t '),
        ('spaces',cid,'  Chapter τ  '), ('long',cid,'w'*300),
        ('relay',b64encode(f'Course-{cid}'.encode()).decode(),'Example'),
        ('wrong',b64encode(f'User-{cid}'.encode()).decode(),'Example'),
        ('invalid','!','Example'), ('missing',951888,'Example')]:
        CASES.append(('module-'+label+'-'+role,None,doc,dict(input=dict(courseId=key,name=name)),S.get(role),'w',''))
