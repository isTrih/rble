import {
  api, badge, box, button, confirm, date, edit, el, expand, field, form, group, has,
  hint, input, jsonField, list, modal, number, object, run, secret, submit,
  select, t, table, title, toast, user,
} from "./ui.js"
import { grants } from "./wardrobe.js"

export async function invites(panel,actions) {
  const page=list("admin/invites","invites",(rows,reload)=>table([
    t("标签","Label"),t("使用次数","Uses"),t("到期时间","Expires"),t("状态","Status"),t("操作","Action"),
  ],rows.map(r=>{
    const expired=r.expiresAt && r.expiresAt*1000<=Date.now()
    const spent=r.used>=r.maxUses
    const state=r.revoked?t("已撤销","Revoked"):expired?t("已到期","Expired"):spent?t("已用完","Used up"):null
    return [r.label||"#"+r.id,r.used+" / "+r.maxUses,r.expiresAt?date(r.expiresAt):t("长期","No expiry"),
      badge(state??t("可使用","Active"),state?"":"good"),!state?button(t("撤销","Revoke"),()=>
        confirm(t("撤销邀请码","Revoke invitation"),(r.label||"#"+r.id)+t(" 将立即失效。"," will stop working immediately."),async()=>{
          await api("admin/invites/"+r.id+"/revoke","POST")
          return reload
        }),"danger"):"—"]
  })))
  actions.append(button(t("新建邀请","New invitation"),()=>edit(t("新建邀请","New invitation"),[
    field(t("标签","Label"),input("label","",{maxlength:50})),
    box("grid",field(t("可用次数","Uses"),number("max_uses",1,1,1000)),
      field(t("有效期（小时）","Hours valid"),number("hours",24,1,8760))),
  ],async v=>{
    const result=await api("admin/invites","POST",{label:v.label,max_uses:+v.max_uses,hours:+v.hours})
    return ()=>{secret(t("邀请码","Invitation code"),result.code,result.expiresAt);return page.load()}
  },t("生成","Generate")),"primary"))
  panel.append(page.view)
  await page.load()
}
export async function audit(panel) {
  const page=list("admin/audit","audit",rows=>table([
    t("时间","Time"),t("操作者 ID","Actor ID"),t("事件","Event"),t("目标 ID","Target ID"),t("结果","Result"),
  ],rows.map(r=>[date(r.at),r.actor??t("系统","System"),expand(r.action,hint(t("请求 ID ","Request ID ")+r.request_id)),r.target,
    badge(r.result,["success","ok"].includes(r.result)?"good":"") ])))
  panel.append(page.view)
  await page.load()
}
export async function sessions(panel,_,reload) {
  const data=await api("me/sessions")
  panel.append(table([t("设备","Device"),t("版本","Version"),t("登录时间","Signed in"),t("到期时间","Expires"),t("操作","Action")],
    data.sessions.map(r=>[r.platform==="web_admin"?t("网页管理台","Web console"):r.platform,
      r.app_version||"—",date(r.created_at),date(r.expires_at),r.current?badge(t("当前会话","Current"),"good"):
        button(t("撤销","Revoke"),()=>confirm(t("撤销会话","Revoke session"),
          t("该设备将退出登录并断开语音。","This device will sign out and disconnect from voice."),async()=>{
            await api("me/sessions/"+encodeURIComponent(r.id),"DELETE")
            return reload
          }),"danger")])))
}

async function connections(member) {
  const own = member.id===user().id
  const page=list(own?"me/connections":"admin/users/"+member.id+"/connections","connections", rows=>table([
    t("时间","Time"),t("来源","Source"),"IP",t("归属地","Location"),
  ],rows.map(r=>[date(r.at),r.source,r.ip,r.region])))
  const sheet=modal(t("连接记录","Connection history")+" · "+member.nickname,page.view,"sensitive wide")
  if(document.hidden) { sheet.close();return }
  await run(sheet, page.load)
}

