import {bubbleEditor,readFrame,readRegions} from "./bubble.js"
import {
  api, badge, box, button, confirm, date, edit, el, expand, field, group, hint, input,
  jsonField, list, modal, number, object, run, select, t, table, toast,
} from "./ui.js"

const kinds=()=>({
  avatar:t("头像","Avatar"),avatar_frame:t("头像框","Avatar frame"),badge:t("徽章","Badge"),
  title:t("头衔","Title"),chat_bubble:t("聊天气泡","Chat bubble"),
  profile_background:t("资料卡边框","Profile frame"),ui_background:t("界面背景","Interface background"),
})
const kindName=value=>kinds()[value]??value
const names=items=>items.map(item=>[item,item])
const staticFormats=names(["webp","avif","png","jpeg"])
const animatedFormats=[["",t("无动效","None")],...names(["rive","dotlottie","animated_webp","animated_avif","hevc_alpha","webm_alpha"])]
const compact=value=>Object.fromEntries(Object.entries(value??{}).filter(([,v])=>v!=null&&(!Array.isArray(v)||v.length)))
function styleFields(kind,original) {
  const {insets,padding,text_color,link_color,text,fixed_regions,frame_outset,frame_outsets,frame_links,...more}=compact(original)
  const controls=[]
  if(kind==="title") {
    controls.push(el("fieldset",{class:"grid","data-title-text":true},
      field(t("头衔文字","Title text"),input("text",text,{required:true,maxlength:64})),
      field(t("文字颜色","Text color"),input("color",text_color??more.color??"#394CC2",{required:true,maxlength:9})),
      field(t("背景颜色","Background color"),input("background_color",more.background_color??"",{placeholder:"#EEF1FF",maxlength:9}))))
    delete more.color
    delete more.background_color
  }
  if(kind==="profile_background") {
    controls.push(field(t("资料卡昵称颜色","Profile name color"),input("text_color",text_color??more.color??"#273451",{required:true,maxlength:9})))
    controls.push(bubbleEditor({insets,fixed_regions,frame_outset,frame_outsets,frame_links},!original,true))
    delete more.color
  }
  if(kind==="chat_bubble") {
    controls.push(bubbleEditor({insets,padding,text_color,link_color,fixed_regions,text_box:more.text_box},!original))
    delete more.text_box
  } else if(text && kind!=="title") more.text=text
  if(kind!=="chat_bubble") Object.assign(more,compact({text_color:kind==="title"||kind==="profile_background"?null:text_color,link_color}))
  return box("stack",controls,expand(t("其他样式","Other styles"),jsonField("JSON","style",more)))
}
function descriptor(v,kind) {
  const style=object(v.style)
  if (kind==="title") {
    delete style.text_color
    if (v.title_mode==="image") {
      delete style.text
      delete style.color
      delete style.background_color
      delete style.gradient
    } else {
      style.text=v.text.trim()
      style.color=v.color.trim()
      style.background_color=v.background_color.trim()||null
    }
  }
  if (kind==="profile_background"||kind==="chat_bubble") Object.assign(style,readRegions(v))
  if (kind==="profile_background") {
    style.text_color=v.text_color.trim()
    Object.assign(style,readFrame(v))
  }
  if (kind==="chat_bubble") {
    const edges=prefix=>[0,1,2,3].map(i=>+v[prefix+i])
    if(v.glyph==="yes") {
      const x=+v.glyph_x,y=+v.glyph_y,size=+v.glyph_size
      if(size<1||x+size>+v.width||y+size>+v.height) throw new Error("invalid_text_box")
      style.text_box={x,y,size}
    } else delete style.text_box
    Object.assign(style,{text_color:v.text_color,link_color:v.link_color,padding:edges("padding")})
  }
  return {
    kind,name:v.name.trim(),description:v.description,sort_order:+v.sort_order,active:v.active==="yes",style,
    asset:kind==="title" && v.title_mode==="text" ? null : {static_key:v.static_key.trim(),static_format:v.static_format,animated_key:v.animated_key.trim()||null,
      animated_format:v.animated_format||null,width:+v.width,height:+v.height,render:object(v.render)},
  }
}
function editor(reload,r) {
  const a=r?.asset
  const kind=select("kind",r?.kind??"badge",Object.entries(kinds()),{disabled:!!r})
  const styles=box("stack",styleFields(kind.value,r?.style))
  kind.addEventListener("change",()=>styles.replaceChildren(styleFields(kind.value)))
  const checked=input("active","yes",{type:"checkbox",checked:r?.active??true})
  const mode=select("title_mode",a?(r.style?.text?"overlay":"image"):"text",[
    ["text",t("文字","Text")],["image",t("纯图片","Image only")],["overlay",t("图片加文字","Text on artwork")],
  ])
  const toggle=field(t("头衔类型","Title style"),mode)
  const image=el("fieldset",{},box("grid",
      field(t("静态基图键","Static object key"),input("static_key",a?.static_key,{placeholder:"items/star.webp",required:true,maxlength:512}),
        t("只填写对象存储中的相对路径。游戏模式和首帧使用这张图。","Enter a relative object key. Used on first frame and in game mode.")),
      field(t("静态格式","Static format"),select("static_format",a?.static_format??"webp",staticFormats)),
      field(t("宽度（像素）","Width (px)"),number("width",a?.width??128,1,8192)),
      field(t("高度（像素）","Height (px)"),number("height",a?.height??128,1,8192)),
      field(t("动态资产键","Animation key"),input("animated_key",a?.animated_key??"",{maxlength:512})),
      field(t("动态格式","Animation format"),select("animated_format",a?.animated_format??"",animatedFormats))),
    expand(t("渲染参数","Render settings"),jsonField("JSON","render",compact(a?.render))))
  function reflectKind() {
    toggle.hidden = kind.value!=="title"
    image.hidden = image.disabled = !toggle.hidden && mode.value==="text"
    const text=styles.querySelector("[data-title-text]")
    if (text) text.hidden=text.disabled=mode.value==="image"
  }
  mode.addEventListener("change",reflectKind)
  kind.addEventListener("change",reflectKind)
  reflectKind()
  const sheet=edit(r?t("编辑装扮","Edit cosmetic"):t("新建装扮","New cosmetic"),[
    box("grid",field(t("类型","Kind"),kind),field(t("名称","Name"),input("name",r?.name,{required:true,maxlength:64}))),
    field(t("说明","Description"),input("description",r?.description,{maxlength:512})),
    toggle,styles,image,box("grid",
      field(t("排序","Sort order"),number("sort_order",r?.sort_order??0,-2147483648,2147483647)),
      el("label",{class:"choice"},checked,t("上架","Available"))),
    button(t("预览元数据","Preview metadata"),()=>{
      const v=Object.fromEntries(new FormData(sheet.querySelector("form")))
      modal(t("资产描述符","Asset descriptor"),el("pre",{},JSON.stringify(descriptor(v,kind.value),null,2)))
    }),
  ],async v=>{
    const payload=descriptor(v,kind.value)
    const save=async()=>{
      await api("admin/cosmetics"+(r?"/"+r.id:""),r?"PUT":"POST",payload)
      return reload
    }
    if (r?.active&&!payload.active) return ()=>confirm(t("下架装扮","Remove from catalog"),
      t("所有已佩戴这件装扮的成员将立即卸下它。","This unequips the item for all members."),save)
    return save()
  })
  sheet.classList.add("wide")
}
export async function wardrobe(panel,actions) {
  const page=list("admin/cosmetics","items",(rows,reload)=>table([
    t("名称","Name"),t("类型","Kind"),t("资产","Asset"),t("排序","Order"),t("状态","Status"),t("操作","Action"),
  ],rows.map(r=>[box("name",el("strong",{},r.name),hint("#"+r.id+" · v"+r.revision)),kindName(r.kind),
    expand(r.asset?r.asset.static_format+" · "+r.asset.width+" × "+r.asset.height+(r.asset.animated_format?" + "+r.asset.animated_format:""):r.style.text,
      el("pre",{},JSON.stringify({asset:r.asset,style:r.style},null,2))),r.sort_order,
    r.active?badge(t("已上架","Active"),"good"):badge(t("已下架","Inactive")),
    button(t("编辑","Edit"),()=>editor(reload,r))])))
  actions.append(button(t("新建装扮","New cosmetic"),()=>editor(page.load),"primary"))
  panel.append(page.view)
  await page.load()
}
export async function grants(member) {
  const path="admin/users/"+member.id+"/grants"
  const page=list(path,"grants",(rows,reload)=>table([
    t("名称","Name"),t("来源","Source"),t("到期时间","Expires"),t("操作","Action"),
  ],rows.map(g=>[g.name,g.role_bound?t("用户组","Role"):g.source,g.expires_at?date(g.expires_at):t("永久","Permanent"),
    g.role_bound?hint(t("由用户组管理","Managed by role")):button(t("回收","Revoke"),()=>confirm(t("回收装扮","Revoke cosmetic"),member.nickname+" · "+g.name,async()=>{
      await api("admin/grants/"+g.grant_id,"DELETE")
      return reload
    }),"danger")])),{cursor:"grant_id"})
  const sheet=modal(t("发放与回收","Manage grants")+" · "+member.nickname,
    box("stack",button(t("发放装扮","Grant cosmetic"),()=>{
      const options=list("cosmetics","items",rows=>table([t("名称","Name"),t("类型","Kind"),t("操作","Action")],
        rows.map(r=>[r.name,kindName(r.kind),button(t("发放","Grant"),()=>edit(r.name+" · "+member.nickname,
          field(t("到期时间（留空为永久）","Expires (empty for permanent)"),input("until","",{type:"datetime-local"})),
          async v=>{
            const expires_at=v.until?Math.floor(Date.parse(v.until)/1000):null
            if(v.until&&!Number.isFinite(expires_at)) throw new Error("invalid_expiry")
            await api(path,"POST",{cosmetic_id:r.id,expires_at})
            return ()=>{picker.close();return page.load()}
          },t("发放","Grant")))])))
      const picker=modal(t("选择装扮","Choose cosmetic"),options.view)
      return run(picker,options.load)
    },"primary"),page.view),"wide")
  await run(sheet,page.load)
}

