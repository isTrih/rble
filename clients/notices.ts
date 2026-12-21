// Use cargo-about's SPDX resolver. Never package its raw JSON: it contains
// local source paths and Cargo metadata which do not belong in distributions.
import { dirname, join } from "node:path";
import { readFileSync, writeFileSync } from "node:fs";
import { spawnSync } from "node:child_process";

type Crate = {name:string;version:string;manifest_path:string};
type Report = {
  licenses: {id:string;text:string;used_by:{crate:Crate}[]}[];
  crates: {package:Crate;license:string}[];
};

export function notices(cwd:string, target:string, destination:string) {
  const about=spawnSync("rustup",["run","stable","cargo","about","generate","--frozen",
    "--config",join(import.meta.dir,"slint/about.toml"),"--target",target,"--format","json"],
    {cwd,encoding:"utf8",maxBuffer:64*1024*1024});
  if(about.status!==0) {
    process.stderr.write(about.stderr??"");
    throw new Error("Install cargo-about 0.9.3 with --features cli and fetch locked dependencies.");
  }
  const report: Report=JSON.parse(about.stdout);
  const names=(pkg:Crate)=>pkg.name+" "+pkg.version;
  const watch=target.endsWith("-watchos");
  const parts=["Rble · https://github.com/isTrih/rble","Third-party notices for "+target];
  if(!watch) parts.push("Emoji designed by OpenMoji · https://openmoji.org/ · CC BY-SA 4.0",
    "Fluent Emoji · https://github.com/microsoft/fluentui-emoji · https://github.com/lobehub/fluent-emoji",
    ...["microsoft.txt","lobe.txt"].map(file=>readFileSync(join(import.meta.dir,"assets/fluent",file),"utf8")));
  const own=report.crates.map(v=>v.package);
  const slint=own.find(pkg=>pkg.name==="slint");
  if(slint){
    parts.push("Slint · https://slint.dev/ · SixtyFPS GmbH",own.filter(pkg=>pkg.name.includes("slint")).map(names).join(", "),
      readFileSync(join(dirname(slint.manifest_path),"LICENSES/LicenseRef-Slint-Royalty-free-2.0.md"),"utf8"));
  }
  for (const pkg of own.filter(c=>["audio_thread_priority","option-ext"].includes(c.name))) {
    parts.push(names(pkg)+" · Unmodified source (MPL-2.0)\nhttps://crates.io/crates/"+pkg.name+"/"+pkg.version);
  }
  const opus=own.find(pkg=>pkg.name==="opusic-sys");
  if(!opus) throw new Error("The audio codec is missing from the dependency graph.");
  parts.push("libopus · https://opus-codec.org/",readFileSync(join(dirname(opus.manifest_path),"opus/COPYING"),"utf8"));
  const webp=own.find(pkg=>pkg.name==="libwebp-sys");
  if(!webp&&!watch) throw new Error("The WebP encoder is missing from the dependency graph.");
  if(webp) parts.push("libwebp · https://chromium.googlesource.com/webm/libwebp/",
    ...["COPYING","PATENTS"].map(name=>readFileSync(join(dirname(webp.manifest_path),"vendor",name),"utf8")));
  if(target.endsWith("-android")) parts.push("AndroidX Media3 · https://github.com/androidx/media · Apache License 2.0");
  if(own.some(pkg=>pkg.name==="webview2-com-sys")) parts.push(
    "Microsoft Edge WebView2 Loader · Microsoft Corporation · https://aka.ms/webview2-license/");
  const neteq=own.find(pkg=>pkg.name==="neteq");
  if(!neteq) throw new Error("WebRTC time-stretch dependency missing.");
  parts.push("NetEq · WebRTC",readFileSync(join(dirname(neteq.manifest_path),"LICENSE-WEBRTC"),"utf8"));
  for(const license of report.licenses) {
    const users=license.used_by.map(v=>names(v.crate)).sort();
    parts.push(license.id+"  ·  "+users.join(", "),license.text.trim());
  }
  const output=parts.join("\n\n")+"\n";
  if(!output.includes("Apache License")||!output.includes("MIT")||output.includes("/Users/"))throw new Error("Review third-party attribution.");
  writeFileSync(destination,output);
}
