import base64,re
compare_reports = True
names=re.findall('^    when "([^"]+)"',open("app/graphql/graphql_node_loader.rb").read(),re.M)
CASES=[(kind,None,"query NodeProbe($id: ID!) { node(id: $id) { __typename id } }",{"id":base64.b64encode((kind+"-98989898").encode()).decode()},S['teacher_pid'],'w') for kind in names]