export async function roleGrants(panel,actions,reload) {
  const path="admin/role-grants"
  const {roles,grants}=await api(path)
  const label=r=>(r.id===1?t("默认成员","Member"):r.name)+" · "+r.members
  const options=roles.map(r=>[r.id,label(r)])
  const choose=async mode=>{
    const follow=mode==="bind"
    const caption=follow?t("绑定用户组","Bind to role"):t("批量发给个人","Grant to current members")
    const items=list("cosmetics","items",rows=>table([t("名称","Name"),t("类型","Kind"),t("操作","Action")],
      rows.map(r=>[r.name,kindName(r.kind),button(t("选择","Select"),()=>edit(caption+" · "+r.name,[
        field(t("用户组及当前人数","Role and active members"),select("role","",
          [["",t("选择用户组","Select a role")],...options],{required:true})),
        field(t("到期时间（留空为永久）","Expires (empty for permanent)"),input("until","",{type:"datetime-local"})),
        hint(follow?t("新成员自动获得，离组后收回组内授权。","New members receive it on joining. The role grant ends on leaving."):
          t("只发给当前成员。离组后保留，新成员不补发。","Current members keep the grant after leaving. New members are excluded.")),
      ],async v=>{
        const expires_at=v.until?Math.floor(Date.parse(v.until)/1000):null
        if(v.until&&!Number.isFinite(expires_at))throw new Error("invalid_expiry")
        const result=await api(path,"POST",{role_id:+v.role,cosmetic_id:r.id,mode,expires_at})
        return ()=>{picker.close();toast(t("已发放人数 · ","Members granted · ")+result.affected);return reload()}
      },caption))])))
    const picker=modal(t("选择装扮","Choose cosmetic"),items.view)
    await run(picker,items.load)
  }
  actions.append(button(t("绑定用户组","Bind to role"),()=>choose("bind"),"primary"),
    button(t("批量发给个人","Grant to current members"),()=>choose("individual")))
  panel.append(table([t("用户组","Role"),t("装扮","Cosmetic"),t("到期时间","Expires"),t("操作","Action")],
    grants.map(g=>[label(roles.find(r=>r.id===g.role_id)),g.name,g.expires_at?date(g.expires_at):t("永久","Permanent"),
      button(t("解除绑定","Unbind"),()=>confirm(t("解除绑定","Unbind")+" · "+g.name,
        t("只收回此用户组提供的授权。","Only grants from this role will be removed."),
        async()=>{await api(path+"/"+g.id,"DELETE");return reload}),"danger")]),
    t("尚未绑定装扮","No role bindings")))
}
