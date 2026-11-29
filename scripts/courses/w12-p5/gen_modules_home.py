import re,sys
t=open('/tmp/mh/teacher.rails.html').read()
assert t.startswith('<div id="course_home_content">')
t=t[len('<div id="course_home_content">'):]
# literal mustache braces in Rails output
t=re.sub(r"\{\{|\}\}", lambda m: "\x01"+m.group(0)+"\x02", t)
def rep(old,new,count=1):
    global t
    n=t.count(old)
    if count is not None and n!=count:
        sys.exit(f"count {n} != {count} for: {old[:90]!r}")
    t=t.replace(old,new)
rep("34074","\x03cid\x04",None)
rep("user_64049","user_\x03me\x04")
rep("http://127.0.0.1:3000/api/v1/","\x03base_url\x04/api/v1/")
rep('  <div class="screenreader-only">Course</div>\n','  <div class="screenreader-only">\x03course_name\x04</div>\n')
for k,v in [("flagged_question_dim-c711822de2.png","img_min_score"),("preview_dim-f85e6280be.png","img_must_view"),("text_entry_dim-fe2e1d4183.png","img_text_entry"),("blank-7bf2b2cd6a.png","img_blank")]:
    rep('src="/dist/images/'+k+'"','src="\x03'+v+'\x04"',None)
# --- conditionals (ERB) ---
def wrap(block,cond,count=1):
    rep(block,"\x05if "+cond+"\x06\n"+block+"\x05endif\x06\n",count)
# show.html.erb: tag converter
rep('\n      \n\n  <div tabindex="0"','\n\x05if tag_conv\x06\n    <div id="differentiation-tag-converter-message-root"></div>\n\x05endif\x06\n      \n\n  <div tabindex="0"')
wrap('  <div tabindex="0" class="drag_and_drop_warning screenreader-only" >\n    Warning: For improved accessibility in reordering Modules (or Module items), please use the Move To Dialog option found in the menu.\n  </div>\n',"can_edit")
# instui header vs classic header
i=t.index('\n\n  <div class="screenreader-only">'); j=t.index('</div>\n\n<div id="external-tool-mount-point">')+len('</div>\n')
classic=t[i+2:j]
t=t[:i+1]+"\x05if instui_header\x06\n<div id=\"context-modules-header-root\" data-props='\x03header_props\x04'></div>\n\n\x05else\x06\n\n"+classic+"\x05endif\x06\n"+t[j:]
wrap('        <a class="btn module_progressions_link" href="/courses/\x03cid\x04/modules/progressions">View Progress</a>\n',"can_view_grades")
wrap('        <div id="context-modules-publish-menu" data-course-id="\x03cid\x04" data-progress-id="" style="display: inline-block;" data-disabled="true"></div>\n',"can_publish")
wrap('        <button class="btn btn-primary add_module_link">\n          <i class="icon-plus" role="presentation"></i>\n          <span class="screenreader-only">Add</span>\n          Module\n        </button>\n',"can_add")
# module selector (teacher, empty modules)
rep('  <div class="module-selector-container">\n  </div>\n','''  <div class="module-selector-container">
\x05if can_edit and feature_teacher_mod_sel\x06
        <div class="module-selector" id="teacher_module_view_selection">
          <label for="show_teacher_only_module_id">
            Teachers View
          </label>
          <select id="show_teacher_only_module_id" class="module-select" aria-describedby="show_teacher_only_module_id_description">
            <option value="0"
              selected=selected >
              All Modules
            </option>
          </select>
          <span class="description" id="show_teacher_only_module_id_description">Selected module will be visible to teachers</span>
        </div>
\x05endif\x06
  </div>
''')
rep('      <div id="modules_homepage_user_create"></div>\n','\x05if can_create_module\x06\n      <div id="modules_homepage_user_create"></div>\n\x05else\x06\n      <p>No modules have been defined for this course.</p>\n\x05endif\x06\n')
rep('    class="ig-list editable"\n','    class="ig-list \x05if can_add or can_edit\x06editable\x05endif\x06"\n')
open('/scratch/mh/stage1.txt','w').write(t)
# --- context_module_next (nil) ---
rep('''  class="item-group-condensed context_module
    editable_context_module
''','''  class="item-group-condensed context_module
    \x05if can_add\x06editable_context_module\x05endif\x06
''')
wrap('''          <div
            data-course-id=""
            data-module-id=""
            data-published="false"
            class="module-publish-icon">
          </div>
''',"can_edit")
wrap('''          <button
            aria-label="Add Content to module"
            rel="/courses/\x03cid\x04/modules/\x01{{\x02 id \x01}}\x02/items"
            class="add_module_item_link Button--icon-action"><i class="icon-plus"></i><span class="screenreader-only">Add Content to module</span>
          </button>
''',"can_add")
# manage menu
a=t.index('          <button class="Button--icon-action al-trigger" aria-label="Manage module"')
b=t.index('          </ul>\n',a)+len('          </ul>\n')
menu=t[a:b]
def mrep(old,new):
    global menu
    assert menu.count(old)==1,old[:60]; menu=menu.replace(old,new)
