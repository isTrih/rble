// Build the same session and voice engine as the native Apple and Slint clients.
// Keep Android's ABI and minimum API explicit for C, C++, Rust and the APK.
import { copyFileSync, existsSync, rmSync, mkdirSync, appendFileSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { notices } from "../notices";
import { vectors } from "./vectors";

const [profile, api, destination] = process.argv.slice(2);
if (!["debug","release"].includes(profile) || !/^\d{2}$/.test(api) || !destination) throw Error("Use the Gradle build");
const release = profile==="release";
const root=resolve(import.meta.dir,"../..");
const target="aarch64-linux-android";
const sdk=process.env.ANDROID_HOME ?? process.env.ANDROID_SDK_ROOT;
if (!sdk) throw Error("Set ANDROID_HOME");
const ndk=join(sdk,"ndk","29.0.14206865");
const host={darwin:"darwin-x86_64",linux:"linux-x86_64"}[process.platform as string];
if (!host) throw Error("Build on macOS or Linux");
const tools=join(ndk,"toolchains/llvm/prebuilt",host,"bin");
const cc=join(tools,"aarch64-linux-android"+api+"-clang");
if(!existsSync(cc)) throw Error("Install NDK 29.0.14206865");
const assets=resolve(destination,"assets");
const libs=resolve(destination,"libs/arm64-v8a");
if (resolve(destination) !== join(import.meta.dir,"app/build/generated/rust",profile)) throw Error("Unexpected output path");
const brand=join(destination,"res","drawable-nodpi");
mkdirSync(brand,{recursive:true});
copyFileSync(join(root,"clients/ios/Assets.xcassets/AppIcon.appiconset/Rble.png"),join(brand,"rble.png"));
copyFileSync(join(root,"clients/assets/DeviceMarks.xcassets/ProfileHills.imageset/hills.png"),join(brand,"profile_hills.png"));
// The list of generated drawables may shrink between builds.
rmSync(join(destination,"res","drawable"),{recursive:true,force:true});
vectors(destination);
for (const dir of [assets,libs]) mkdirSync(dir,{recursive:true});
const flags=["-C","link-arg=-Wl,-z,max-page-size=16384"];
if(release)flags.push("--remap-path-prefix="+process.env.HOME+"=/build","--remap-path-prefix="+root+"=/rble");
const env={...process.env,
  ANDROID_NDK_HOME:ndk,ANDROID_PLATFORM:"android-"+api,ANDROID_ABI:"arm64-v8a",ANDROID_STL:"c++_static",
  CC_aarch64_linux_android:cc,CXX_aarch64_linux_android:cc+"++",AR_aarch64_linux_android:join(tools,"llvm-ar"),
  CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER:cc,CARGO_BUILD_JOBS:process.env.CARGO_BUILD_JOBS??"4",
  CARGO_ENCODED_RUSTFLAGS:flags.join("\x1f"), CMAKE_GENERATOR:"Unix Makefiles",CMAKE_POLICY_VERSION_MINIMUM:"3.5",
  CARGO_TARGET_DIR:join(root,"target"),
};
if (release) {
  env.CFLAGS_aarch64_linux_android="-ffile-prefix-map="+process.env.HOME+"=/build";
  env.CXXFLAGS_aarch64_linux_android=env.CFLAGS_aarch64_linux_android;
}
const build=Bun.spawnSync(["rustup","run",process.env.RBLE_RUST_TOOLCHAIN??"stable","cargo","rustc",
  "--locked","--target",target,"-p","rble-desktop","--crate-type","cdylib",...(release?["--release"]:[]),
  // Oboe links libc++_static. Resolve its ABI at link time so missing NDK
  // symbols fail the build instead of surfacing only on System.loadLibrary.
  "--","-C","link-arg=-lc++abi","-C","link-arg=-Wl,-z,defs"],
  {env,cwd:root,stdout:"inherit",stderr:"inherit"});
if(build.exitCode!==0)process.exit(1);
const lib=join(libs,"librble_desktop.so");
copyFileSync(join(root,"target",target,profile,"librble_desktop.so"),lib);
const elf=Bun.spawnSync([join(tools,"llvm-readelf"),"-l","--dyn-syms","--notes",lib],{cwd:root});
const report=elf.stdout.toString();
const ident=report.match(/NT_ANDROID_TYPE_IDENT\s+description data: ([0-9a-f]{2}) 00 00 00/i);
if (!elf.success || !ident || parseInt(ident[1],16)!==Number(api))
  throw Error("The JNI library does not match the APK minimum SDK");
const loads=report.split("\n").filter(s=>s.trimStart().startsWith("LOAD "));
if(!loads.length|| loads.some(line=>!(Number(line.trim().split(/\s+/).at(-1))>=16384))
   || !["start","send"].every(method=>report.includes("Java_com_chaozj_rble_Native_"+method)))
  throw Error("Check 16 KiB ELF alignment and JNI entry points");
const emoji=join(root,"clients/assets/tossface");
rmSync(join(assets,"OpenMoji.ttf"),{force:true});
copyFileSync(join(emoji,"TossFaceFontWeb.otf"),join(assets,"TossFaceFontWeb.otf"));
const credits=join(assets,"Third-Party.txt");
if(release) notices(join(root,"clients/desktop"),target,credits);
else copyFileSync(join(root,"LICENSE"),credits);
for (const file of [join(root,"clients/assets/lucide/LICENSE.txt"),join(emoji,"README.md"),...(release?[join(root,"LICENSE")]:[join(emoji,"LICENSE.txt")])])
  appendFileSync(credits,"\n\n"+readFileSync(file,"utf8"));
