import { existsSync, readFileSync, mkdtempSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { createHash } from "node:crypto";
import { checkBundle, verifyLoader, webViewLoader } from "./archive";

const here=import.meta.dir;
const version=Bun.TOML.parse(readFileSync(join(here,"Cargo.toml"),"utf8")).package.version;
const build=readFileSync(join(here,"build-number.txt"),"utf8").trim();
if(!/^\d+\.\d+\.\d+$/.test(version)||!/^\d+$/.test(build)) throw Error("Invalid version");
const folder=process.argv[2]?resolve(process.argv[2]):resolve(here,"../../build/slint/windows-x64");
const product=join(folder,"Rble");
const files=["Rble.exe",...["LICENSE","TossFace-License.txt","TossFace-Credits.md","Lucide-License.txt","Third-Party.txt"].map(f=>"Notices/"+f)];
const loader=join(product,webViewLoader);
const dynamic=existsSync(loader);
if(dynamic) files.push(webViewLoader);
checkBundle(product,files);
if(dynamic) verifyLoader(loader);
if(process.platform!=="win32"&&!dynamic) throw Error("MinGW setup requires the verified WebView2 loader.");
const delta=process.argv.includes("--delta-target");
const name="Rble-"+version+"-"+build+"-windows-x64-"+(delta?"update":"setup")+".exe";
const staging=mkdtempSync(join(folder,".setup-"));
try {
  const windows=process.platform==="win32";
  const opt=windows?"/":"-";
  const compiler=process.env.MAKENSIS??"makensis";
  const file=join(staging,name);
  const args=["V3","INPUTCHARSET","UTF8","DVERSION="+version,"DBUILD="+build,"DSOURCE="+product,"DOUTPUT="+file];
  if(delta)args.push("DRBLE_DELTA");
  if(dynamic)args.push("DRBLE_WEBVIEW_LOADER");
  const result=Bun.spawnSync([compiler,...args.map(v=>v==="UTF8"?v:opt+v),"setup.nsi"],{cwd:here,stdout:"pipe",stderr:"pipe"});
  if(!result.success) { console.error(result.stderr.toString().slice(-1200));throw Error("NSIS failed"); }
  const bytes=readFileSync(file);
  if(bytes.toString("ascii",0,2)!=="MZ" || bytes.length<1024*1024) throw Error("Invalid installer");
  const hash=createHash("sha256").update(bytes).digest("hex");
  writeFileSync(file+".sha256",hash+"  "+name+"\n");
  renameSync(file,join(folder,name));
  renameSync(file+".sha256",join(folder,name+".sha256"));
  console.log(name,bytes.length,hash);
} finally { rmSync(staging,{recursive:true,force:true}); }
