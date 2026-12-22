import { api, badge, box, button, confirm, date, expand, group, hint, list, t, table } from "./ui.js"

function size(bytes) {
  const power = Math.min(4,Math.floor(Math.log(Math.max(bytes,1))/Math.log(1024)))
  return Number((bytes/1024**power).toFixed(2))+" "+["B","KiB","MiB","GiB","TiB"][power]
}

export async function media(panel) {
  const info=await api("media")
  const purpose={
    avatar:t("头像","Avatar"),profile_cover:t("资料卡封面","Profile cover"),image:t("图片","Image"),video:t("视频","Video"),
    cosmetic:t("装扮","Cosmetic"),icon:t("图标","Icon"),theme:t("主题","Theme"),
    release:t("安装包","Release"),patch:t("补丁","Patch"),file:t("频道文件","Channel file"),
  }
  const state={
    pending:t("待上传","Pending"),publishing:t("确认中","Confirming"),confirmed:t("已发布","Published"),
    expired:t("已过期","Expired"),removed:t("已撤下","Withdrawn"),
  }
  const usage=box("group")
  const page=list("admin/media","items",(rows,reload,{totals})=>{
    usage.replaceChildren(
      badge(t("已用 ","Used ")+size(totals.used_bytes)),
      badge(t("预留 ","Reserved ")+size(totals.reserved_bytes)),
      badge(t("待清理 ","Awaiting cleanup ")+totals.awaiting_cleanup))
    if(totals.total_quota_bytes) usage.append(badge(t("全站配额 ","Server quota ")+size(totals.total_quota_bytes)))
    return table(["ID",t("成员 ID","Member ID"),t("用途","Purpose"),t("大小","Size"),
      t("状态","Status"),t("申请时间","Requested"),t("操作","Action")],
    rows.map(r=>[
      r.id,r.owner,purpose[r.purpose],size(r.bytes),
      box("stack",badge(state[r.state]),r.cleanup_pending && hint(t("待清理","Awaiting cleanup"))),
      date(r.created_at),
      r.state==="confirmed" ? button(t("撤下","Withdraw"),()=>confirm(
        t("撤下媒体","Withdraw media"),
        "#"+r.id+" · "+purpose[r.purpose]+" · "+size(r.bytes)+t(
          " 将立即撤下，存储中的文件随后删除。已缓存的副本可能暂时可用。",
          " will be withdrawn immediately and deleted from storage. Cached copies may remain available temporarily."),
        async()=>{await api("admin/media/"+r.id,"DELETE");return reload}),"danger") : "—",
    ]))
  },{search:t("按成员 ID 搜索","Filter by member ID")})
  panel.append(box("stack",
    group(info.enabled ? badge(t("直传已启用","Direct uploads enabled")) : badge(t("直传未启用","Direct uploads disabled")),
      info.enabled && hint(info.quota_bytes ? t("每人配额 ","Per member ")+size(info.quota_bytes) : t("不设个人配额","No personal quota"))),
    info.enabled && expand(t("媒体访问地址","Public media base"),info.public_base_url),
    usage,page.view))
  await page.load()
}