e1=menu.index('              <li role="presentation">\n                <a\n                  href="/courses/\x03cid\x04/modules/\x01{{\x02 id \x01}}\x02"\n                  class="icon-edit')
e2=menu.index('              <li role="presentation">\n                <a\n                  href="/courses/\x03cid\x04/modules/\x01{{\x02 id \x01}}\x02"\n                  class="delete_module_link')
d2=menu.index('              <li role="presentation" class="duplicate_module_menu_item">')
s1=menu.index('              <li role="presentation">\n                <a\n                  href="#"\n                  class="module_send_to')
end=menu.index('          </ul>\n')
menu=(menu[:e1]+"\x05if can_edit\x06\n"+menu[e1:e2]+"\x05endif\x06\n\x05if can_delete\x06\n"+menu[e2:d2]+"\x05endif\x06\n\x05if can_add\x06\n"+menu[d2:s1]+"\x05endif\x06\n\x05if can_direct_share\x06\n"+menu[s1:end]+"\x05endif\x06\n"+menu[end:])
t=t[:a]+"\x05if can_view or can_direct_share\x06\n"+menu+"\x05endif\x06\n"+t[b:]
wrap('        <div class="view_assign">\n        </div>\n',"can_edit")
rep('''      <ul class="ig-list items context_module_items manageable">
      </ul>
''','''\x05if not modules_perf_active\x06
      <ul class="ig-list items context_module_items \x05if can_view\x06manageable\x05endif\x06">
      </ul>
\x05endif\x06
''')
# --- module_item_next (nil) ---
rep('''    context_module_item
    
''','''    context_module_item
    \x05if is_student\x06student-view\x05endif\x06
''')
rep('<div class="ig-row    no-estimated-duration">','<div class="ig-row   \x05if is_student\x06student-view\x05endif\x06 no-estimated-duration">')
rep('<span class="new_tab" style="display: none;">0</span>','<span class="new_tab" style="display: none;">\x05if can_view\x060\x05endif\x06</span>')
rep('            <div id="module-item-\x01{{\x02 id \x01}}\x02-points" class="points_possible_display ig-details__item"></div>\n',
    '\x05if not is_student\x06\n            <div id="module-item-\x01{{\x02 id \x01}}\x02-points" class="points_possible_display ig-details__item"></div>\n\x05endif\x06\n\x05if not is_student and peer_review_alloc\x06\n          <div class="peer-review-info-container" id="module_teacher_peer_review_info_\x01{{\x02 content_id \x01}}\x02_\x01{{\x02 context_module_id \x01}}\x02" style="display: none;"></div>\n\x05endif\x06\n')
