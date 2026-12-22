// DOM construction accepts strings as text only, including server-supplied fields.
let language = navigator.language?.startsWith("zh") ? "zh-CN" : "en"
export const t = (zh, en) => language === "en" ? en : zh
export const date = value => value ? new Date(value * 1000).toLocaleString(language, {
  dateStyle: "medium", timeStyle: "short",
}) : "—"
export function switchLanguage() {
  language = t("en", "zh-CN")
}
export function el(tag, attributes = {}, ...children) {
  const node = document.createElement(tag)
  for (const [name, value] of Object.entries(attributes)) {
    if (value == null || value === false) continue
    if (name.startsWith("on")) node.addEventListener(name.slice(2), value)
    else if (name === "value") node.value = value
    else node.setAttribute(name, value === true ? "" : value)
  }
  node.append(...children.flat(Infinity).filter(v => v != null && v !== false))
  return node
}
export const box = (kind, ...nodes) => el("div", {class:kind}, ...nodes)
export const hint = text => el("small", {}, text)
export const badge = (text, kind="") => el("span", {class:"badge "+kind}, text)
export const title = name => el("h2", {}, name)
export const group = (...nodes) => box("group", ...nodes)
export const tools = (...nodes) => box("toolbar", ...nodes)
export const input = (name, value="", attrs={}) => el("input",{name,value,autocomplete:"off",...attrs})
export const number = (name, value, min=0, max=Number.MAX_SAFE_INTEGER) =>
  input(name, value, {type:"number",min,max,required:true})
export const memo = (name, value, attrs={}) => el("textarea",{name,rows:3,spellcheck:"false",...attrs}, value)
export function select(name, value, choices, attrs={}) {
  return el("select", {name,...attrs}, choices.map(([id,label]) =>
    el("option",{value:id,selected:String(value)===String(id)},label)))
}
export const field = (name, node, tip) => el("label", {class:"field"},
  el("span", {}, name, tip && el("span", {class:"tip",tabindex:0,"aria-label":tip,"data-tip":tip,role:"note"}, "?")), node)
export const jsonField = (label,name,value) => field(label, memo(name,JSON.stringify(value,null,2),{class:"code",rows:5}))
export const expand = (label, ...nodes) => el("details", {}, el("summary", {}, label),...nodes)
export function object(text) {
  let result
  try { result = JSON.parse(text) } catch {}
  if (!result || Array.isArray(result) || typeof result !== "object") throw new Error("invalid_metadata")
  return result
}
export function table(columns, rows, empty=t("暂无记录","No records")) {
  if (!rows.length) return box("empty", empty)
  return box("scroll",el("table",{},
    el("thead",{},el("tr",{},columns.map(c=>el("th",{scope:"col"},c)))),
    el("tbody",{},rows.map(row=>el("tr",{},row.map((cell,index)=>
      el("td",{"data-label":columns[index]},cell ?? "—")))))))
}

