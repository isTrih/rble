import {
  api, badge, box, button, confirm, date, edit, el, expand, field, group, has, hint,
  input, jsonField, modal, number, object, select, t, table, title, toast, tools, user,
} from "./ui.js"

const grid = (...nodes)=>box("grid",...nodes)
const kinds = ()=>[
  ["global",t("全员","Everyone")],["level",t("等级区间","Level range")],
  ["role",t("角色","Role")],["group",t("成员组","Member group")],
  ["platform",t("平台与版本","Platform and version")],
  ["user",t("单个成员","Member")],["device",t("单个设备","Device")],
]
const names = ()=>({
  welcome:t("欢迎语","Welcome"),font:t("字体","Font"),colors:t("配色","Colors"),
  background:t("背景","Background"),splash:t("启动页","Splash"),icon:t("图标","Icon"),
  shortcuts:t("快捷入口","Shortcuts"),features:t("显示选项","Display options"),
})
function localTime(seconds) {
  if (!seconds) return ""
  const time=new Date(seconds*1000)
  return new Date(time.getTime()-time.getTimezoneOffset()*60_000).toISOString().slice(0,19)
}
const clock = (label,name,time)=>field(label,input(name,localTime(time),{type:"datetime-local",step:1}))
function unix(value) {
  if(!value)return null
  const seconds=Date.parse(value)/1000
  if(!Number.isSafeInteger(seconds)||seconds<=0) throw Error("invalid_config")
  return seconds
}
const member = (value=user().id)=>field(t("成员 ID","Member ID"),number("account",value,1000000000,1999999999))
function targetFields(kind,v){
  switch(kind) {
    case "level":return grid(field(t("最低等级","Minimum"),number("min",v.min??1)),
      field(t("最高等级","Maximum"),number("max",v.max??99)))
    case "role":return field(t("角色 ID","Role ID"),number("role",v.role??1,1))
    case "group":return field(t("成员 ID 列表","Member IDs"),input("members",v.members?.join(", ")??"",{required:true}),
      t("用逗号或空格分隔。","Separate IDs with spaces or commas."))
    case "platform":return grid(field(t("平台","Platform"),select("platform",v.platform??"windows",
      [["windows","Windows"],["macos","Mac"],["ios","iOS"],["android","Android"]])),
      field(t("版本范围","Versions"),input("version",v.version??"",{placeholder:">=0.1.0, <1.0.0",maxlength:96}),
        t("使用 SemVer 范围，留空匹配全部版本。","Use SemVer. Leave empty for any version.")))
    case "user":return member(v.account)
    case "device":return grid(member(v.account),field(t("设备 ID","Device ID"),
      input("device_id",v.device_id??"",{required:true, maxlength:96,pattern:"[A-Za-z0-9_.\\-]+"})))
    default:return null
  }
}
function target(v) {
  const kind=v.kind
  switch(kind) {
    case "level":return {kind,min:Number(v.min),max:Number(v.max)}
    case "role":return {kind,role:Number(v.role)}
    case "group":return {kind,members:v.members.trim().split(/[\s,，]+/u).map(Number)}
    case "platform":return {kind,platform:v.platform,version:v.version.trim()||null}
    case "user":return {kind,account:Number(v.account)}
    case "device":return {kind,account:Number(v.account),device_id:v.device_id}
    default:return {kind}
  }
}
function ruleEditor(rules,row,refresh){
  const r=row??{id:"",target:{kind:"global"},rollout:10000,priority:0,settings:{}}
  const audience=select("kind",r.target.kind,kinds())
  const detail=box("stack")
  const show=()=>{
    const fields=targetFields(audience.value,r.target)
    detail.replaceChildren(...(fields?[fields]:[]))
    detail.hidden=!fields
  }
  show()
  audience.addEventListener("change",show)
  const {welcome,colors,font,features,...other}=r.settings
  const inherit=t("继承","Inherit")
  const reset=t("恢复默认","Use default")
  const versions=new Map([["default",1],["mint",2],["sunset",2]])
  const icon=other.icon
  const simple=icon && versions.has(icon.preset_icon_id)
    && icon.min_icon_pack_version===versions.get(icon.preset_icon_id) && Object.keys(icon).length===2
  if(simple)delete other.icon
  const tri=(label,name,value)=>field(label,select(name,value===undefined?"":String(value),
    [["",inherit],["true",t("显示","Show")],["false",t("隐藏","Hide")],["null",reset]]))
  const textValue = value=>value===null?"-":value??""
  const color=(label,name,value)=>field(label,input(name,textValue(value),
    {maxlength:7,pattern:"(#[0-9A-Fa-f]{6}|-)",placeholder:"#4050C0"}),t("留空继承，减号恢复默认。","Leave empty to inherit. A dash resets the color."))
  const fields=box("stack",
    grid(field(t("规则标识","Rule ID"),input("rule",r.id,{required:true,maxlength:48,placeholder:"weekend",pattern:"[A-Za-z0-9_.\\-]+"}),
        t("使用字母、数字、点、下划线或连字符。修改标识会重新划分灰度。","Use letters, digits, dots, underscores or dashes. Renaming changes the rollout cohort.")),
      field(t("生效对象","Applies to"),audience)),detail,
    grid(field(t("层内优先级","Priority"),number("priority",r.priority,-32768,32767),t("同层数值越大越晚应用。","Higher values apply last within the same tier.")),
      field(t("灰度比例 (%)","Rollout (%)"),input("rollout",r.rollout/100,{type:"number",min:0,max:100,step:0.01,required:true}))),
    grid(clock(t("本地开始时间","Start locally"),"start",r.starts_at),clock(t("本地结束时间","End locally"),"end",r.ends_at)),
    grid(field(names().welcome,input("welcome",welcome??"",{maxlength:120})),
      field(t("应用图标","App icon"),select("preset",simple?icon.preset_icon_id:"",
        [["",t("继承或高级设置","Inherit or advanced")],["default",t("经典","Classic")],
         ["mint",t("薄荷","Mint")],["sunset",t("落日","Sunset")]]))),
    grid(color(t("主题色","Accent"),"accent",colors?.accent),color(t("浅色底","Tint"),"tint",colors?.tint)),
    grid(field(names().font,select("font",font===null?"reset":font??"",
      [["",inherit],["system",t("系统","System")],["rounded",t("圆体","Rounded")],["mono",t("等宽","Monospace")],["reset",reset]])),
      tri(t("成员网络状态","Member quality"),"quality",features?.member_quality)),
    grid(tri(t("展示欢迎语","Show welcome"),"show",features?.welcome),tri(t("动态装饰","Animations"),"motion",features?.animations)),
    expand(t("图标、背景与快捷入口","Icons, visuals and shortcuts"),
      jsonField("JSON","other",other),
      hint('{"icon":{"preset_icon_id":"default","min_icon_pack_version":1},"shortcuts":["files","sound"]}')))
  edit(row?t("编辑规则","Edit rule"):t("添加规则","Add rule"),fields,v=>{
    if(rules.some(x=>x!==row&&x.id===v.rule))throw Error("invalid_config")
    const settings=object(v.other)
    if(Object.keys(settings).some(k=>!["icon","shortcuts","background","splash"].includes(k))) throw Error("invalid_config")
    if(v.preset){
      if(settings.icon!==undefined || !versions.has(v.preset))throw Error("invalid_config")
      settings.icon={preset_icon_id:v.preset,min_icon_pack_version:versions.get(v.preset)}
    }
    if(v.welcome || welcome==="")settings.welcome=v.welcome
    else if(welcome===null)settings.welcome=null
    if(v.font)settings.font=v.font==="reset"?null:v.font
    const palette={}
    for(const k of ["accent","tint"])if(v[k])palette[k]=v[k]==="-"?null:v[k]
    if(Object.keys(palette).length)settings.colors=palette
    else if(colors===null)settings.colors=null
    const flags={}
    for(const [k,f] of [["member_quality","quality"],["welcome","show"],["animations","motion"]])if(v[f])flags[k]=JSON.parse(v[f])
    if(Object.keys(flags).length)settings.features=flags
    else if(features===null)settings.features=null
    const entry={id:v.rule,target:target(v),priority:Number(v.priority),rollout:Math.round(Number(v.rollout)*100),
      starts_at:unix(v.start),ends_at:unix(v.end),settings}
    if(entry.starts_at&&entry.ends_at&&entry.starts_at>=entry.ends_at)throw Error("invalid_config")
    if(row)rules.splice(rules.indexOf(row),1,entry)
    else rules.push(entry)
    refresh()
  },t("保存到草稿","Save draft")).classList.add("wide")
}

