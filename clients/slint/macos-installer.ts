// Package the already signed app. Keep notarization credentials out of this
// step. --check builds, expands and checks a disposable unsigned installer.
import {mkdtempSync, lstatSync, mkdirSync, readFileSync, rmSync, renameSync, writeFileSync} from "node:fs";
import {join, resolve} from "node:path";
import {gunzipSync, gzipSync} from "node:zlib";
import {checkBundle, macExecutables as executables, setMacModes} from "./archive";

const here=import.meta.dir;
const checkOnly=process.argv[2]==="--check";
const delta=process.argv.includes("--delta-target");
const args=process.argv.slice(checkOnly?3:2).filter(v=>v!=="--delta-target");
if(process.platform!=="darwin" || args.length!==2) throw Error("Use a Mac and supply Rble.app and an output directory.");
const app=resolve(args[0]), dir=resolve(args[1]);
const version=Bun.TOML.parse(readFileSync(join(here,"Cargo.toml"),"utf8")).package.version;
const build=readFileSync(join(here,"build-number.txt"),"utf8").trim();
if(!/^\d+\.\d+\.\d+$/.test(version)||!/^[1-9]\d*$/.test(build))throw Error("Invalid build");
const name="Rble-"+version+"-"+build+"-macos-arm64"+(delta?"-update":"")+".pkg";
const bundle="top.trih.rble";
const identifier=bundle+".pkg";
const files=[...executables,"Contents/Info.plist","Contents/_CodeSignature/CodeResources",
    // Stapler adds the notarization ticket separately from the code signature.
    ...checkOnly ? [] : ["Contents/CodeResources"],
    ...["AppIcon.icns","LICENSE","TossFace-License.txt","TossFace-Credits.md","Lucide-License.txt","Third-Party.txt"].map(f=>"Contents/Resources/"+f)];
