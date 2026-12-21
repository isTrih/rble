import {
  api, badge, box, button, confirm, edit, el, expand, field, group, has, hint, input,
  jsonField, list, number, object, select, t, table, user,
} from "./ui.js"

const labels=()=>[
  t("连接语音","Connect to voice"), t("查看成员","View members"),
  t("管理账号","Manage accounts"),t("管理邀请","Manage invites"),
  t("管理角色","Manage roles"),t("管理装扮库","Edit cosmetics"),
  t("发放与回收装扮","Grant cosmetics"),t("查看审计","Read audit log"),
  t("查看频道","View channel"),t("发送消息","Send messages"),
  t("创建话题","Create topics"),t("上传媒体","Upload media"),
  t("提及全员","Mention everyone"),t("管理消息","Moderate messages"),
  t("发布配置","Publish config"),t("发布版本","Publish releases"),
  t("管理插件","Manage plugins"),t("管理机器人","Manage bots"),
  t("查看成员 IP","View member IP"),t("管理语音频道","Manage channels"),
  t("公共置顶","Pin channel messages"),t("管理媒体","Manage media"),t("查看运行状态","View service status"),
  t("上传频道文件","Upload channel files"),
]
const scoped = [0,8,9,10,11,12,13,20,23]
const bit = n=>1n<<BigInt(n)
const on = (mask,n)=>Boolean(BigInt(mask ?? 0)&bit(n))
function bits(mask) {
  const items=labels().filter((_,i)=>on(mask,i))
  return expand(t("已选 ","Selected ")+items.length,box("stack",hint(t("掩码 ","Mask ")+mask),items.join(" · ")))
}
function roleForm(roles,reload,r) {
  const member=r?.id===1
  const ceiling = Math.max(...roles.filter(a=>user().roles.includes(a.id)).map(a=>a.priority))
  const name=t("角色名","Role name")
  const controls=labels().map((label,i)=>el("label",{class:"choice"},
    input("bit"+i,"1",{type:"checkbox",checked:on(r?.permissions,i),disabled:i===18||!has(i)}),
    label))
  edit(member?t("默认成员权限","Default member permissions"):r?t("编辑角色","Edit role"):t("新建角色","New role"),[
    member?hint(t("影响全体现有及新成员。上传媒体包含图片、视频和头像。上传频道文件需单独授权。",
      "Applies to current and future members. Media includes photos, videos and avatars. Channel files require a separate grant.")):
    box("grid",field(name,input("name",r?.name,{required:true,maxlength:48})),
      field(t("优先级","Priority"),number("priority",r?.priority??1,1,ceiling-1),
        t("数值越高，权限覆写越晚应用。同级冲突以拒绝为准。","Higher priorities apply later. Deny wins at the same priority."))),
    box("grid",controls),
    member?null:expand(t("扩展数据","Metadata"),jsonField("JSON","metadata",r?.metadata??{})),
  ],async v=>{
    let permissions=0n
    for (let i=0;i<controls.length;i++) if (v["bit"+i]) permissions|=bit(i)
    const save=async()=>{
      await api("admin/roles"+(r?"/"+r.id:""),r?"PUT":"POST",member?{
        name:r.name,priority:r.priority,permissions:String(permissions),metadata:r.metadata,
      }:{
      name:v.name.trim(),priority:+v.priority,permissions:String(permissions),metadata:object(v.metadata),
      })
      return reload
    }
    if(member) return ()=>confirm(t("更新默认成员权限","Update default member permissions"),
      t("确认将所选权限应用到全体成员？","Apply the selected permissions to all members?"),save)
    return save()
  })
}
export async function roles(panel,actions,reload) {
  const {roles}=await api("admin/roles")
  const priority=Math.max(...roles.filter(r=>user().roles.includes(r.id)).map(r=>r.priority))
  actions.append(button(t("新建角色","New role"),()=>roleForm(roles,reload),"primary",{disabled:priority<=1}))
  panel.append(table([t("角色名","Role name"),"ID",t("优先级","Priority"),t("权限","Permissions"),t("操作","Action")],
    roles.map(r=>[r.id===1?t("默认成员","Member"):r.name,r.id,r.priority,bits(r.permissions),
      r.can_edit_permissions?group(button(t("编辑","Edit"),()=>roleForm(roles,reload,r)),
        !r.protected&&button(t("删除","Delete"),()=>confirm(t("删除用户组","Delete role")+" · "+r.name,
          r.member_count+t(" 位成员会退出此组并重新登录。组内权限覆写和绑定装扮将移除，个人发放的装扮保留。"," memberships will be removed. These members must sign in again. Overrides and bound cosmetics will be removed. Personal grants stay."),
          async()=>{await api("admin/roles/"+r.id,"DELETE");return reload}),"danger")):
      r.protected?badge(t("内置 · 只读","Built-in · Read only")):"—"])))
}
const scopes=()=>[
  ["server",t("服务器","Server")],["channel",t("频道","Channel")],
  ["group",t("分组（预留）","Group (reserved)")],["resource",t("资源（预留）","Resource (reserved)")],
]
const subjects=()=>[["role",t("角色","Role")],["user",t("成员","Member")]]
const lockedTarget=(subject,id)=>subject==="role" && (+id===2 || (+id===1 && !user().roles.includes(2)))
const caption=(names,value)=>names.find(a=>a[0]===value)?.[1]??value
function overrideForm(reload,r) {
  const target = (key,node)=>{node.disabled=Boolean(r);return field(key,node)}
  const permissions=labels()
  const choices=[["inherit",t("继承","Inherit")],["allow",t("允许","Allow")],["deny",t("拒绝","Deny")]]
  edit(r?t("编辑覆写","Edit override"):t("新增覆写","New override"),[
    box("grid",target(t("作用域","Scope"),select("scope",r?.scope??"channel",scopes())),
      target(t("资源 ID","Resource ID"),number("resource",r?.resource??0)),
      target(t("对象","Subject"),select("subject",r?.subject??"role",subjects())),
      target(t("对象 ID","Subject ID"),number("subject_id",r?.subject_id??"",1))),
    box("grid",scoped.map(i=>field(permissions[i],select("permission"+i,
      on(r?.allow,i)?"allow":on(r?.deny,i)?"deny":"inherit",choices,{disabled:!has(i)})))),
  ],async v=>{
    const mask=choice=>String(scoped.reduce((m,i)=>v["permission"+i]===choice?m|bit(i):m,0n))
    const {scope,resource,subject,subject_id}=r??v
    if(lockedTarget(subject,subject_id)) throw new Error("forbidden")
    const allow=mask("allow"),deny=mask("deny")
    if (!r && allow==="0" && deny==="0") throw new Error("invalid_override")
    await api("admin/overrides","PUT",{scope,resource:+resource,subject,subject_id:+subject_id,allow,deny})
    return reload
  })
}
export async function overrides(panel,actions) {
  const page=list("admin/overrides","overrides",(rows,reload)=>table([
    t("资源","Resource"),t("对象","Subject"),t("允许","Allow"),t("拒绝","Deny"),t("操作","Action"),
  ],rows.map(({id,...r})=>{
    const resource=caption(scopes(),r.scope)+" #"+r.resource
    const subject=caption(subjects(),r.subject)+" #"+r.subject_id
    const locked=lockedTarget(r.subject,r.subject_id)||((BigInt(r.allow)|BigInt(r.deny))&~BigInt(user().permissions))!==0n
    return [resource,subject,bits(r.allow),bits(r.deny),
      group(button(t("编辑","Edit"),()=>overrideForm(reload,r),"",{disabled:locked}),
        button(t("移除","Remove"),()=>confirm(t("移除覆写","Remove override"),
          resource+" · "+subject+t(" 将恢复继承权限。"," will inherit permissions again."), async()=>{
            await api("admin/overrides","PUT",{...r,allow:"0",deny:"0"})
            return reload
          }),"danger",{disabled:locked}))]
  })))
  actions.append(button(t("新增覆写","New override"),()=>overrideForm(page.load),"primary"))
  panel.append(page.view)
  await page.load()
}
