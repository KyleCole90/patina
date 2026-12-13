"""folders#create, #update and #destroy (non-API) edge cases."""
CASES = []
cf = f"/courses/{c}/folders"
FORM = {"content_type": "application/x-www-form-urlencoded"}


def form(name, method, path, data, who="teacher", fmt="json", **kw):
    opts = {**FORM, "data": data, **kw}
    if fmt == "json":
        opts["accept"] = "application/json"
    CASES.append((name, method, path, who, opts))


# missing or scalar folder param: `{}.permit` / `"x".permit` raise
form("create no folder param json", "POST", cf, "name=x")
form("create no folder param html", "POST", cf, "name=x", fmt="html")
form("create scalar folder param", "POST", cf, "folder=x")
form("update no folder param", "PUT", f"{cf}/{S['sub']}", "x=1")
form("update no folder param html", "PUT", f"{cf}/{S['sub']}", "x=1", fmt="html")
form("update array folder param", "PUT", f"{cf}/{S['sub']}", "folder[]=1")
form("update no param logged out", "PUT", f"{cf}/{S['sub']}", "x=1", who=None)
# validation errors
form("update root rename json", "PUT", f"{cf}/{S['froot']}", "folder[name]=renamed")
form("update root rename html", "PUT", f"{cf}/{S['froot']}", "folder[name]=renamed", fmt="html")
form("update long name json", "PUT", f"{cf}/{S['sub']}", "folder[name]=" + "x" * 256)
form("update long name html", "PUT", f"{cf}/{S['sub']}", "folder[name]=" + "x" * 256, fmt="html")
form("update long root name", "PUT", f"{cf}/{S['froot']}", "folder[name]=" + "y" * 300)
form("update recursion", "PUT", f"{cf}/{S['sub']}", f"folder[parent_folder_id]={S['child']}")
form("update recursion html", "PUT", f"{cf}/{S['sub']}", f"folder[parent_folder_id]={S['child']}", fmt="html")
form("update move root", "PUT", f"{cf}/{S['froot']}", f"folder[parent_folder_id]={S['sub']}")
form("update move root rename", "PUT", f"{cf}/{S['froot']}", f"folder[parent_folder_id]={S['sub']}&folder[name]=z")
form("update blank parent", "PUT", f"{cf}/{S['child']}", "folder[parent_folder_id]=")
form("update other ctx parent", "PUT", f"{cf}/{S['child']}", f"folder[parent_folder_id]={S['other_sub']}")
form("update root padded name", "PUT", f"{cf}/{S['froot']}", "folder[name]=course+files+")
form("update root same name", "PUT", f"{cf}/{S['froot']}", "folder[name]=course+files")
form("update ok move", "PUT", f"{cf}/{S['child']}", f"folder[parent_folder_id]={S['froot']}&folder[name]=moved")
# create via folder_id / parent_folder_path
form("create folder_id", "POST", cf, f"folder[folder_id]={S['sub']}&folder[name]=inside")
form("create folder_id other course", "POST", cf, f"folder[folder_id]={S['other_sub']}&folder[name]=away")
form("create folder_id html", "POST", cf, f"folder[folder_id]={S['sub']}&folder[name]=inside", fmt="html")
form("create folder_id missing", "POST", cf, "folder[folder_id]=99999999&folder[name]=x")
form("create folder_id missing html", "POST", cf, "folder[folder_id]=99999999&folder[name]=x", fmt="html")
form("create folder_id student", "POST", cf, f"folder[folder_id]={S['sub']}&folder[name]=x", who="student")
form("create folder_id user folder", "POST", cf, f"folder[folder_id]={S['uroot']}&folder[name]=mine")
form("create parent path", "POST", cf, "folder[parent_folder_path]=a/b&folder[name]=deep")
form("create parent path existing", "POST", cf, "folder[parent_folder_path]=Sub&folder[name]=n")
form("create parent path student", "POST", cf, "folder[parent_folder_path]=a/b&folder[name]=deep", who="student")
form("create parent path html", "POST", cf, "folder[parent_folder_path]=q&folder[name]=deep", fmt="html")
form("create blank parent id", "POST", cf, "folder[parent_folder_id]=&folder[name]=x")
form("create blank folder_id", "POST", cf, "folder[folder_id]=&folder[name]=x")
form("create both", "POST", cf, f"folder[folder_id]={S['sub']}&folder[parent_folder_path]=a")
# destroy the root folder
form("destroy root json", "DELETE", f"{cf}/{S['froot']}", "")
form("destroy root html", "DELETE", f"{cf}/{S['froot']}", "", fmt="html")
form("destroy root student", "DELETE", f"{cf}/{S['froot']}", "", who="student")