rep('''        </div>
      <div class="ig-admin">''','''        </div>
\x05if not can_view\x06
      <div class="module-item-status-icon"></div> 
\x05endif\x06
      <div class="ig-admin">''')
wrap('''                <li id="speed-grader-container-blank" role='presentation' class="speed-grader-link-container hidden">
                  <a href="/courses/\x03cid\x04/gradebook/speed_grader?assignment_id=\x01{{\x02 assignment_id \x01}}\x02" target="_blank" rel="noopener" title="SpeedGrader"><i class='icon-speed-grader'></i> SpeedGrader</a>
                </li>
''',"can_manage_speed_grader")
a=t.index('                <li role="presentation">\n                  <a\n                    href="#"\n                    class="module_item_send_to"')
b=t.index('                    \n                    \n',a)
t=t[:a]+"\x05if can_direct_share\x06\n"+t[a:b]+"\x05endif\x06\n"+t[b:]
open('/scratch/mh/stage2.txt','w').write(t)
# additional_speedgrader_links: flag-on menu (captured) vs flag-off (ERB)
a=t.index('            <ul class="al-options">\n                <li role="presentation"><a href="/courses/\x03cid\x04/modules/items/')
b=t.index('            </ul>\n',a)+len('            </ul>\n')
on=t[a:b]
ds_a=on.index("\x05if can_direct_share\x06\n"); ds_b=on.index("\x05endif\x06\n",ds_a)+len("\x05endif\x06\n")
direct=on[ds_a:ds_b]
I='\x01{{\x02 id \x01}}\x02'
off=('            <ul class="al-options">\n'
 f'                <li role="presentation"><a href="/courses/\x03cid\x04/modules/items/{I}" class="edit_item_link edit_link" title="Edit item details"><i class=\'icon-edit\'></i> Edit</a></li>\n'
 '                <li role="presentation">\n'
 f'                  <a href="#{I}"\n'
 '                    aria-label="Move this item"\n'
 '                    class="move_module_item_link icon-updown"\n'
 '                    title="Move this item"\n'
 '                  >Move to...</a>\n'
 '                </li>\n'
 f'                <li role="presentation"><a href="/courses/\x03cid\x04/modules/items/{I}" class="outdent_item_link" title="Decrease indent"><i class=\'icon-arrow-left\'></i> Decrease indent</a></li>\n'
 f'                <li role="presentation"><a href="/courses/\x03cid\x04/modules/items/{I}" class="indent_item_link" title="Increase indent"><i class=\'icon-arrow-right\'></i> Increase indent</a></li>\n'
 f'                <li class="dupe-option" role="presentation"><a href="/api/v1/courses/\x03cid\x04/modules/items/{I}/duplicate" class="duplicate_item_link" title="Duplicate Item"><i class=\'icon-copy-course\'></i> Duplicate</a></li>\n'
 f'                <li role="presentation"><a href="/courses/\x03cid\x04/modules/items/{I}" class="delete_item_link delete_link" title="Remove this item from the module"><i class="icon-trash"></i> Remove</a></li>\n'
 + direct +
 '                    \n'*5 +
 '            </ul>\n')
