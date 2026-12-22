// Build locally with "bun clients/slint/package.ts macos" or "... windows".
// A release never enables the preview feature or reads the sandbox CA.
import { appendFileSync, copyFileSync, mkdirSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { homedir } from "node:os";
import { spawnSync } from "node:child_process";
import { notices } from "../notices";
import { checkBundle, macExecutables, setMacModes, verifyLoader, webViewLoader } from "./archive";

const platform=process.argv[2];
if(!["macos","windows"].includes(platform)) throw new Error("Choose macos or windows.");
const mac=platform==="macos";
if(mac && process.platform!=="darwin") throw new Error("Use a Mac with the macOS 27 SDK.");
const dir=import.meta.dir;
const root=resolve(dir,"../..");
const nativeWindows=process.platform==="win32";
const arch=mac?(process.arch==="arm64"?"aarch64":"x86_64"):"x86_64";
const target=mac?arch+"-apple-darwin":nativeWindows?"x86_64-pc-windows-msvc":"x86_64-pc-windows-gnu";
const label=platform+"-"+(arch==="aarch64"?"arm64":"x64");
const folder=join(root,"build/slint",label);
const product=join(folder,mac?"Rble.app":"Rble");
const bin=mac?join(product,"Contents/MacOS"):product;
const resources=mac?join(product,"Contents/Resources"):join(product,"Notices");
const asset=join(root,"clients/assets");
const version=Bun.TOML.parse(readFileSync(join(dir,"Cargo.toml"),"utf8")).package.version;
const build=readFileSync(join(dir,"build-number.txt"),"utf8").trim();
if(!/^\d+$/.test(build))throw new Error("Invalid build counter");
const env={...process.env} as Record<string,string>;
delete env.SDKROOT;
delete env.CARGO_TARGET_DIR;
// Keep the build account and checkout directory out of panic locations.
const flags = env.CARGO_ENCODED_RUSTFLAGS?.split("\x1f") ?? env.RUSTFLAGS?.split(/\s+/).filter(Boolean) ?? [];
for (const [source, label] of [[homedir(), "/build"], [root, "/rble"]])
  flags.push("--remap-path-prefix=" + source + "=" + label);
env.CARGO_ENCODED_RUSTFLAGS = flags.join("\x1f");
if (!nativeWindows) {
  // The bundled codec also embeds __FILE__ in its diagnostics.
  const map = "-ffile-prefix-map=" + homedir() + "=/build";
  for (const key of ["CFLAGS", "CXXFLAGS"])
    env[key] = [env[key], map].filter(Boolean).join(" ");
}
if(mac){
  const sdk=run("xcrun",["--sdk","macosx","--show-sdk-version"],true);
  if(!/^27\.\d+(?:\.\d+)?$/.test(sdk)) throw new Error("Select Xcode 27 with DEVELOPER_DIR before packaging.");
  env.MACOSX_DEPLOYMENT_TARGET="26.0";
  env.CARGO_BUILD_BUILD_DIR=join(dir,"target","apple-sdk-"+sdk);
}
if(!mac&&!nativeWindows){
  Object.assign(env,{
    CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER:"x86_64-w64-mingw32-gcc",
    CC_x86_64_pc_windows_gnu:"x86_64-w64-mingw32-gcc",
    CXX_x86_64_pc_windows_gnu:"x86_64-w64-mingw32-g++",
    AR_x86_64_pc_windows_gnu:"x86_64-w64-mingw32-ar",
    CMAKE_GENERATOR:"Unix Makefiles",
    CMAKE_POLICY_VERSION_MINIMUM:"3.5"
  });
}
function run(program:string,args:string[],capture=false,cwd=dir){
  const result=spawnSync(program,args,{cwd,env,encoding:"utf8",stdio:capture?"pipe":"inherit",maxBuffer:64*1024*1024});
  if(result.status!==0) throw new Error(program+" failed during packaging.");
  return result.stdout?.trim()??"";
}
function cargo(...args:string[]){run("rustup",["run","stable","cargo",...args]);}
const credits: [string,string][]=[
  [join(root,"LICENSE"),"LICENSE"],
  [join(asset,"openmoji/LICENSE.txt"),"OpenMoji-License.txt"],
  [join(asset,"openmoji/README.md"),"OpenMoji-Credits.md"],
  [join(asset,"lucide/LICENSE.txt"),"Lucide-License.txt"]
];
const files = mac
  ? [...macExecutables,"Contents/Info.plist","Contents/Resources/AppIcon.icns","Contents/_CodeSignature/CodeResources"]
  : nativeWindows ? ["Rble.exe"] : ["Rble.exe", webViewLoader];
for(const name of [...credits.map(([,to]) => to),"Third-Party.txt"])
  files.push((mac?"Contents/Resources/":"Notices/")+name);
checkBundle(product, files, false);
cargo("fetch","--locked");
cargo("build","--locked","--release","--target",target);
for(const path of [bin,resources]) mkdirSync(path,{recursive:true});
const exe=join(bin,mac?"Rble":"Rble.exe");
copyFileSync(join(dir,"target",target,"release",mac?"rble":"rble.exe"),exe);
const binary = readFileSync(exe);
if (["RBLE_LOCAL_TEST", "RBLE_PREVIEW_DIR", "RBLE_SMOKE"].some(marker => binary.includes(marker)))
  throw new Error("A development-only entry point is present in the desktop binary.");
if (process.platform === "darwin" && binary.includes(homedir() + "/"))
  throw new Error("Local source path in desktop binary. Rebuild cached native dependencies.");
for(const [from,to] of credits)copyFileSync(from,join(resources,to));
notices(dir,target,join(resources,"Third-Party.txt"));
appendFileSync(join(resources,"Third-Party.txt"),"\n\nNowar Rounded CN 0.3.0\n"+readFileSync(join(dir,"fonts","Nowar-LICENSE.txt"),"utf8"));
if(mac){
  // Keep AVFoundation out of the idle UI and audio process. Sign the
  // short-lived encoder before sealing the containing application.
  const helper=join(bin,"RbleMedia");
  run("xcrun",["--sdk","macosx","swiftc","-swift-version","6","-O","-parse-as-library",
    "-target",(arch==="aarch64"?"arm64":"x86_64")+"-apple-macosx26.0",
    "-debug-prefix-map",root+"=/rble",join(dir,"../ios/Sources/ClipEncoder.swift"),
    join(dir,"MediaTool.swift"),join(dir,"Reopen.swift"),"-o",helper]);
  if(readFileSync(helper).includes(homedir()+"/"))throw Error("Local path in encoder");
  run("codesign",["--force","--sign","-","--timestamp=none",helper]);
  const iconset=join(folder,"AppIcon.iconset");
  mkdirSync(iconset,{recursive:true});
  const reference=join(dir,"../macos");
  const plist=join(product,"Contents/Info.plist");
  copyFileSync(join(reference,"Info.plist"),plist);
  run("plutil",["-replace","CFBundleVersion","-string",build,plist]);
  run("plutil",["-replace","CFBundleShortVersionString","-string",version,plist]);
  run("plutil",["-replace","NSMicrophoneUsageDescription","-string","麦克风用于频道内语音通话和 3 秒本地试音。试音内容仅在本机回放。",plist]);
  run("plutil",["-lint",plist]);
  run("xcrun",["--sdk","macosx","swift",join(reference,"AppIcon.swift"),join(asset,"rble.svg"),iconset]);
  run("iconutil",["--convert","icns",iconset,"--output",join(resources,"AppIcon.icns")]);
  for(const executable of [exe,helper]){
    const targetInfo=run("xcrun",["vtool","-show-build",executable],true);
    if(!/minos\s+26\.0\b/.test(targetInfo)||!/sdk\s+27\./.test(targetInfo))
      throw new Error("Expected macOS 27 SDK and deployment target 26.0");
  }
  if(run("otool",["-L",exe],true).split("\n").slice(1).some(line=>!/^\s+\/(System\/Library|usr\/lib)\//.test(line)))
    throw new Error("Unexpected external library in macOS bundle.");
  run("codesign",["--force","--sign","-","--timestamp=none",product]);
  run("codesign",["--verify","--strict",product]);
} else if(!nativeWindows){
  const pe=run("x86_64-w64-mingw32-objdump",["-p",exe],true);
  if(!/DLL Name:\s*WebView2Loader\.dll\b/i.test(pe))
    throw new Error("Review the Windows loader dependency.");
  const graph=JSON.parse(run("rustup",["run","stable","cargo","metadata","--locked","--offline",
      "--format-version","1","--filter-platform",target],true));
  const sdk=graph.packages.filter((p:{name:string})=>p.name==="webview2-com-sys");
  if(sdk.length!==1 || sdk[0].version!=="0.39.1") throw Error("Unexpected WebView2 SDK.");
  const loader=join(dirname(sdk[0].manifest_path),"x64",webViewLoader);
  verifyLoader(loader);
  copyFileSync(loader,join(bin,webViewLoader));
  if(!pe.includes("pei-x86-64")||/DLL Name:\s*(lib(?:winpthread|stdc\+\+|gcc|opus|sqlite)|Qt\d|VCRUNTIME|mfplay\.)/i.test(pe))
    throw new Error("Unexpected x64 runtime dependency.");
}
if(mac) setMacModes(product,files);
else checkBundle(product,files);
if(mac) console.log("Rble.app · checked. Use the signed app to build the installer.");
else run(process.execPath,["--no-env-file",join(dir,"windows-installer.ts"),folder]);
