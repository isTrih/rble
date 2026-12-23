// The optional local proof is decoded in the browser. Its input has no name
// and never enters FormData or the descriptor sent to the account service.
import {box,button,el,field,input,number,t} from "./ui.js"

const clamp=(v,lo,hi)=>Math.max(lo,Math.min(hi,Math.round(v)))
const indices=[0,1,2,3]
// Sides are TRBL, each pair starts with the master used when enabling a link.
const pairs=[[3,1],[0,2]]
export function readFrame(v) {
  const frame_outsets=indices.map(i=>+v["outset"+i])
  const frame_links=pairs.map((_,i)=>v["linkSides"+i]==="yes")
  return {frame_outsets,frame_links,frame_outset:Math.max(...frame_outsets)}
}
function frameControls(style,names) {
  const sides=indices.map(i=>number("outset"+i,style.frame_outsets?.[i]??style.frame_outset??16,0,48))
  const links=pairs.map((_,i)=>input("linkSides"+i,"yes",{type:"checkbox",checked:style.frame_links?.[i]}))
  const sketch=el("canvas",{class:"frame-sketch",width:400,height:272,role:"img",
    "aria-label":t("资料卡和边框位置示意","Profile card and frame placement")})
  function draw() {
    const [top,right,bottom,left]=sides.map(n=>clamp(+n.value,0,48))
    const ctx=sketch.getContext("2d")
    ctx.clearRect(0,0,400,272)
    ctx.fillStyle="#fff";ctx.fillRect(68,64,264,144)
    ctx.fillStyle="#d7dff8";ctx.fillRect(68,64,264,52)
    ctx.fillStyle="#4658c7";ctx.font="21px sans-serif";ctx.textAlign="center"
    ctx.fillText(t("资料卡","Profile card"),200,168)
    ctx.lineWidth=4;ctx.strokeStyle="#4f54d2"
    ctx.strokeRect(68-left,64-top,264+left+right,144+top+bottom)
  }
  pairs.forEach(([first,second],i)=>{
    const sync=(a,b)=>{if(links[i].checked) sides[b].value=sides[a].value;draw()}
    links[i].oninput=sides[first].oninput=()=>sync(first,second)
    sides[second].oninput=()=>sync(second,first)
  })
  draw()
  return el("fieldset",{},el("legend",{},t("边框向外延伸","Frame outsets")),
    box("grid",box("stack",
      box("grid",names.map((name,i)=>field(name,sides[i]))),
      box("group",el("label",{class:"choice"},links[0],t("左右联动","Link left and right")),
        el("label",{class:"choice"},links[1],t("上下联动","Link top and bottom")))),sketch))
}

