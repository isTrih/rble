import {
  api, badge, box, button, confirm, edit, el, field, group, hint, input, memo, select, t, table, toast, user,
} from "./ui.js"

const caption = c=>c.nickname||c.name
const mode = value=>value==="forum"?t("论坛","Forum"):value==="voice_only"?t("纯语音","Voice only"):t("语音和消息","Voice and chat")
const options = channels=>channels.map(c=>[c.instance,caption(c)+" · #"+c.id])
// Resize and compress locally. The account token is only used by api().
async function channelIcon(instance,file,active) {
  if(!crypto.subtle||!file||file.size>24*1024*1024||!/^image\/(png|jpeg|webp|avif)$/.test(file.type))
    throw new Error("invalid_channel_icon")
  const bitmap=await createImageBitmap(file)
  const canvas=el("canvas")
  try {
    if(bitmap.width*bitmap.height>40000000) throw new Error("invalid_channel_icon")
    const side=Math.min(bitmap.width,bitmap.height)
    canvas.width=canvas.height=Math.min(side,512)
    canvas.getContext("2d").drawImage(bitmap,(bitmap.width-side)/2,(bitmap.height-side)/2,side,side,0,0,canvas.width,canvas.height)
  } finally {bitmap.close()}
  const body=await new Promise(resolve=>canvas.toBlob(resolve,"image/webp",.76))
  if(!body||!["image/webp","image/png"].includes(body.type)) throw new Error("invalid_channel_icon")
  const digest=new Uint8Array(await crypto.subtle.digest("SHA-256",await body.arrayBuffer()))
  const sha256=Array.from(digest,n=>n.toString(16).padStart(2,"0")).join("")
  if(!active()) throw new Error("cancelled")
  const primary={mime:body.type,bytes:body.size,width:canvas.width,height:canvas.height,sha256}
  const plan=await api("media/prepare","POST",{purpose:"channel_icon",channel:instance,primary})
  if(plan.state==="reused") return plan.media.id
  const grant=plan.ticket.uploads[0]
  if(!active()) throw new Error("cancelled")
  if(grant.kind!=="primary"||new URL(grant.url).protocol!=="https:"||+grant.headers["content-length"]!==body.size)
    throw new Error("invalid_channel_icon")
  const headers={}
  // The browser sets the signed content-length from the exact blob.
  for(const key of ["content-type","if-none-match","x-amz-checksum-sha256"]) headers[key]=grant.headers[key]
  try {
    const reply=await fetch(grant.url,{method:"PUT",body,headers,credentials:"omit",redirect:"error",
      referrerPolicy:"no-referrer",signal:AbortSignal.timeout(45000)})
    if(!reply.ok) throw new Error()
  } catch {throw new Error("icon_direct_upload")}
  if(!active()) throw new Error("cancelled")
  return (await api("media/uploads/"+plan.ticket.id+"/confirm","POST")).id
}
async function changeRoom(c,reload) {
  const path="admin/channels/"+c.instance
  const {profile:p,icon_upload_id:current}=await api(path)
  const photo=el("input",{type:"file",accept:"image/png,image/jpeg,image/webp,image/avif"})
  const remove=input("remove_icon","yes",{type:"checkbox"})
  photo.onchange=()=>{if(photo.files.length) remove.checked=false}
  remove.onchange=()=>{if(remove.checked) photo.value=""}
  const owner=user().id
  const active=()=>photo.isConnected&&user()?.id===owner
  edit(c.name,[
    field(current?t("更换频道图片","Change channel image"):t("频道图片","Channel image"),photo),
    current&&el("label",{class:"choice"},remove,t("移除图片，恢复备用图标","Remove image and use fallback")),
    box("grid",field(t("备用图标","Fallback icon"),input("avatar",p.avatar,{placeholder:"🎧",maxlength:32}),t("一个 Emoji，可留空。","One optional emoji.")),
      field(t("昵称","Display name"),input("nickname",p.nickname,{maxlength:48,placeholder:c.name}))),
    field(t("频道模式","Channel mode"),select("mode",p.mode,(p.mode==="forum"?["forum"]:["mixed","voice_only"]).map(v=>[v,mode(v)]))),
    field(t("公告","Announcement"),memo("announcement",p.announcement,{maxlength:512})),
    field(t("说明","Description"),memo("description",p.description,{maxlength:1024})),
  ],async values=>{
    const {remove_icon,...next}=values
    if(photo.files.length) next.icon_upload_id=await channelIcon(c.instance,photo.files[0],active)
    else if(remove_icon==="yes") next.icon_upload_id=0
    if(!active()) throw new Error("cancelled")
    await api(path,"PUT",{...next,revision:p.revision})
    return reload
  })
}

