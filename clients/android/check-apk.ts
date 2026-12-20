// Validate a local package without printing signing identity or binary strings.
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { join, resolve } from "node:path";

const sdk = process.env.ANDROID_HOME;
if (!sdk) throw Error("Set ANDROID_HOME");
const kind = process.argv[2];
if (!["debug", "internal", "release"].includes(kind)) throw Error("Specify debug, internal or release");
const debug = kind === "debug";
const name = debug ? "debug/app-debug" : "release/app-release" + (kind === "release" ? "-unsigned" : "");
const apk = resolve(import.meta.dir, "app/build/outputs/apk", name + ".apk");
const tool = (name: string) => join(sdk, "build-tools", "37.0.0", name);
function run(cmd: string[]) {
  const child = Bun.spawnSync(cmd, {stdout: "pipe", stderr: "pipe", maxBuffer: 256 * 1024 * 1024});
  if (!child.success) throw Error("APK inspection failed at " + cmd[0]);
  return child.stdout;
}
run([tool("zipalign"), "-c", "-P", "16", "4", apk]);
if (kind !== "release") run([tool("apksigner"), "verify", "--min-sdk-version", "29", apk]);
const badging = run([tool("aapt2"), "dump", "badging", apk]).toString();
const id = "com.chaozj.rble" + (kind === "release" ? "" : "." + kind);
if (!badging.includes("package: name='" + id + "'") ||
    !badging.includes("minSdkVersion:'29'") || !badging.includes("targetSdkVersion:'37'") ||
    debug !== badging.includes("application-debuggable") ||
    badging.match(/^native-code: (.+)$/m)?.[1]?.trim() !== "'arm64-v8a'") throw Error("Unexpected package attributes");
const names = run(["unzip", "-Z1", apk]).toString().trim().split("\n");
if (names.some(n => /(^|\/)(\.env|[^/]+\.(?:pem|key|jks|keystore|sqlite))$/i.test(n)) ||
    !names.includes("assets/OpenMoji.ttf") || !names.includes("assets/Third-Party.txt")) throw Error("Review APK resources");
if (!debug) {
  const contents = run(["unzip", "-p", apk, "lib/arm64-v8a/librble_desktop.so", "classes*.dex", "assets/Third-Party.txt"]);
  for (const marker of ["loopback.pem", "qa-invite", "BEGIN PRIVATE KEY", "/Users/", "RBLE_MEDIA_TEST_ROOT"]) {
    if (contents.includes(marker)) throw Error("Review release inputs");
  }
  for (const marker of ["Java_com_chaozj_rble_Native_start", "Java_com_chaozj_rble_Native_send", "Java_com_chaozj_rble_Native_fetchUpdate", "OpenMoji", "libopus"]) {
    if (!contents.includes(marker)) throw Error("Required release assets missing");
  }
}
console.log("PASS " + kind + " · ARM64 · min API 29 · target 37 · 16 KiB · resources and trust");
console.log("SHA-256 " + createHash("sha256").update(readFileSync(apk)).digest("hex"));
