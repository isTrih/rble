import {
  api,badge,box,button,confirm,date,edit,el,expand,field,group,has,hint,input,
  jsonField,modal,number,object,secret,t,table,user,
} from "./ui.js"

const names = {
  "account.registered":["成员注册","Member registered"],
  "profile.level_changed":["等级变化","Level changed"],
  "cosmetics.granted":["发放装扮","Cosmetic granted"],
  "cosmetics.revoked":["回收装扮","Cosmetic revoked"],
  "cosmetics.expired":["装扮到期","Cosmetic expired"],
  "cosmetics.equipped":["更改佩戴","Equipment changed"],
  "voice.joined":["加入语音","Joined voice"],
  "voice.left":["离开语音","Left voice"],
  "voice.channel_changed":["语音频道变化","Voice channel changed"],
  "voice.duration_recorded":["频道通话时长","Channel voice duration"],
  "message.sent":["发送消息","Message sent"],
  "message.replied":["回复消息","Reply sent"],
  "message.edited":["编辑消息","Message edited"],
  "message.withdrawn":["撤回消息","Message withdrawn"],
  "message.pinned":["置顶消息","Message pinned"],
  "message.unpinned":["取消置顶","Message unpinned"],
  "topic.created":["新话题","Topic created"],
  "topic.updated":["更新话题","Topic updated"],
  "file.added":["新增文件","File added"],
  "file.removed":["移除文件","File removed"],
  "config.changed":["云控变更","Config changed"],
  "release.changed":["发布变更","Release changed"],
  read_text:["读取消息正文","Read message text"],
  send_messages:["发送消息","Send messages"],
  send_cards:["发送通知卡片","Send notification cards"],
  key_value:["读写插件存储","Read and write plugin storage"],
  profile:["修改等级和经验","Manage levels and XP"],
  metadata:["读写专属成员数据","Manage plugin member data"],
  roles:["授予和回收角色","Grant and revoke roles"],
  cosmetics:["发放和回收装扮","Grant and revoke cosmetics"],
  check_custom_permission:["检查自定义权限","Check custom permissions"],
  before_message_send:["审核消息","Review messages"],
  resolve_client_config:["调整客户端云控","Customize client configuration"],
}
const label=key=>Object.hasOwn(names,key)?t(...names[key]):key
const roomLabel=room=>(room.name||t("频道","Channel"))+" · #"+room.id
const describe=(item,options)=>box("stack",...[
  [t("频道","Channels"),item.scope.channels.map(key=>{
    const room=options.channels.find(c=>c.instance===key)
    return room?roomLabel(room):t("已失效的频道","Unavailable channel")
  })],
  [t("订阅事件","Events"),item.scope.events.map(label)],
  [t("能力","Capabilities"),item.scope.capabilities.map(label)],
  [t("同步钩子","Hooks"),item.manifest?.hooks.map(label)],
].filter(([,values])=>values?.length).map(([title,values])=>box("name",hint(title),values.join(" · "))))
const heading=item=>box("name",el("strong",{},item.name),hint("#"+item.id+" · r"+item.revision))
const choices=(caption,group,keys,selected=[],format=label)=>el("fieldset",{},el("legend",{},caption),
  keys.length?box("grid options",keys.map(key=>el("label",{class:"choice",title:key},
    input(group,key,{type:"checkbox",checked:selected.includes(key)}),format(key)))):hint(t("暂无可选项","Nothing available")))