async function assignRoles(member,reload) {
  const {roles}=await api("admin/roles")
  const actor=user()
  const ceiling=Math.max(...roles.filter(r=>actor.roles.includes(r.id)).map(r=>r.priority))
  const choices=roles.filter(r=>r.id!==1 &&
    (r.protected ? actor.role==="admin" : r.priority<ceiling && !(BigInt(r.permissions)&~BigInt(actor.permissions))))
  const content=box("stack")
  const sheet=modal(t("成员角色","Member roles")+" · "+member.nickname,content)
  content.append(table([t("角色","Role"),t("优先级","Priority"),t("操作","Action")],choices.map(r=>{
    const remove=member.roles?.includes(r.id)
    const operation=remove?t("移除","Remove"):t("授予","Grant")
    return [r.name,r.priority,button(operation,()=>confirm(operation+" · "+r.name,
      "@"+member.username+t(" 的现有会话和语音将断开。"," will be signed out on all devices, including voice."),async()=>{
        await api("admin/users/"+member.id+"/roles/"+r.id, remove?"DELETE":"PUT")
        return ()=>{sheet.close();return reload()}
      }),remove?"danger":"")]
  })))
}
function profile(member,reload) {
  edit(t("等级与经验","Level and experience")+" · "+member.nickname,[
    box("grid",field(t("等级","Level"),number("level",member.level,0,1_000_000)),
      field(t("经验","Experience"),number("xp",member.xp))),
    expand(t("扩展数据","Metadata"),jsonField("JSON","metadata",member.metadata)),
  ],async v=>{
    await api("admin/users/"+member.id,"PATCH",{level:+v.level,xp:+v.xp,metadata:object(v.metadata)})
    return reload
  })
}
async function moveVoice(row,reload) {
  const path="admin/users/"+row.id+"/voice-move"
  const {name,visit,destinations}=await api(path)
  if(!destinations.length) return toast(t("暂无可移入的语音频道。","No available destination."),true)
  edit(t("移动语音成员","Move voice member")+" · "+row.nickname,[
    hint(t("当前频道 · ","Current channel · ")+name),
    field(t("目标语音频道","Destination"),select("instance","",
      [["",t("选择频道","Choose a channel")],...destinations.map(r=>[r.instance,r.name])],{required:true})),
  ],async v=>{
    await api(path,"PUT",{visit,instance:v.instance})
    return ()=>{toast(t("成员已移入所选频道。","Member moved."));return reload()}
  },t("移动","Move"))
}
function accountActions(row,reload) {
  const action=(key,label,warning)=>button(label,()=>confirm(label+" · "+row.nickname,warning,async()=>{
    const result=await api("admin/users/"+row.id+"/"+key,"POST")
    return ()=>{
      if(result.resetCode) secret(t("一次性重置码","One-time reset code"),result.resetCode,result.expiresAt)
      return reload()
    }
  }),key==="enable"?"":"danger")
  const disconnect=t("所有已登录设备、语音和消息连接将被断开。","All sessions, voice and messaging connections will close.")
  const mute=row.voice_muted?t("解除禁麦","Lift server mute"):t("全服禁麦","Server mute")
  const voice=row.can_voice_mute&&button(mute,()=>confirm(mute+" · "+row.nickname,
    t("保留通话和收听，解除限制不会打开成员主动关闭的麦克风。","Listening remains active. Lifting this restriction preserves the member’s own mute."),async()=>{
      await api("admin/users/"+row.id+"/voice-mute","PUT",{muted:!row.voice_muted})
      return reload
    }))
  return row.disabled ? action("enable",t("启用账号","Enable"),t("该成员可再次登录。","This member will be able to sign in again.")):
    group(row.can_voice_mute&&row.voice_online&&button(t("移动语音频道","Move voice"),()=>moveVoice(row,reload)),voice,action("signout",t("强制下线","Sign out everywhere"),disconnect),
      action("reset",t("重置密码","Reset password"),t("原密码立即失效，所有设备下线。请在 15 分钟内安全交付一次性重置码。","This invalidates the password and all sessions. Deliver the reset code securely within 15 minutes.")),
      action("disable",t("禁用账号","Disable"),disconnect))
}
function memberSheet(r,refresh) {
  const self=r.id===user().id
  const sheetBody=box("stack")
  const sheet=modal(r.nickname,sheetBody,"wide")
  const reload=()=>{sheet.close();return refresh()}
  sheetBody.append(group(hint("@"+r.username),hint("ID "+r.id),badge("Lv. "+r.level),badge(r.xp+" XP")),
    box("bio",r.bio||""),group(
      !self&&has(2)&&button(t("等级与经验","Level and experience"),()=>profile(r,reload)),
      !self&&has(4)&&button(t("成员角色","Member roles"),()=>assignRoles(r,reload)),
      has(6)&&button(t("发放与回收","Manage grants"),()=>grants(r)),
      (has(18)||self)&&button(t("连接记录","Connection history"),()=>connections(r)) ))
  if(r.devices) sheetBody.append(title(t("登录设备","Signed-in devices")),
    table([t("平台","Platform"),t("版本","App"),t("图标库","Icons"),t("上次活跃","Last seen")],
      r.devices.map(d=>[d.platform==="web_admin"?t("网页管理台","Web console"):d.platform,
        d.app_version||"—",d.icon_pack_version,date(d.last_seen)])))
  if(!self && has(2)) sheetBody.append(title(t("账号安全","Account security")), accountActions(r,reload))
}
// Delegates may have a narrow grant permission without directory access.
function targetById() {
  const target=number("user_id","",1_000_000_000,1_999_999_999)
  return form(v=>{
    const row={id:+v.user_id,nickname:"ID "+v.user_id,username:v.user_id}
    const content=box("stack")
    const sheet=modal(row.nickname,content)
    const reload=()=>sheet.close()
    if (has(6)) content.append(button(t("发放与回收","Manage grants"),()=>grants(row)))
    if (has(4)) content.append(button(t("授予角色","Grant role"),()=>assignRoles(row,reload)))
    if (has(2)) content.append(accountActions(row,reload))
  },group(field(t("成员 ID","Member ID"),target),submit(t("打开","Open"))))
}
async function batchRoles(selected,reload) {
  const {roles}=await api("admin/roles")
  const controls=roles.filter(r=>!r.protected&&r.can_edit_permissions)
  if(!controls.length)return toast(t("没有可管理的自建用户组。","No editable custom roles."),true)
  const users=Array.from(selected.keys())
  edit(t("批量管理用户组","Bulk edit roles")+" · "+users.length,[
    expand(t("已选成员","Selected members"),...Array.from(selected.values(),v=>el("p",{},v))),
    ...controls.map(r=>field(r.name,select("r"+r.id,"",[["",t("保持不变","Keep")],["add",t("加入组","Add")],["remove",t("移出组","Remove")]]))),
    hint(t("只让分组发生变化的成员重新登录，通话也会断开。","Changed memberships require signing in again and disconnect active calls.")),
  ],async v=>{
    const ids=op=>controls.filter(r=>v["r"+r.id]===op).map(r=>r.id)
    const result=await api("admin/roles/batch","POST",{users,add:ids("add"),remove:ids("remove")})
    return ()=>{selected.clear();toast(t("已调整成员数 · ","Members updated · ")+result.affected);return reload()}
  },t("应用更改","Apply changes"))
}
export async function members(panel,actions) {
  if(!has(1)) {panel.append(targetById());return}
  const state=value=>value==null?badge(t("未知","Unknown")):value?
    badge(t("在线","Online"),"good"):hint(t("离线","Offline"))
  const selected=new Map()
  const bulk=button("",()=>batchRoles(selected,()=>{update();return page.load()}),"primary")
  const clear=button(t("取消选择","Clear"),()=>{selected.clear();update();return page.load()})
  function update(){
    bulk.textContent=t("批量管理用户组","Bulk edit roles")+" · "+selected.size
    bulk.disabled=!selected.size
    clear.hidden=!selected.size
  }
  if(has(4)){actions.append(clear,bulk);update()}
  const choose=r=>has(4)&&r.can_assign_roles&&input("member",r.id,{type:"checkbox",
    "aria-label":t("选择成员 ","Select ")+r.nickname,checked:selected.has(r.id),onchange:e=>{
      if(e.target.checked&&selected.size>=100){e.target.checked=false;return toast(t("一次最多选 100 人。","Select up to 100 members."),true)}
      if(e.target.checked)selected.set(r.id,r.nickname+" · "+r.id)
      else selected.delete(r.id)
      update()
    }})
  const page=list("admin/users","users",(rows,reload)=>table([
    t("成员","Member"),t("等级","Level"),t("语音","Voice"),t("实时连接","WebSocket"),
    t("上次登录","Last sign-in"),t("操作","Action"),
  ],rows.map(r=>[
    group(choose(r),box("avatar",Array.from(r.nickname)[0]),box("name",el("strong",{},r.nickname),hint("@"+r.username+" · "+r.id))),
    "Lv. "+r.level,r.disabled?badge(t("已禁用","Disabled"),"bad"):state(r.voice_online),state(r.ws_online),
    date(r.lastLoginAt),button(t("详情","Details"),()=>memberSheet(r,reload),"",{"aria-label":t("详情 · ","Details · ")+r.nickname}),
  ]),t("没有匹配的成员","No matching members")),{search:true})
  panel.append(page.view)
  await page.load()
}
