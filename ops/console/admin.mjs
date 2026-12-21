import {chromium} from 'playwright-core'
import AxeBuilder from '@axe-core/playwright'
import {readFileSync} from 'node:fs'
import {X509Certificate,createHash} from 'node:crypto'
import {join, resolve} from 'node:path'
import assert from 'node:assert/strict'
// The QA fixture and its pinned certificate must never point to production.
const root=process.env.RBLE_TEST_ROOT
if (!root) throw new Error("Set RBLE_TEST_ROOT to the isolated test directory.")
const vault=join(resolve(root),"private")+"/"
const cert = new X509Certificate(readFileSync(vault+"cert.pem"))
const pin=createHash("sha256").update(cert.publicKey.export({format:"der",type:"spki"})).digest("base64")
const port=Number(process.env.RBLE_ACCOUNT_PORT??64739)
assert.ok(Number.isInteger(port)&&port>0&&port<=65535)
const origin="https://127.0.0.1:"+port
const executablePath=process.env.CHROME_PATH ?? (process.platform==="darwin"
  ? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" : undefined)
const browser=await chromium.launch({headless:true,executablePath,args:["--ignore-certificate-errors-spki-list="+pin]})
let step="setup"
try {
 const context=await browser.newContext({locale:"zh-CN",viewport:{width:1320,height:860}})
 const page=await context.newPage()
 page.setDefaultTimeout(5000)
 const issues=[]
 page.on("pageerror",e=>issues.push(e.name))
 page.on("console",m=>{if(m.type()==="error"&&m.text().includes("Content Security Policy"))issues.push("CSP")})
 page.on("request",r=>{if(new URL(r.url()).origin!==origin)issues.push("External request")})
 const axe=async label=>{
  const {violations}=await new AxeBuilder({page}).withTags(["wcag2a","wcag2aa","wcag21a","wcag21aa"]).analyze()
  console.log(label,"accessibility",violations.map(v=>[v.id,v.nodes.length]))
  assert.equal(violations.length,0)
 }
 const btn=(name,scope=page)=>scope.getByRole("button",{name,exact:true})
 const click=async (name,scope=page)=>{step="click "+name;await btn(name,scope).click()}
 const wait=async name=>{step="wait "+name;await page.getByText(name,{exact:true}).first().waitFor()}
 const width=async()=>assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=window.innerWidth))
 const fill=async (name,value,scope=page)=>{step="field "+name;await scope.locator('[name="'+name+'"]').last().fill(String(value))}
 const choose=async(name,value,scope=page)=>{step="select "+name;await scope.locator('select[name="'+name+'"]').last().selectOption(value)}
 const dialog=()=>page.locator("dialog[open]").last()
 const close=async()=>{await page.keyboard.press("Escape")}
 const go=async name=>{step="nav "+name;await page.locator("nav").getByRole("button",{name,exact:true}).click();await page.locator(".content:not([aria-busy])").waitFor()}
 await page.goto(origin+"/admin/")
 await wait("登录")
 await axe("login")
 step="sign in"
 await fill("username","local_test_owner")
 await fill("password",readFileSync(vault+"test-owner.local","utf8").trim())
 await click("登录")
 await wait("上次登录")
 await width()
 await axe("members")
 for (const size of [320,390,768]) {
   await page.setViewportSize({width:size,height:844})
   await width()
   const details=page.locator("aside summary")
   await details.click()
   await page.locator("aside .about a").waitFor()
   await width()
   await details.click()
 }
 await page.setViewportSize({width:1320,height:860})
 for(const label of ["邀请码","角色","权限覆写","语音频道","装扮库","用户组装扮","媒体存储","客户端云控","版本分发","插件","机器人","运行状态","操作审计","我的会话"]) {
   await go(label); await width()
   assert.ok(await page.locator(".content table,.content .empty").count())
 }
 await go("版本分发")
 await wait("核验并预览")
 await axe("release catalog")
 if(process.argv.includes("--extensions")) {
   const {exercise}=await import("./extensions.mjs")
   await exercise({click,fill,wait,dialog,page,go,close,mark:s=>step=s,axe,width})
 }
 if(process.argv.includes("--config")) {
   await go("客户端云控")
   await wait("当前版本 0")
   await axe("config")
   await click("添加规则")
   await fill("rule","welcome-test",dialog())
   await fill("welcome","隔离频道欢迎语",dialog())
   await fill("accent","#10589A",dialog())
   await choose("preset","mint",dialog())
   await axe("config rule")
   await click("保存到草稿",dialog())
   await wait("未发布")
   await click("编辑")
   assert.equal(await dialog().locator('select[name="preset"]').inputValue(),"mint")
   await click("保存到草稿",dialog())
   await click("预览草稿")
   await click("查看结果",dialog())
   await wait("设备预览")
   await wait("隔离频道欢迎语")
   await close()
   await click("发布配置")
   await click("确认发布",dialog())
   await wait("当前版本 1")
   await click("恢复")
   await click("确认",dialog())
   await wait("当前版本 2")
   await page.setViewportSize({width:360,height:800})
   await width()
   await page.setViewportSize({width:1320,height:860})
   await click("English")
   await wait("Client configuration")
   await wait("Revision 2")
   await click("简体中文")
 }
 await go("运行状态")
 await wait("通话成员")
 await axe("status")
 await go("媒体存储")
 await axe("media")
 if(process.argv.includes("--media")) {
   await wait("直传已启用")
   assert.equal(await btn("撤下").count(),2)
   await btn("撤下").first().click()
   await click("确认",dialog())
   await wait("已撤下")
   assert.equal(await btn("撤下").count(),1)
 }
 await fill("q","1234")
 await click("搜索")
 await wait("暂无记录")
 await go("装扮库");await click("新建装扮")
 await choose("kind","chat_bubble")
 await axe("wardrobe")
 await close()
 await go("语音频道")
 await click("频道排版")
 await axe("layout")
 await close()
 await click("English")
 await wait("Voice channels")
 await click("简体中文")
 await wait("语音频道")
 if (process.argv.includes("--write")) {
   const exercise=(await import("./write.mjs")).exercise
   await exercise({click,fill,choose,wait,dialog,page,go,close,mark:s=>step=s})
 }
 await click("退出")
 await wait("登录")
 assert.ok(await page.evaluate(()=>localStorage.length+sessionStorage.length===0))
 assert.deepEqual(issues,[])
 console.log("Console browser checks passed")
} catch(e) {
 console.error("Stopped at",step,e.name)
 process.exitCode=1
} finally {await browser.close()}