function scopes(options,item,plugin=false) {
  const powers=["read_text","send_messages","send_cards"]
  if(plugin) {
    powers.push("key_value")
    if(has(2)) powers.push("profile","metadata")
    if(has(4)) powers.push("roles")
    if(has(6)) powers.push("cosmetics")
  }
  return [
    choices(t("授权频道","Channels"),"channels",options.channels.map(c=>c.instance),item?.scope.channels,
      key=>roomLabel(options.channels.find(c=>c.instance===key))),
    choices(t("订阅事件","Events"),"events",options.events,item?.scope.events),
    choices(t("额外能力","Capabilities"),"capabilities",powers,item?.scope.capabilities),
  ]
}
function readScope(data) {
  const channels=data.getAll("channels"),events=data.getAll("events"),capabilities=data.getAll("capabilities")
  if(channels.length>32 || capabilities.includes("send_cards")&&!capabilities.includes("send_messages"))
    throw new Error("invalid_extension_scope")
  return {channels,events,capabilities}
}
const days=()=>field(t("有效天数","Valid for (days)"),number("valid_days",30,1,365))
const name=item=>field(t("名称","Name"),input("name",item?.name??"",{required:true,maxlength:32,readonly:!!item}))
const refreshAfterIssue=(result,reload)=>async()=>{
  secret(t("机器人令牌","Bot token"),result.token,result.expires_at)
  await reload()
}
function newBot(options,reload) {
  edit(t("新建机器人","New bot"),[
    box("grid",name(),days()),...scopes(options),
  ],async(v,node)=>{
    const scope=readScope(new FormData(node))
    const result=await api("admin/bots","POST",{name:v.name.trim(),valid_days:+v.valid_days,scope})
    return refreshAfterIssue(result,reload)
  },t("生成令牌","Issue token")).classList.add("wide")
}
export async function bots(panel,actions,reload) {
  const [options,{items}]=await Promise.all([api("admin/extensions"),api("admin/bots")])
  actions.append(button(t("新建机器人","New bot"),()=>newBot(options,reload),"primary"))
  panel.append(table([t("机器人","Bot"),t("授权范围","Access"),t("有效期","Expiry"),t("最后访问","Last activity"),t("操作","Actions")],
    items.map(item=>{
      const path="admin/bots/"+item.id
      const rotate=()=>edit(t("轮换令牌","Rotate token"),[
        el("p",{},t("旧令牌会立即失效，现有连接将断开。","This invalidates the old token and disconnects the bot.")),
        describe(item,options),days()
      ],async v=>refreshAfterIssue(await api(path+"/rotate","POST",{valid_days:+v.valid_days,revision:item.revision}),reload),
        t("确认轮换","Rotate now"),"danger primary")
      const remove=()=>confirm(t("撤销机器人","Revoke bot"),item.name,async()=>{await api(path,"DELETE");return reload})
      return [heading(item),expand(t("查看范围","Review access"),describe(item,options)),
        box("name",date(item.expires_at),item.expires_at*1000<=Date.now()&&badge(t("已过期","Expired"),"bad")),
        date(item.last_used),group(button(t("轮换","Rotate"),rotate),button(t("撤销","Revoke"),remove,"danger"))]
    }),t("还没有机器人","No bots yet")))
}

