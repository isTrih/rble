// The optional local proof is decoded in the browser. Its input has no name
// and never enters FormData or the descriptor sent to the account service.
import {box,button,el,field,input,number,t} from "./ui.js"

const clamp=(v,lo,hi)=>Math.max(lo,Math.min(hi,Math.round(v)))
export function bubbleEditor(style,fresh) {
  const {text_box:cell,insets,padding,text_color,link_color}=style
  const color=(name,label,value)=>{
    const pick=el("input",{type:"color",value:value.slice(0,7),"aria-label":label})
    const hex=input(name,value,{required:true,maxlength:9,pattern:"#[a-fA-F0-9]{6}([a-fA-F0-9]{2})?"})
    pick.oninput=()=>{hex.value=pick.value+hex.value.slice(7)}
    hex.oninput=()=>{if(hex.validity.valid) pick.value=hex.value.slice(0,7)}
    return box("swatch",field(label,hex),pick)
  }
  const ink=color("text_color",t("文字颜色","Text color"),text_color??"#172148")
  const link=color("link_color",t("链接颜色","Link color"),link_color??"#3949C4")
  const names=[t("上","Top"),t("右","Right"),t("下","Bottom"),t("左","Left")]
  const cuts=names.map((_,i)=>number("inset"+i,insets?.[i]??8,0,8191))
  const legacy=names.map((_,i)=>number("padding"+i,padding?.[i]??8,0,1024))
  const edges=(label,fields)=>el("fieldset",{},el("legend",{},label),
    box("edges",names.map((caption,i)=>field(caption,fields[i]))))
  const use=input("glyph","yes",{type:"checkbox",checked:!!cell||fresh})
  const x=number("glyph_x",cell?.x??0,0,8191), y=number("glyph_y",cell?.y??0,0,8191)
  const size=number("glyph_size",cell?.size??1,1,8192)
  const guide=el("fieldset",{class:"edges"},field(t("距左","Left"),x),field(t("距上","Top"),y),
    field(t("字框边长","Glyph size"),size),button(t("居中","Center"),()=>{reset();draw()}))
  const margins=edges(t("文字内边距（像素）","Text padding (px)"),legacy)
  const canvas=el("canvas",{class:"bubble-proof",width:900,height:400,role:"img",
    "aria-label":t("拖动字框、角点或四条拉伸线，下方可精确输入像素。","Move or resize the glyph, or drag the four cuts. Pixel values are editable below.")})
  const file=el("input",{type:"file",accept:"image/png,image/webp,image/jpeg,image/avif"})
  const status=el("small",{role:"status"})
  const view=box("stack",box("grid",ink,link),field(t("本地校对图（不上传）","Local preview only"),file),status,canvas,
    el("label",{class:"choice"},use,t("用「字」定位文字","Position text with one glyph")),guide,margins,
    edges(t("九宫格拉伸边距（像素）","Nine-slice insets (px)"),cuts))
  const ctx=canvas.getContext("2d")
  let art,drag,w,h,s,l,top
  function reset() {
    const n=Math.max(1,Math.floor(Math.min(w,h)*0.4))
    size.value=n; x.value=Math.floor((w-n)/2); y.value=Math.floor((h-n)/2)
  }
  function draw() {
    if(!canvas.isConnected) return
    const form=canvas.closest("form").elements
    const first=!w
    w=clamp(+form.width.value,1,8192); h=clamp(+form.height.value,1,8192)
    if(first&&!cell) reset()
    s=Math.min(838/w,338/h)
    l=(900-w*s)/2; top=(400-h*s)/2
    margins.hidden=use.checked
    guide.hidden=guide.disabled=!use.checked
    ctx.clearRect(0,0,900,400)
    ctx.fillStyle="#fff";ctx.fillRect(l,top,w*s,h*s)
    if(art) ctx.drawImage(art,l,top,w*s,h*s)
    ctx.strokeStyle="#4f54d2";ctx.lineWidth=3
    const [a,b,c,d]=cuts.map(v=>+v.value)
    for(const edge of [a,h-c]) ctx.strokeRect(l,top+edge*s,w*s,0)
    for(const edge of [d,w-b]) ctx.strokeRect(l+edge*s,top,0,h*s)
    if(!use.checked) return
    const gx=l+s*x.value,gy=top+s*y.value,g=s*size.value
    ctx.fillStyle="#027566";ctx.strokeStyle="#027566"
    ctx.strokeRect(gx,gy,g,g);ctx.fillRect(gx+g-11,gy+g-11,22,22)
    ctx.fillStyle=form.text_color.value;ctx.font=g+"px sans-serif"
    ctx.textAlign="center";ctx.textBaseline="middle";ctx.fillText("字",gx+g/2,gy+g/2)
  }
  function point(e) {
    const box=canvas.getBoundingClientRect()
    return [((e.clientX-box.left)*900/box.width-l)/s,((e.clientY-box.top)*400/box.height-top)/s]
  }
  canvas.onpointerdown=e=>{
    if(drag||e.button!==0) return
    const [u,v]=point(e),a=+x.value,b=+y.value,n=+size.value
    const dist=[v,w-u,h-v,u].map((p,i)=>Math.abs(p-cuts[i].value))
    const nearest=Math.min(...dist)
    const mode=use.checked&&Math.hypot(a+n-u,b+n-v)*s<=24?"size":
      use.checked&&u>=a&&u<=a+n&&v>=b&&v<=b+n?"move":nearest*s<=18?dist.indexOf(nearest):null
    if(mode==null) return
    drag={id:e.pointerId,u,v,a,b,n,mode}
    canvas.setPointerCapture(e.pointerId)
  }
  canvas.onpointermove=e=>{
    if(drag?.id!==e.pointerId) return
    const [u,v]=point(e),{a,b,n,mode}=drag
    const dx=u-drag.u,dy=v-drag.v
    if(mode==="move") {x.value=clamp(a+dx,0,w-n); y.value=clamp(b+dy,0,h-n)}
    else if(mode==="size") size.value=clamp(n+(dx+dy)/2,1,Math.min(w-a,h-b))
    else cuts[mode].value=clamp([v,w-u,h-v,u][mode],0,(mode%2?w:h)-cuts[(mode+2)%4].value-1)
    draw()
  }
  canvas.onlostpointercapture=()=>{drag=null}
  file.onchange=async()=>{
    const src=file.files[0]
    status.textContent=""
    art?.close();art=null;draw()
    if(!src) return
    try {
      if(src.size>16*1024*1024) throw new Error()
      const image=await createImageBitmap(src)
      if(src!==file.files[0]||!canvas.isConnected) {image.close();return}
      if(image.width!==w||image.height!==h) {image.close();throw new Error()}
      art=image;draw()
    } catch {status.textContent=t("请选用与所填尺寸一致、16 MB 以内的图片。","Choose a matching image up to 16 MB.")}
  }
  queueMicrotask(()=>{
    if(!canvas.isConnected) return
    const form=canvas.closest("form")
    const update=e=>{
      if(!canvas.isConnected) {form.removeEventListener("input",update);return}
      if(["width","height"].includes(e.target.name)&&!cell) {draw();reset()}
      draw()
    }
    form.addEventListener("input",update)
    form.closest("dialog").addEventListener("close",()=>art?.close(),{once:true})
    draw()
  })
  return view
}
