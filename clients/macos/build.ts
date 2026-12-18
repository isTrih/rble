// Native macOS 26 application bundle. No package manager or web runtime at launch.
import { join, resolve } from "node:path";
import { mkdirSync, copyFileSync, readdirSync } from "node:fs";
import { spawnSync } from "node:child_process";
const root = resolve(import.meta.dir, "../..");
const release = process.argv.includes("--release");
const mode = release ? "release" : "debug";
const arch = process.arch === "arm64" ? "arm64" : "x86_64";
if (process.platform !== "darwin") throw new Error("Run on a Mac with the macOS 26 SDK.");
const target = arch + "-apple-macosx26.0";
const folder = join(root, "build/macos",mode);
const app = join(folder, "Rble.app");
const bin = join(app, "Contents/MacOS");
const resources = join(app, "Contents/Resources");
const icons = join(folder, "AppIcon.iconset");
const env = {...process.env, MACOSX_DEPLOYMENT_TARGET: "26.0"};
delete env.SDKROOT;
delete env.CARGO_TARGET_DIR;
function run(bin: string, args: string[], capture = false):string {
  const child = spawnSync(bin,args,{cwd:root,encoding:"utf8",env,stdio:capture?"pipe":"inherit"});
  if(child.status!==0) throw new Error(bin+" build failed");
  return child.stdout?.trim() ?? "";
}
const sdk=run("xcrun",["--sdk","macosx","--show-sdk-path"],true);
for(const dir of [bin,resources,icons]) mkdirSync(dir,{recursive:true});
run("rustup",["run","stable","cargo","build","--locked","-p","rble-desktop",...(release?["--release"]:[])]);
copyFileSync(join(import.meta.dir,"Info.plist"),join(app,"Contents/Info.plist"));
for (const [from,to] of [
  ["LICENSE","LICENSE"],["clients/assets/rble.svg","rble.svg"],
  ["clients/assets/openmoji/LICENSE.txt","OpenMoji-License.txt"],
  ["clients/assets/openmoji/README.md","OpenMoji-Credits.md"]
]) copyFileSync(join(root,from),join(resources,to));
run("xcrun",["--sdk","macosx","swift","-sdk",sdk,join(import.meta.dir,"AppIcon.swift"),join(resources,"rble.svg"),icons]);
run("iconutil",["--convert","icns",icons,"--output",join(resources,"AppIcon.icns")]);
const sources=join(import.meta.dir,"Sources");
run("xcrun",["--sdk","macosx","swiftc","-target",target,"-sdk",sdk,
  "-swift-version","6","-default-isolation","MainActor","-enable-upcoming-feature","NonisolatedNonsendingByDefault",
  "-parse-as-library","-module-name","Rble",...(release?["-O","-whole-module-optimization"]:["-D","DEBUG","-Onone","-g"]),
  "-import-objc-header",join(root,"clients/desktop/include/Rble.h"),
  ...readdirSync(sources).filter(f=>f.endsWith(".swift")).sort().map(f=>join(sources,f)),
  join(root,"target",mode,"librble_desktop.a"),
  ...["CoreAudio","CoreFoundation","AudioToolbox","Security","SystemConfiguration","CoreServices","AVFoundation"].flatMap(f=>["-framework",f]),
  "-lc++","-Xlinker","-dead_strip","-o",join(bin,"Rble")]);
run("codesign",["--force","--sign","-","--timestamp=none",app]);
run("codesign",["--verify","--strict",app]);
console.log(app);