let expiry, token, person, generation = 0
export const user = () => person
export const has = bit => !!(BigInt(person?.permissions ?? 0) & (1n << BigInt(bit)))
export const events = new EventTarget()
export function endSession(reason) {
  clearTimeout(expiry)
  generation++
  person = token = undefined
  for (const dialog of document.querySelectorAll("dialog")) dialog.close()
  events.dispatchEvent(new CustomEvent("signedout", {detail:reason}))
}
export function startSession(data) {
  generation++
  token = data.token
  person = data.user
  expiry = setTimeout(()=>endSession("expired"), Math.max(0, data.expires_at * 1000 - Date.now()))
}
export async function api(path, method="GET", body) {
  const session = generation
  const headers = {Accept:"application/json"}
  if (token) headers.Authorization = "Bearer " + token
  if (body) headers["Content-Type"]="application/json"
  const response = await fetch("/api/v1/" + path, {
    method, headers, body:JSON.stringify(body), redirect:"error", credentials:"omit", cache:"no-store",
    mode:"same-origin", signal:AbortSignal.timeout(16000), keepalive:path==="logout",
  })
  const data = await response.json()
  if (session !== generation) throw new Error("cancelled")
  if (response.ok) return data
  if (response.status === 401 && token) {
    endSession("expired")
    throw new Error("cancelled")
  }
  throw new Error(({401:"login",403:"forbidden",429:"rate_limit"})[response.status] ?? data.error)
}
export function errorText(code) {
  const messages = {
    invalid_channel_icon:t("请使用 24 MB 以内的 PNG、JPEG、WebP 或 AVIF 图片。","Choose a PNG, JPEG, WebP or AVIF image up to 24 MB."),
    icon_direct_upload:t("图片未保存，请检查对象存储直传权限及跨域配置。","Image not saved. Check direct storage access and CORS."),
    invalid_role_batch:t("请选择 1 至 16 个自建组及 1 至 100 位不重复的成员。","Choose 1–16 custom roles and 1–100 distinct members."),
    role_already_bound:t("该组已经绑定这件装扮。","This role is already bound to this cosmetic."),
    role_bound_grant:t("请在用户组装扮中解除绑定。","Remove the binding under Role cosmetics."),
    voice_offline:t("该成员当前不在语音中。","This member is not in voice."),
    voice_changed:t("通话已变化，请重新选择。","The call changed. Choose again."),
    move_pending:t("正在移动该成员。","A move is in progress."),
    move_rejected:t("移动未生效，请检查频道权限或人数上限。","Move not confirmed. Check access and capacity."),
    move_timeout:t("未收到语音服务确认，请刷新成员状态。","Confirmation timed out. Refresh member status."),
    login:t("用户名或密码不正确。","Check your username and password."),
    expired:t("会话已失效，请重新登录。","Session expired. Sign in again."),
    forbidden:t("此账号没有执行该操作的权限。","Your account cannot perform this action."),
    rate_limit:t("请求过于频繁，请稍后重试。","Too many requests. Try again shortly."),
    invalid_input:t("请检查各字段的内容和格式。","Check the fields and their formats."),
    invalid_owner:t("请输入数字成员 ID。","Enter a numeric member ID."),
    invalid_metadata:t("请填写有效的 JSON 对象，最多 4096 字节。","Enter a JSON object up to 4096 bytes."),
    invalid_extension_scope:t("请核对频道、订阅和能力。发送卡片还需允许发送消息。","Check channels, events and capabilities. Cards require message sending."),
    stale_extension:t("版本已变化，请刷新后重试。","The revision changed. Refresh and try again."),
    invalid_manifest:t("请核对模块版本、事件、能力和授权的 ID。","Check the version, events, capabilities and allowed IDs."),
    extension_exists:t("该名称已被使用。","This name is already taken."),
    extension_limit:t("已达到该类扩展的数量上限。","The extension limit was reached."),
    plugin_invalid:t("需要有效的 ABI 1 模块，最大 1 MiB。","Choose a valid ABI 1 module up to 1 MiB."),
    plugin_import:t("模块申请了未开放的宿主接口。","The module imports an unsupported function."),
    plugin_initialization:t("模块初始化未通过，原版本保持不变。","Initialization failed. The previous version is unchanged."),
    plugin_digest:t("模块摘要不匹配，请重新选择文件。","Module digest mismatch. Select the file again."),
    plugin_fuel:t("模块超出指令预算。","The module exceeded its fuel budget."),
    plugin_timeout:t("模块初始化超时。","Module initialization timed out."),
    plugin_output:t("模块返回了无效结果。","The module returned an invalid result."),
    plugin_trap:t("模块初始化中断。","Module initialization stopped unexpectedly."),
    invalid_config:t("请核对规则标识、目标、时间、颜色和素材。","Check rule IDs, targets, time ranges, colors and visual assets."),
    release_changed:t("版本已变更，请先重新预览。","The release changed. Preview again before announcing."),
    release_unavailable:t("该通道暂无可用清单，或更新服务暂时不可达。","No release is available on this channel or the update service is unreachable."),
    invalid_release:t("更新清单无效或已过期。","The signed release is invalid or expired."),
    config_changed:t("线上配置已变化，请保留草稿内容并刷新后再发布。","This revision has changed. Copy your draft and refresh before publishing."),
    role_exists:t("角色名称已存在。","That role name is already taken."),
    invalid_override:t("请选择有效的作用域和权限。","Check the scope and permissions."),
    invalid_text_box:t("请把字框完整放在气泡原图内。","Keep the entire glyph box within the bubble image."),
    invalid_cosmetic:t("请检查资产键、尺寸、颜色和样式约束。","Check the object keys, dimensions, colors and styling."),
    animation_pair_required:t("动态资产键和格式需要一起填写。","Supply both the animation key and format."),
    invalid_expiry:t("到期时间必须晚于现在。","Expiry must be in the future."),
    channel_exists:t("该频道名称已存在。","A channel with this name exists."),
    invalid_channel:t("请检查频道名称与头像，头像可留空或填写一个表情。","Check the name and use one emoji or an empty icon."),
    channel_in_use:t("继承频道、主频道、默认频道和有人在线的频道不能归档。","Inherited, root, default and occupied channels cannot be archived."),
    channel_changed:t("频道已被修改，请刷新后再编辑。","This channel changed. Reload before editing."),
    layout_changed:t("排版已被修改，请刷新后再编辑。","The layout changed. Reload before editing."),
    job_failed:t("语音服务未执行这次更改，请刷新后检查。","Voice service did not apply the change. Refresh and review."),
    invalid_section:t("请填写分类名称。","Enter a section name."),
    not_found:t("没有找到该记录，请刷新。","Record not found. Refresh and try again."),
    self_lockout:t("不能对当前账号执行此操作。","You cannot perform this action on your own account."),
    too_large:t("数据超出大小限制。","The request is too large."),
    clipboard:t("未获剪贴板授权。请显示后手动复制。","Clipboard blocked. Reveal and copy manually."),
  }
  return Object.hasOwn(messages,code) ? messages[code] : t("操作失败，请检查网络与输入后重试。","Request failed. Check your connection and inputs.")
}

