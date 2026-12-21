import {
  alert, api, box, button, el, endSession, errorText, events, field, form, table,
  group, has, hint, input, startSession, submit, switchLanguage, t, toast, user,
} from "./ui.js"
import { audit, invites, members, sessions } from "./people.js"
import { roles, overrides } from "./access.js"
import { rooms } from "./rooms.js"
import { wardrobe, roleGrants } from "./wardrobe.js"
import { media } from "./media.js"
import { releases } from "./releases.js"
import { config } from "./config.js"
import { bots, plugins } from "./extensions.js"

const app = document.getElementById("app")
const name = () => t("管理台","Administration")
const brand = () => box("brand",el("img",{src:"rble.svg",width:43,height:43,alt:""}),
  el("strong",{},"Rble"),el("span",{},name()))
const lang = () => button(t("English","简体中文"),()=>{switchLanguage(); render()},"quiet",{lang:t("en","zh-CN")})
const about = () => box("about",el("a",{
  href:"https://github.com/isTrih/rble", rel:"noopener noreferrer", target:"_blank",
},"三氢 @istrih"),hint(t("IP 归属地数据由纯真 CZ88 提供","IP location data by CZ88")))

function login(reason) {
  const account = input("username","",{autocomplete:"username",autocapitalize:"none",spellcheck:"false",required:true,maxlength:64})
  const password = input("password","",{type:"password",autocomplete:"current-password",required:true,maxlength:256})
  const error = alert()
  if (reason) error.textContent=errorText(reason)
  const toggle = lang()
  const signIn = form(async(values,node)=>{
    password.value=""
    toggle.disabled=true
    try {
      const data = await api("login","POST",{
        username:values.username.trim(), password:values.password, admin_console:true,
      })
      if (!node.isConnected) return
      startSession(data)
      render()
    } finally {
      toggle.disabled=false
    }
  },field(t("用户名","Username"),account),field(t("密码","Password"),password),
    error,submit(t("登录","Sign in")))
  app.replaceChildren(el("main",{class:"login"},
    box("login-top",toggle),
    box("login-body",el("img",{src:"rble.svg",alt:"",width:92,height:92}),
      el("h1",{},"Rble ",name()),signIn),
    el("footer",{},el("details",{},el("summary",{},t("关于 Rble","About Rble")),about()))))
}
async function logout() {
  try { await api("logout","POST") }
  catch(e) {
    if(e.message==="cancelled") return
    toast(t("本机已退出，服务器会话可能尚未撤销。","Signed out locally. Server revocation was not confirmed."),true)
  }
  endSession()
}
let current, pageNumber=0
async function openPage(page,nav,content) {
  const serial=++pageNumber
  current=page[0]
  for (const tab of nav.children) {
    if(tab.dataset.section===current) tab.setAttribute("aria-current","page")
    else tab.removeAttribute("aria-current")
  }
  const [,label,build]=page
  document.title=label+" · Rble"
  const panel = box("content")
  const actions=group()
  const refresh=button(t("刷新","Refresh"),()=>openPage(page,nav,content),"quiet")
  content.replaceChildren(box("heading",el("h1",{},label),group(refresh,actions)),panel)
  content.scrollTop=0
  panel.setAttribute("aria-busy","true")
  try {
    await build(panel,actions,()=>openPage(page,nav,content))
  } catch (e) {
    if (serial===pageNumber && e.message!=="cancelled") panel.replaceChildren(box("empty",errorText(e.message)))
  } finally {
    panel.removeAttribute("aria-busy")
  }
}
async function statusPage(panel) {
  const s=await api("admin/status")
  const age = Math.floor(s.uptime_seconds/60)
  panel.append(table([t("服务","Service"),t("当前状态","Status")],[
    [t("账号服务","Identity"),s.version+" · "+age+t(" 分钟"," min")],
    [t("语音服务","Voice"),s.voice_online ? t("在线","Online") : t("未收到近期心跳","No recent heartbeat")],
    [t("通话成员","In voice"),s.voice_members??"—"],
    [t("消息在线","Connected to messaging"),s.messaging_members],
    [t("有效账号","Active accounts"),s.members],
    [t("语音频道","Voice channels"),s.voice_channels],
    [t("文字论坛","Forums"),s.forums],
    [t("待处理频道任务","Pending channel jobs"),s.pending_jobs],
    [t("媒体存储","Media storage"),s.media_configured?t("已配置","Configured"):t("未配置","Not configured")],
    [t("归属地数据库","Location database"),s.region_version??"—"],
    [t("数据结构版本","Schema version"),s.schema],
    [t("采样时间","Sample time"),new Date(s.observed_at*1000).toLocaleString()]
  ]))
}
function dashboard() {
  const pages=[
    ["members",t("成员","Members"),members,has(1)||has(2)||has(6)||has(4)],
    ["invites",t("邀请码","Invitations"),invites,has(3)],
    ["channels",t("语音频道","Voice channels"),rooms,has(19)],
    ["roles",t("角色","Roles"),roles,has(4)],
    ["overrides",t("权限覆写","Overrides"),overrides,has(4)],
    ["cosmetics",t("装扮库","Cosmetics"),wardrobe,has(5)],
    ["role-grants",t("用户组装扮","Role cosmetics"),roleGrants,has(6)],
    ["media",t("媒体存储","Media storage"),media,has(21)],
    ["config",t("客户端云控","Client configuration"),config,has(14)],
    ["releases",t("版本分发","Releases"),releases,has(15)],
    ["plugins",t("插件","Plugins"),plugins,has(16)],
    ["bots",t("机器人","Bots"),bots,has(17)],
    ["status",t("运行状态","Service status"),statusPage,has(22)],
    ["audit",t("操作审计","Audit log"),audit,has(7)],
    ["sessions",t("我的会话","My sessions"),sessions,true],
  ].filter(item=>item[3])
  const content=el("main",{id:"main"})
  const nav=el("nav",{"aria-label":name()},pages.map(page=>
    button(page[1],()=>openPage(page,nav,content),"tab",{"data-section":page[0]})))
  const account=box("account",box("avatar",Array.from(user().nickname)[0] || "R"),
    box("name",el("strong",{},user().nickname),hint("@"+user().username)))
  app.replaceChildren(el("a",{href:"#main",class:"skip"},t("跳到内容","Skip to content")),
    el("header",{},brand(),group(lang(),account,button(t("退出","Sign out"),logout))),
    box("shell",el("aside",{},nav,el("details",{},el("summary",{},t("关于 Rble","About Rble")),about())),content))
  openPage(pages.find(p=>p[0]===current)??pages[0],nav,content)
}
function render(reason) {
  document.documentElement.lang=t("zh-CN","en")
  document.title="Rble · "+name()
  if (user()) dashboard()
  else login(reason)
}
events.addEventListener("signedout",event=>{current=undefined;render(event.detail)})
window.addEventListener("pagehide",()=>{
  if (user()) {
    api("logout","POST").catch(()=>{})
    endSession()
  }
})
render()