async function preview(rules){
  const session=await api("me/sessions")
  const options=rows=>rows.map(d=>[d.device_id,[d.platform,d.app_version,d.device_id].filter(Boolean).join(" · ")])
  const devices=select("device",session.sessions.find(s=>s.current)?.device_id,options(session.sessions),{required:true})
  const who=number("account",user().id,1000000000,1999999999)
  who.readOnly=!(has(1)&&has(2))
  const load=button(t("查找设备","Find devices"),async()=>{
    const account=Number(who.value)
    const list=account===user().id?session.sessions:
      (await api("admin/users?q="+account)).users.find(u=>u.id===account)?.devices??[]
    if(Number(who.value)!==account)return
    devices.replaceChildren(...options(list).map(([value,label])=>el("option",{value},label)))
    if(!list.length)throw Error("not_found")
  })
  who.oninput=()=>devices.replaceChildren()
  const contents=box("stack",group(field(t("成员 ID","Member ID"),who),load),
    field(t("设备","Device"),devices),clock(t("模拟时间","Preview time"),"at",null))
  edit(t("预览草稿","Preview draft"),contents, async v=>{
    const data=await api("admin/config/preview","POST",{rules,account:Number(v.account),device_id:v.device,at:unix(v.at)})
    const s=data.snapshot
    return ()=>modal(t("设备预览","Device preview"),box("stack",
      hint(date(data.at)),group(...data.matched.map(x=>badge(x))),
      s.settings.welcome && s.settings.features?.welcome!==false && el("p",{},s.settings.welcome),
      s.icon_update_required && badge(t("需要更新图标库","Icon update needed")),
      s.next_change && hint(t("下次变化 ","Next change ")+date(s.next_change)),
      el("pre",{},JSON.stringify(s.settings,(_,x)=>x===null?undefined:x,2))))
  },t("查看结果","See result"))
}
function targetLabel(v) {
  const title=kinds().find(([id])=>id===v.kind)?.[1]??""
  switch(v.kind){
    case "global":return title
    case "level":return title+" "+v.min+"–"+v.max
    case "platform":return [v.platform,v.version].filter(Boolean).join(" ")
    case "group":return title+" · "+v.members.length
    case "role":return title+" · "+v.role
    case "device":return title+" · "+v.account+" / "+v.device_id
    case "user":return title+" · "+v.account
  }
}

