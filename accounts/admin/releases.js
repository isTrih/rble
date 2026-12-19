import { api, badge, box, button, confirm, date, el, expand, field, hint, select, t, table, title, toast, tools } from "./ui.js"

const tracks = () => [["preview",t("预览版","Preview")],["beta",t("测试版","Beta")],["stable",t("正式版","Stable")]]
const label = value => tracks().find(([id])=>id===value)?.[1] ?? value
const size = value => (value/1048576).toFixed(1)+" MiB"

function details(item) {
  const m=item.manifest
  return box("stack",
    title(label(m.channel)),
    hint(t("签发于 ","Issued ")+date(m.issued)+t("，有效至 "," · Expires ")+date(m.expires)),
    table([t("平台","Platform"),t("版本","Version"),t("最低构建","Minimum build"),t("图标库","Icon pack"),
      t("灰度","Rollout"),t("生效时间","Starts"),t("完整包","Full"),t("增量包","Patches")],m.packages.map(p=>[
        p.platform,p.version+" ("+p.build+")",p.policy.minimum_build,p.policy.icon_pack_version,
        (p.policy.rollout_bps/100)+"%",date(p.policy.starts_at),size(p.full.size),
        p.deltas.map(d=>"#"+d.from_build+" · "+size(d.patch.size)).join(" / ")||"—",
      ])),
    expand(t("签名与文件摘要","Signature and file digests"),
      el("pre",{},"Ed25519  "+item.signature+"\nSHA-256  "+item.digest+"\n\n"+JSON.stringify(m.packages,null,2))))
}

export async function releases(panel,actions,refresh) {
  const {items,history}=await api("admin/releases")
  const track=select("channel","preview",tracks())
  const content=box("stack")
  const show=()=>{
    const saved=items.find(row=>row.manifest.channel===track.value)
    content.replaceChildren(...(saved ? [badge(t("已通知 · #","Announced · #")+saved.revision),details(saved)] :
      [hint(t("本社区还没有通知过这个通道。","No release announced for this channel."))]))
  }
  track.addEventListener("change",show)
  const preview=button(t("核验并预览","Verify and preview"),async()=>{
    const channel=track.value
    track.disabled=true
    try {
      const latest=await api("admin/releases/preview","POST",{channel})
      if(!panel.isConnected || channel!==track.value) return
      const announce=button(t("通知检查更新","Notify clients"),()=>confirm(
        t("通知成员检查更新？","Notify members?"),
        t("客户端将独立校验该通道，通话不会中断。","Clients will verify this channel independently. Calls will continue."),
        async()=>{
          await api("admin/releases","PUT",{channel,digest:latest.digest,expected_revision:latest.expected_revision})
          toast(t("已通知客户端。","Clients notified."))
          return refresh
        }),"primary")
      content.replaceChildren(tools(badge(t("签名已验证","Signature verified")),latest.changed?announce:
        hint(t("已通知当前版本","Already announced"))),details(latest))
    } finally {track.disabled=false}
  })
  show()
  panel.append(tools(field(t("更新通道","Channel"),track),preview),content,
    title(t("通知记录","History")),table([t("修订","Revision"),t("通道","Channel"),t("操作人","Actor"),t("时间","Time"),"SHA-256"],
      history.map(row=>["#"+row.revision,label(row.channel),"#"+row.actor,date(row.published_at),row.digest.slice(0,16)])))
}