function allowlist(label,key,values=[]) {
  return field(label,input(key,values.join(", "),{inputmode:"text",placeholder:t("用逗号分隔 ID","Comma-separated IDs")}))
}
function parseIds(s) {
  if(!s?.trim()) return []
  const ids=s.trim().split(/[,，\s]+/).map(Number)
  if(ids.some(n=>!Number.isSafeInteger(n)||n<1)) throw new Error("invalid_manifest")
  return ids
}
async function encoded(file) {
  if(file.size>1024*1024 || file.size<8) throw new Error("plugin_invalid")
  const bytes=new Uint8Array(await file.arrayBuffer())
  const sha256=Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256",bytes)),b=>b.toString(16).padStart(2,"0")).join("")
  let binary=""
  for(let i=0;i<bytes.length;i+=8192) binary+=String.fromCharCode(...bytes.subarray(i,i+8192))
  return {sha256,module:btoa(binary)}
}
function editor(options,reload,item) {
  const prev=item?.manifest
  const file=input("wasm","",{type:"file",accept:".wasm",required:!item})
  const hooks=[]
  if(has(13)) hooks.push("check_custom_permission","before_message_send")
  if(has(14)) hooks.push("resolve_client_config")
  const dialog=edit(item?t("更改插件","Edit plugin"):t("安装插件","Install plugin"),[
    box("grid",name(item),field(t("版本号","Version"),input("version",prev?.version??"1.0.0",{required:true,maxlength:48}))),
    field(item?t("替换模块（可选）","Replace module (optional)"):t("WASM 模块","WASM module"),file,t("仅限 ABI 1，最大 1 MiB。","ABI 1, up to 1 MiB.")),
    ...scopes(options,item,true),
    choices(t("同步钩子","Hooks"),"hooks",hooks,prev?.hooks),
    box("grid",has(4)&&allowlist(t("角色白名单","Allowed roles"),"roles",prev?.roles),
      has(6)&&allowlist(t("装扮白名单","Allowed cosmetics"),"cosmetics",prev?.cosmetics)),
    jsonField(t("插件配置 · 勿填密钥","Configuration · Keep secrets out"),"config",prev?.config??{}),
  ],async (values,node)=>{
    const data=new FormData(node), scope=readScope(data)
    const manifest={abi:1,version:values.version.trim(),scope,hooks:data.getAll("hooks"),
      roles:parseIds(values.roles),cosmetics:parseIds(values.cosmetics),config:object(values.config)}
    const binary=file.files[0]?await encoded(file.files[0]):{sha256:prev?.sha256}
    manifest.sha256=binary.sha256
    if(!dialog.open) return
    // A second explicit review includes the digest of the exact bytes to upload.
    const body={name:values.name.trim(),revision:item?.revision??0,manifest,module:binary.module}
    edit(t("核对授权","Review permissions"),[
      el("strong",{},body.name+" · v"+manifest.version),describe({manifest,scope},options),
      manifest.roles.length?hint(t("角色 ","Roles ")+manifest.roles.join(", ")):null,
      manifest.cosmetics.length?hint(t("装扮 ","Cosmetics ")+manifest.cosmetics.join(", ")):null,
      box("name",hint("SHA-256"),el("small",{class:"code"},manifest.sha256))
    ],async()=>{
      await api("admin/plugins"+(item?"/"+item.id:""),item?"PUT":"POST",body)
      dialog.close()
      return reload
    },t("确认启用","Activate"))
    // Keep the editor available when the review is cancelled.
    return false
  },t("核对授权","Review permissions"))
  dialog.classList.add("wide")
}
function diagnostics(item) {
  const {status,errors,manifest}=item
  modal(item.name,box("stack",
    table([t("指标","Metric"),t("数值","Value")],[
      [t("调用次数","Calls"),status.calls],[t("最近耗时","Last call"),status.last_us==null?"—":status.last_us+" µs"],
      [t("最近消耗","Last fuel"),status.last_fuel??"—"],[t("模块大小","Module size"),status.bytes+" B"],
      ["SHA-256",el("small",{class:"code"},manifest.sha256)],
    ]),
    table([t("时间","Time"),t("修订","Revision"),t("错误码","Error code")],
      errors.map(r=>[date(r.at),"r"+r.revision,r.code]),t("暂无错误","No errors"))))
}
export async function plugins(panel,actions,reload) {
  const [options,{items}]=await Promise.all([api("admin/extensions"),api("admin/plugins")])
  actions.append(button(t("安装插件","Install plugin"),()=>editor(options,reload),"primary"))
  panel.append(table([t("插件","Plugin"),t("状态","Status"),t("最后调用","Last call"),t("操作","Actions")],
    items.map(item=>{
      const change=(action,label)=>button(label,()=>confirm(label,item.name,async()=>{
        await api("admin/plugins/"+item.id+"/"+action,"POST",{revision:item.revision})
        return reload
      }),action==="uninstall"?"danger":"")
      const state=!item.enabled?badge(t("已停用","Disabled")):item.status.tripped?
        badge(t("已熔断","Suspended"),"bad"):badge(t("运行中","Active"),"good")
      return [box("name",heading(item),hint("v"+item.manifest.version),
        expand(t("查看范围","Review access"),describe(item,options))),
        box("name",state,item.enabled&&item.status.last_error&&hint(item.status.last_error)),
        box("name",date(item.last_used),hint(item.status.calls+t(" 次调用"," calls"))),
        group(button(t("诊断","Diagnostics"),()=>diagnostics(item)),
          item.sponsor===user().id&&button(t("编辑","Edit"),()=>editor(options,reload,item)),
          item.enabled&&change("reload",t("重载","Reload")),
          item.enabled?change("disable",t("停用","Disable")):change("enable",t("启用","Enable")),
          change("uninstall",t("卸载","Uninstall")))]
    }),t("还没有安装插件","No plugins installed")))
}