export async function config(panel,actions,reload) {
  const saved=await api("admin/config")
  const rules=structuredClone(saved.rules)
  const list=box("stack")
  const changed=()=>JSON.stringify(saved.rules)!==JSON.stringify(rules)
  const publish=button(t("发布配置","Publish"),()=>edit(t("发布配置","Publish"),
    el("p",{},t("立即向在线设备推送这份草稿？","Push the draft to connected devices now?")),
    async()=>{
      await api("admin/config","PUT",{expected_revision:saved.revision,rules})
      toast(t("已发布","Published"))
      return reload
    },t("确认发布","Publish now")),"primary")
  function draw(){
    publish.disabled=!changed()
    const labels=names()
    list.replaceChildren(tools(badge(t("当前版本 ","Revision ")+saved.revision),
      changed()&&badge(t("未发布","Draft")),button(t("添加规则","Add rule"),()=>ruleEditor(rules,null,draw)),
      button(t("预览草稿","Preview draft"),()=>preview(rules)),publish),
      table([t("规则","Rule"),t("生效对象","Audience"),t("灰度","Rollout"),t("设置","Settings"),t("操作","Actions")],
        rules.map(r=>[r.id,targetLabel(r.target),r.rollout/100+"%",
          Object.keys(r.settings).map(k=>labels[k]).join(" · "),
          group(button(t("编辑","Edit"),()=>ruleEditor(rules,r,draw)),
            button(t("移除","Remove"),()=>{rules.splice(rules.indexOf(r),1);draw()},"danger"))])),
      title(t("发布历史","History")),
      table([t("版本","Revision"),t("发布时间","Published"),t("发布人","Publisher"),t("操作","Actions")],
        [...saved.history,{revision:0}].map(h=>[h.revision,h.revision?date(h.published_at):t("内置默认","Built-in defaults"),h.actor,
          h.revision===saved.revision?badge(t("当前","Current"),"good"):button(t("恢复","Restore"),()=>confirm(
            t("恢复配置","Restore configuration"),t("丢弃本地草稿，重新发布版本 ","Discard the draft and republish revision ")+h.revision+"?",
            async()=>{await api("admin/config/rollback","POST",{expected_revision:saved.revision,revision:h.revision});return reload}))])))
  }
  draw()
  panel.append(list)
}