t=t[:a]+"\x05if additional_speedgrader_links\x06\n"+on+"\x05else\x06\n"+off+"\x05endif\x06\n"+t[b:]
# --- dialogs: select content / edit item / prerequisite (can_add or can_edit) ---
a=t.index('  <div id="select_context_content_dialog"')
# `</li>` + three blank lines always; the `if` (and its blank line 223) starts after them
a=t.rindex('</li>\n\n\n\n',0,a)+len('</li>\n\n\n\n')
b=t.index('<div style="display: none;">\n  <a href="/courses/\x03cid\x04/modules/progressions"')
open('/scratch/mh/dlg_head.txt','w').write(repr(t[a-40:a+120]))
t=t[:a]+"\x05if can_add or can_edit\x06\n"+t[a:b]+"\x05endif\x06\n"+t[b:]
open('/scratch/mh/stage3.txt','w').write(t)
# new-tab default
rep('id="external_url_create_new_tab"  />','id="external_url_create_new_tab" \x05if default_new_tab\x06checked\x05endif\x06 />')
rep('id="external_tool_create_new_tab"  />','id="external_tool_create_new_tab" \x05if default_new_tab\x06checked\x05endif\x06 />')
# pages
rep('          <option value="new">[ Create Page ]</option>\n','          <option value="new">[ Create Page ]</option>\n\x05for p in wiki_pages\x06\n                <option value="\x03p.id\x04">\x03p.title\x04</option>\n\x05endfor\x06\n')
# folders (folders_as_options joins its options without separators)
rep('                  <option value="7700">course files</option>\n','                  \x03folder_options|safe\x04\n')
# quizzes
rep('            <option value="new">[ Create Quiz ]</option>\n','\x05if can_add_assignments\x06\n            <option value="new">[ Create Quiz ]</option>\n\x05endif\x06\n\x05for q in quizzes\x06\n            <option value="\x03q.value\x04">\x03q.text\x04</option>\n\x05endfor\x06\n')
rep('                    <option value="4776">Assignments</option>\n','\x05for g in asg_groups\x06\n                    <option value="\x03g.id\x04">\x03g.name\x04</option>\n\x05else\x06\n                    <option value="">Assignments</option>\n\x05endfor\x06\n')
# assignments by group
rep('''            <option value="new">[ Create Assignment ]</option>
            <optgroup label="Assignments">
              <option value="10830">Feedback Homework</option>
            </optgroup>
''','''\x05if can_add_assignments\x06
            <option value="new">[ Create Assignment ]</option>
\x05endif\x06
\x05for g in asg_groups\x06
            <optgroup label="\x03g.name\x04">
\x05for a in g.assignments\x06
              <option value="\x03a.id\x04">\x03a.title\x04</option>
\x05endfor\x06
            </optgroup>
\x05endfor\x06
''')
rep('          <option value="new">[ Create Topic ]</option>\n','          <option value="new">[ Create Topic ]</option>\n\x05for d in discussions\x06\n            <option value="\x03d.id\x04">\x03d.title\x04</option>\n\x05endfor\x06\n')
rep('<input type="hidden" name="_method" value="put" autocomplete="off" />\n','<input type="hidden" name="_method" value="put" autocomplete="off" />\x05if csrf_token\x06<input type="hidden" name="authenticity_token" value="\x03csrf_token\x04" autocomplete="off" />\x05endif\x06\n')
open('/scratch/mh/stage4.txt','w').write(t)
# keyboard navigation (`unless prefers_no_keyboard_shortcuts?`)
assert t.endswith('</div>\n\n  \n\n\n</div>\n'), repr(t[-40:])
t=t[:-len('  \n\n\n</div>\n')]+"\x05if keyboard_nav\x06\n  \n\n\n\x05endif\x06\n</div>\n"
out=t.replace("\x01{{\x02","{{ '{{' }}").replace("\x01}}\x02","{{ '}}' }}")
out=re.sub("\x03(.*?)\x04", lambda m: "{{ "+m.group(1)+" }}", out)
out=re.sub("\x05(.*?)\x06", lambda m: "{% "+m.group(1)+" %}", out)
assert not re.search("[\x01-\x06]", out)
# Erubi only trims lines that hold nothing but code tags; on a mixed line keep
# the indentation before a leading block tag and the newline after a trailing one
lines=out.split("\n")
for k,l in enumerate(lines):
    rest=re.sub(r"\{%.*?%\}","",l)
    if "{%" in l and rest.strip():
        if l.lstrip().startswith("{%") and l[:len(l)-len(l.lstrip())]:
            l=l.replace("{%","{%+",1)
        if l.endswith("%}"):
            l=l[:-2]+"+%}"
        lines[k]=l
out="\n".join(lines)
open('/scratch/mh/tpl/modules_home.html','w').write(out)
print(len(out))