// Reorder a copy and send one revision-checked layout. The original directory
// remains usable on cancel and on a concurrent administrator's update.
function arrange(directory,reload) {
  const {layout,channels}=structuredClone(directory)
  const sections=layout.sections
  const all=new Map(channels.map(c=>[c.instance,c]))
  const panel=box("stack")
  const ungrouped=()=>channels.filter(c=>!sections.some(s=>s.channels.includes(c.instance))).map(c=>c.instance)
  function move(items,from,to) {
    if (to<0 || to>=items.length) return
    items.splice(to,0,items.splice(from,1)[0])
    draw()
  }
  function arrows(items,index,name) {
    return group(...[-1,1].map(dir=>button(dir===1?"↓":"↑",()=>move(items,index,index+dir),"compact",{
      "aria-label":(dir===1?t("下移 ","Move down "):t("上移 ","Move up "))+name,
      disabled:dir===1?index===items.length-1:index===0,
    })))
  }
  function room(key,index,section,position) {
    const c=all.get(key)
    const destination=select("destination",position,[
      [-1,t("未分类","Unsorted")],...sections.map((s,i)=>[i,s.title||t("新分类","New section")]),
    ],{"aria-label":t("归类 ","Move ")+caption(c)})
    destination.addEventListener("change",()=>{
      section?.channels.splice(index,1)
      sections[+destination.value]?.channels.push(key)
      draw()
    })
    return box("layout-row",el("span",{},caption(c)),destination,section&&arrows(section.channels,index,caption(c)))
  }
  function draw() {
    panel.replaceChildren(...sections.map((s,i)=>{
      const name=input("section_name",s.title,{required:true,maxlength:48,"aria-label":t("分类名","Section name")+" "+(i+1)})
      name.addEventListener("input",()=>{s.title=name.value})
      name.addEventListener("change",()=>{
        for(const dropdown of panel.querySelectorAll("[name=destination]")) dropdown.options[i+1].text=s.title
      })
      return box("layout-section",group(name,arrows(sections,i,s.title),button(t("移除","Remove"),()=>{
        sections.splice(i,1);draw()
      },"danger compact")),s.channels.map((k,j)=>room(k,j,s,i)))
    }))
    const remainder=ungrouped()
    if(remainder.length) panel.append(box("layout-section",hint(t("未分类","Unsorted")),remainder.map((k,j)=>room(k,j,null,-1))))
  }
  draw()
  const sheet=edit(t("频道排版","Channel layout"),[
    field(t("默认语音频道","Default voice channel"),select("default_channel",layout.default_channel??"",[
      ["",t("沿用语音服务器设置","Voice server default")],...options(channels.filter(c=>c.mode!=="forum")),
    ])),
    button(t("添加分类","Add section"),()=>{
      if(sections.length>=64) throw new Error("invalid_section")
      sections.push({title:t("新分类","New section"),channels:[]})
      draw()
      const next=Array.from(panel.querySelectorAll("[name=section_name]")).at(-1)
      next.focus();next.select()
    }),panel,
  ],async v=>{
    if (sections.some(s=>!s.title.trim())) throw new Error("invalid_section")
    await api("admin/channels/layout","PUT",{...layout,default_channel:v.default_channel||null})
    return reload
  })
  sheet.classList.add("wide")
}

async function commit(path,data,reload) {
  const job=await api(path,"POST",data)
  return async ()=>{
    const owner=user()
    if(job.state==="applied"){await reload();return}
    toast(t("正在等待语音服务器确认…","Waiting for voice server…"))
    for (let n=0;n<30;n++) {
      await new Promise(resolve=>setTimeout(resolve,n<3?750:2100))
      if (owner!==user()) return
      const {state}=await api("admin/channels/jobs/"+job.id)
      if(state==="pending") continue
      if(state==="applied") toast(t("语音服务器已确认","Applied by voice server"))
      else toast(t("语音服务器拒绝了这项更改。","Voice server rejected this change."),true)
      await reload()
      return
    }
    toast(t("确认超时，请刷新查看结果。","Timed out. Refresh to check the result."),true)
  }
}
export async function rooms(panel,actions,refresh) {
  const directory=await api("admin/channels")
  const {layout,channels}=directory
  const reload=()=>panel.isConnected&&refresh()
  actions.append(button(t("频道排版","Channel layout"),()=>arrange(directory,reload)),
    button(t("新建频道","New channel"),()=>edit(t("新建频道","New channel"),
      [field(t("频道名称","Channel name"),input("name","",{required:true,maxlength:48})),
      field(t("类型","Type"),select("kind","mixed",["mixed","forum"].map(v=>[v,mode(v)])))],
      v=>commit("admin/channels",{name:v.name,forum:v.kind==="forum"},reload),t("创建","Create")),"primary"))
  const all=new Map(channels.map(c=>[c.instance,c]))
  function rows(items) {
    return table([t("频道","Channel"),"ID",t("模式","Mode"),t("操作","Action")],items.map(c=>{
      const isDefault=c.instance===layout.default_channel
      const canArchive=c.id!==0&&!isDefault
      return [group(c.avatar||"♪",el("strong",{},caption(c)),isDefault&&badge(t("默认","Default"),"good")),
        c.id,mode(c.mode),group(button(t("编辑","Edit"),()=>changeRoom(c,reload)),canArchive&&
          button(t("归档","Archive"),()=>confirm(t("归档频道","Archive channel"),
            caption(c)+t(" 将从语音和消息列表移除。"," will disappear from voice and chat."),
            ()=>commit("admin/channels/"+c.instance+"/archive",undefined,reload)),"danger"))]
    }),t("分类中没有频道","Empty section"))
  }
  for (const s of layout.sections) {
    panel.append(el("h2",{},s.title),rows(s.channels.map(key=>all.get(key)).filter(Boolean)))
    for(const key of s.channels) all.delete(key)
  }
  if (all.size||!layout.sections.length) {
    if(layout.sections.length) panel.append(el("h2",{},t("未分类","Unsorted")))
    panel.append(rows([...all.values()]))
  }
}