export function readRegions(v) {
  const insets=indices.map(i=>+v["inset"+i])
  const [t1,r,b,l]=insets
  if(l+r>=+v.width||t1+b>=+v.height) throw new Error(t("请保留可拉伸的中心区域","Leave a stretchable center"))
  const corners=indices.map(i=>v["lockCorner"+i]==="yes")
  const edges=indices.map(i=>{
    if(v["lockEdge"+i]!=="yes") return null
    const a=Math.round(+v["start"+i]*10),z=Math.round(+v["end"+i]*10)
    if(!insets[i]||(i%2?v.height-t1-b:v.width-l-r)<3||!(0<a&&a<z&&z<1000))
      throw new Error(t("固定边需留出厚度，起点须小于终点，固定段两端要留可拉伸的像素。","Give locked edges a positive thickness and leave stretchable pixels on both sides."))
    return [a,z]
  })
  return {insets,fixed_regions:corners.every(Boolean)&&!edges.some(Boolean)?undefined:{corners,edges}}
}
export function bubbleEditor(style,fresh,frame=false) {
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
  const fixed=style.fixed_regions
  const corners=indices.map(i=>input("lockCorner"+i,"yes",{type:"checkbox",checked:fixed?.corners[i]??true}))
  const locks=indices.map(i=>input("lockEdge"+i,"yes",{type:"checkbox",checked:!!fixed?.edges[i]}))
  const labels=[t("左上","TL"),t("右上","TR"),t("右下","BR"),t("左下","BL")]
  const toggle=(fields,titles,i)=>el("label",{class:"choice"},fields[i],titles[i])
  const count=el("strong")
  const locksGrid=box("region-grid",...[0,4,1,7,-1,5,3,6,2].map(i=>i===-1?count:
    i<4?toggle(corners,labels,i):toggle(locks,names,i-4)))
  const intervals=indices.map(i=>["start","end"].map((name,j)=>input(name+i,
    (fixed?.edges[i]?.[j]??(j?700:300))/10,{type:"number",min:0.1,max:99.9,required:true,step:0.1})))
  const rows=names.map((name,i)=>el("fieldset",{class:"grid"},el("legend",{},name),
    field(t("起点 %","Start %"),intervals[i][0]),field(t("终点 %","End %"),intervals[i][1])))
  const fixedBox=el("fieldset",{},el("legend",{},t("固定区域","Fixed regions")),locksGrid,rows)
  const legacy=names.map((_,i)=>number("padding"+i,padding?.[i]??8,0,1024))
  const edges=(label,fields)=>el("fieldset",{},el("legend",{},label),
    box("edges",names.map((caption,i)=>field(caption,fields[i]))))
  const use=input("glyph","yes",{type:"checkbox",checked:!frame&&(!!cell||fresh)})
  const x=number("glyph_x",cell?.x??0,0,8191), y=number("glyph_y",cell?.y??0,0,8191)
  const size=number("glyph_size",cell?.size??1,1,8192)
  const guide=el("fieldset",{class:"edges"},field(t("距左","Left"),x),field(t("距上","Top"),y),
    field(t("字框边长","Glyph size"),size),button(t("居中","Center"),()=>{reset();draw()}))
  const margins=edges(t("文字内边距（像素）","Text padding (px)"),legacy)
  const canvas=el("canvas",{class:"bubble-proof",width:900,height:400,role:"img",
    "aria-label":t("拖动切线或橙色端点调整固定区域。","Drag guides or orange handles to adjust fixed areas.")})
  const file=el("input",{type:"file",accept:"image/png,image/webp,image/jpeg,image/avif"})
  const status=el("small",{role:"status"})
  const view=box("stack",frame?frameControls(style,names):box("grid",ink,link),field(t("本地校对图（不上传）","Local preview only"),file),status,canvas,
    !frame&&[el("label",{class:"choice"},use,t("用「字」定位文字","Position text with one glyph")),guide,margins],
    fixedBox,edges(t("切线距边缘（像素）","Guide insets (px)"),cuts))
  const ctx=canvas.getContext("2d")
  let art,drag,w,h,s,l,top,handles=[]
  let autoFit=frame&&!insets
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
    if(autoFit) cuts.forEach(value=>value.value=Math.floor(Math.min(w,h)/8))
    count.textContent=[...corners,...locks].filter(x=>x.checked).length+" / 8"
    rows.forEach((row,i)=>{row.hidden=row.disabled=!locks[i].checked})
    s=Math.min(838/w,338/h)
    l=(900-w*s)/2; top=(400-h*s)/2
    margins.hidden=use.checked
    guide.hidden=guide.disabled=!use.checked
    ctx.clearRect(0,0,900,400)
    // Keep a single transparent bitmap beneath the guides. No per-slice
    // compositing or opaque matte to introduce pale seams at fractional zoom.
    if(art) ctx.drawImage(art,l,top,w*s,h*s)
    else {ctx.fillStyle="#fff";ctx.fillRect(l,top,w*s,h*s)}
    ctx.strokeStyle="#4f54d2";ctx.lineWidth=3
    const [a,b,c,d]=cuts.map(v=>+v.value)
    for(const edge of [a,h-c]) ctx.strokeRect(l,top+edge*s,w*s,0)
    for(const edge of [d,w-b]) ctx.strokeRect(l+edge*s,top,0,h*s)
    handles=[]
    ctx.fillStyle="rgba(32,148,128,0.36)"
    const paint=(x,y,w,h)=>ctx.fillRect(l+x*s,top+y*s,w*s,h*s)
    const cornerBoxes=[[0,0,d,a],[w-b,0,b,a],[w-b,h-c,b,c],[0,h-c,d,c]]
    corners.forEach((lock,i)=>{if(lock.checked) paint(...cornerBoxes[i])})
    locks.forEach((lock,i)=>{
      if(!lock.checked) return
      const vertical=i%2,span=vertical?h-a-c:w-b-d
      const [p,q]=intervals[i].map(field=>(vertical?a:d)+span*field.value/100)
      const rect=[[p,0,q-p,a],[w-b,p,b,q-p],[p,h-c,q-p,c],[0,p,d,q-p]][i]
      ctx.fillStyle="rgba(240,142,24,0.42)"
      paint(...rect)
      for(const j of [0,1]) {
        const x=vertical?rect[0]+rect[2]/2:j?q:p
        const y=vertical?j?q:p:rect[1]+rect[3]/2
        handles.push({x,y,i,j,span,origin:vertical?a:d})
        ctx.beginPath();ctx.arc(l+x*s,top+y*s,9,0,Math.PI*2)
        ctx.fillStyle="#d56804";ctx.fill();ctx.strokeStyle="#fff";ctx.stroke()
      }
    })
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
    const handle=handles.find(p=>Math.hypot(p.x-u,p.y-v)*s<17)
    const mode=handle?"handle":use.checked&&Math.hypot(a+n-u,b+n-v)*s<=24?"size":
      use.checked&&u>=a&&u<=a+n&&v>=b&&v<=b+n?"move":nearest*s<=18?dist.indexOf(nearest):null
    if(mode==null) return
    drag={id:e.pointerId,u,v,a,b,n,mode,handle}
    canvas.setPointerCapture(e.pointerId)
  }
  canvas.onpointermove=e=>{
    if(drag?.id!==e.pointerId) return
    const [u,v]=point(e),{a,b,n,mode}=drag
    const dx=u-drag.u,dy=v-drag.v
    if(mode==="handle") {
      const {i,j,span,origin}=drag.handle
      const opposite=intervals[i][1-j].value*10
      intervals[i][j].value=clamp(((i%2?v:u)-origin)*1000/Math.max(1,span),j?opposite+1:1,j?999:opposite-1)/10
    } else if(mode==="move") {x.value=clamp(a+dx,0,w-n); y.value=clamp(b+dy,0,h-n)}
    else if(mode==="size") size.value=clamp(n+(dx+dy)/2,1,Math.min(w-a,h-b))
    else {autoFit=false;cuts[mode].value=clamp([v,w-u,h-v,u][mode],0,(mode%2?w:h)-cuts[(mode+2)%4].value-1)}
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
      if(cuts.includes(e.target)) autoFit=false
      if(["width","height"].includes(e.target.name)&&!cell) {draw();reset()}
      draw()
    }
    form.addEventListener("input",update)
    form.closest("dialog").addEventListener("close",()=>art?.close(),{once:true})
    draw()
  })
  return view
}