let fade
export function toast(message, error=false) {
  const node = document.getElementById("notification")
  clearTimeout(fade)
  node.textContent = message
  node.className = error ? "error" : ""
  fade = setTimeout(()=>node.replaceChildren(),4500)
}
export async function run(node, action) {
  if (node.ariaBusy === "true") return
  const output = node.closest("dialog,form")?.querySelector("[role=alert]")
  output?.replaceChildren()
  node.ariaBusy="true"
  try {
    await action()
  } catch (e) {
    if (e.message==="cancelled" || !node.isConnected) return
    const message = errorText(e.message)
    if (output?.isConnected) output.textContent = message
    else toast(message,true)
  } finally {
    node.removeAttribute("aria-busy")
  }
}
export function button(text,action,kind="",attrs={}) {
  const node = el("button",{type:"button",class:kind,...attrs},text)
  node.addEventListener("click",()=>run(node,action))
  return node
}
export const submit = (text,kind="primary") => el("button",{type:"submit",class:kind},text)
export function form(action,...nodes) {
  const node = el("form",{},...nodes)
  node.addEventListener("submit",event=>{
    event.preventDefault()
    run(node,()=>action(Object.fromEntries(new FormData(node)),node))
  })
  return node
}
export const alert = () => el("p",{role:"alert"})
export function modal(label,content,kind="") {
  const dialog = el("dialog",{"aria-label":label,class:kind})
  const close = () => dialog.close()
  dialog.append(box("dialog-head",title(label),button("×", close,"close",{"aria-label":t("关闭","Close")})),
    content,alert())
  dialog.addEventListener("close",()=>dialog.remove(),{once:true})
  document.body.append(dialog)
  dialog.showModal()
  return dialog
}
export function edit(label,fields,apply,caption=t("保存","Save"),kind="primary") {
  const dialog = modal(label,form(async(values,formNode)=>{
    const after = await apply(values,formNode)
    if (!dialog.open || after===false) return
    dialog.close()
    // A follow-up (e.g. a channel job) outlives the form. Its errors
    // must reach the operator, not the disconnected dialog's alert.
    if (typeof after === "function") {
      const session=generation
      try { await after() }
      catch(e) {
        if(session===generation && e.message!=="cancelled") toast(errorText(e.message),true)
      }
    }
  },fields,box("footer",button(t("取消","Cancel"),()=>dialog.close()),submit(caption,kind))))
  return dialog
}
export const confirm = (label,message,apply) => edit(label,el("p",{},message),apply,t("确认","Confirm"),"danger primary")

// A credential is only held while its single-use sheet is open. It is never
// persisted in web storage, interpolated into a URL or reported as an error.
export function secret(label,value,until) {
  if (document.hidden) return
  const field = input("one_time","",{readonly:true,"aria-label":label,class:"code"})
  const hintNode = hint(t("仅显示一次。有效期至 ","Shown once. Expires ")+date(until))
  const show = button(t("显示","Reveal"),()=>{
    field.value = field.value ? "" : value
    show.textContent = field.value ? t("隐藏","Hide") : t("显示","Reveal")
  })
  field.placeholder = "••••••••••••••••"
  const copy = button(t("复制","Copy"),async()=>{
    try { await navigator.clipboard.writeText(value) }
    catch { throw new Error("clipboard") }
    copy.textContent = t("已复制","Copied")
  },"primary")
  const sheet = modal(label,box("stack",hintNode,field,group(show,copy)),"sensitive")
  sheet.addEventListener("close",()=>{ field.value=""; value="" })
}
document.addEventListener("visibilitychange",()=>{
  if (document.hidden) for (const sheet of document.querySelectorAll("dialog.sensitive")) sheet.close()
})

// Cursor history lives with a single view. Replaced views cannot overwrite
// the active section when a delayed request completes.
export function list(path,key,render,{search=false,cursor="id",limit=25}={}) {
  const body = box("listing")
  const view = box("stack")
  const history=[0]
  let query="", request=0
  async function load() {
    const serial=++request
    const params = new URLSearchParams({limit,cursor:history.at(-1)})
    if (query) params.set("q",query)
    body.ariaBusy="true"
    try {
      const result = await api(path+"?"+params)
      if (serial!==request) return
      const rows = result[key]
      body.replaceChildren(render(rows,load,result), box("pager",
        hint(t("本页 ","Showing ")+rows.length+t(" 条","")),
        group(button(t("上一页","Previous"),()=>{history.pop();return load()},"",{disabled:history.length===1}),
          button(t("下一页","Next"),()=>{history.push(rows.at(-1)[cursor]);return load()},"",{disabled:rows.length<limit}))))
    } finally {
      if (serial===request) body.removeAttribute("aria-busy")
    }
  }
  if (search) {
    const label=typeof search==="string" ? search : t("搜索昵称、用户名或 ID","Search by name, username or ID")
    const searchBox=input("q","",{type:"search",placeholder:label,"aria-label":label,maxlength:64})
    view.append(form(async v=>{query=v.q.trim();history.length=1; await load()},
      group(searchBox,submit(t("搜索","Search"),""))))
    searchBox.addEventListener("search",()=>{if(!searchBox.value) searchBox.form.requestSubmit()})
  }
  view.append(body)
  return {view,load}
}