const run=(tool:string,params:string[],stderr=false) => {
  const p=Bun.spawnSync([tool,...params],{stdout:"pipe",stderr:"pipe",timeout:120000});
  if(!p.success)throw Error("Installer check failed in "+tool);
  return (stderr?p.stderr:p.stdout).toString().trim();
};
function verify(path:string){
  checkBundle(path,files);
  const plist=join(path,"Contents/Info.plist");
  const attr=(key:string)=>run("plutil",["-extract",key,"raw",plist]);
  if(attr("CFBundleIdentifier")!==bundle || attr("CFBundleVersion")!==build ||
    attr("CFBundleShortVersionString")!==version || attr("LSMinimumSystemVersion")!=="26.0")throw Error("Wrong app or build.");
  for (const part of executables) {
    const exe=join(path,part);
    if ((lstatSync(exe).mode&0o555)!==0o555 || run("lipo",["-archs",exe])!=="arm64")
      throw Error("Missing executable permission or wrong architecture.");
  }
  run("codesign",["--verify","--deep","--strict",path]);
  if(!checkOnly) run("xcrun",["stapler","validate",path]);
}
verify(app);
const signing:string[]=[];
let team="";
if(!checkOnly){
  run("spctl",["--assess","--type","execute",app]);
  const record=run("codesign",["--display","--verbose=4",app],true);
  team=record.match(/^TeamIdentifier=([A-Z0-9]{10})$/m)?.[1]??"";
  if(!team||!record.includes("Authority=Developer ID Application:"))throw Error("Developer ID required.");
  const helper=run("codesign",["--display","--verbose=4",join(app,"Contents/MacOS/RbleMedia")],true);
  if(!helper.includes("TeamIdentifier="+team) || !helper.includes("Authority=Developer ID Application:") ||
     !helper.includes("(runtime)") || !helper.includes("Timestamp="))throw Error("Verify media helper signing.");
  const identities=run("security",["find-identity","-v","-p","basic"]).split("\n")
    .filter(s=>s.includes("Developer ID Installer:")&&s.includes("("+team+")"));
  const identity=identities[0]?.match(/\b[A-F0-9]{40}\b/)?.[0];
  if(!identity)throw Error("Matching installer identity is unavailable.");
  signing.push("--sign",identity,"--timestamp");
}
const path=join(dir,name);
if(!checkOnly && lstatSync(path,{throwIfNoEntry:false}))throw Error("Refusing to overwrite an existing installer.");
const temp=mkdtempSync(join(dir,".pkg-"));
try {
  const root=join(temp,"root");
  const copy=join(root,"Rble.app");
  const contents=join(temp,"components.plist");
  const resources=join(temp,"resources");
  const spec=join(temp,"Distribution.xml");
  const result=join(temp,name);
  mkdirSync(root);mkdirSync(resources);
  run("ditto",["--noacl","--noextattr","--norsrc",app,copy]);
  setMacModes(copy,files);
  verify(copy);
  run("pkgbuild",["--analyze","--root",root,contents]);
  for(const [k,t,v] of [["BundleIsRelocatable","-bool","false"],["BundleIsVersionChecked","-bool","true"],
      ["BundleOverwriteAction","-string","upgrade"]])
    run("plutil",["-replace","0."+k,t,v,contents]);
  run("pkgbuild",["--root",root,"--component-plist",contents,"--ownership","recommended",
     "--identifier",identifier,"--version",version+"."+build,"--install-location","/Applications",join(temp,"App.pkg")]);
  if(delta){
    // Preserve every CPIO byte and the BOM. Gzip stored blocks let the external
    // dictionary match the running Mach-O. Sign the final package afterwards.
    const component=join(temp,"App.pkg"), unpacked=join(temp,"component");
    run("pkgutil",["--expand",component,unpacked]);
    const payload=join(unpacked,"Payload");
    const contents=gunzipSync(readFileSync(payload));
    const stored=gzipSync(contents,{level:0});
    if(!gunzipSync(stored).equals(contents) || stored.length<contents.length)
      throw Error("Unexpected delta payload.");
    writeFileSync(payload,stored);
    renameSync(component, join(temp,"original.pkg"));
    run("pkgutil",["--flatten",unpacked,component]);
  }
  for(const [file,title,text] of [
    ["welcome","安装 Rble","将在「应用程序」中安装 Rble "+version+" 预览版 "+build+"。请先退出正在运行的 Rble。登录状态和声音设置将保留。"],
    ["done","Rble 已安装","从客户端发起更新时，Rble 将自动重开。首次安装请在「应用程序」中打开 Rble。"]
  ])writeFileSync(join(resources,file+".html"),'<!doctype html><meta charset="utf-8"><style>body{font:14px -apple-system;line-height:1.65;color:CanvasText;color-scheme:light dark}h1{font-size:21px}</style><h1>'+title+'</h1><p>'+text+'</p>');
  writeFileSync(spec,`<?xml version="1.0" encoding="utf-8"?>
<installer-gui-script minSpecVersion="2">
  <title>Rble</title>
  <options customize="never" require-scripts="false" hostArchitectures="arm64"/>
  <domains enable_anywhere="false" enable_currentUserHome="false" enable_localSystem="true"/>
  <volume-check><allowed-os-versions><os-version min="26.0"/></allowed-os-versions></volume-check>
  <welcome file="welcome.html" mime-type="text/html"/>
  <conclusion file="done.html" mime-type="text/html"/>
  <choices-outline><line choice="Rble"/></choices-outline>
  <choice id="Rble" title="Rble"><pkg-ref id="${identifier}"/></choice>
  <pkg-ref id="${identifier}" version="${version}.${build}" onConclusion="none">App.pkg</pkg-ref>
  <pkg-ref id="${identifier}"><must-close><app id="${bundle}"/></must-close></pkg-ref>
</installer-gui-script>`);
  run("productbuild",["--distribution",spec,"--package-path",temp,"--resources",resources,...signing,result]);
  if(!checkOnly && !run("pkgutil",["--check-signature",result]).includes("("+team+")"))
    throw Error("Installer identity mismatch.");
  const unpack=join(temp,"expanded");
  run("pkgutil",["--expand-full",result,unpack]);
  const installed=join(unpack,"App.pkg","Payload","Rble.app");
  verify(installed);
  const info=readFileSync(join(unpack,"App.pkg","PackageInfo"),"utf8");
  if(!info.includes('install-location="/Applications"') || !info.includes('identifier="'+identifier+'"') ||
     info.includes("<scripts>") || info.includes("<relocate>"))throw Error("Unexpected placement or scripts.");
  if(checkOnly) console.log("PASS macOS disposable installer and expanded app");
  else {
    renameSync(result,path);
    console.log("PASS signed macOS installer and expanded app",name);
  }
} finally { rmSync(temp,{recursive:true,force:true}); }
