// Run after installing a Debug build on a dedicated iOS 18+ simulator.
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { spawnSync } from "node:child_process";

const [device, path, ...flags] = process.argv.slice(2);
if (!device?.match(/^[0-9a-f-]{36}$/i) || !path) throw Error("Expected simulator UUID and private sandbox directory.");
const sandbox = resolve(path);
const bundle = "com.chaozj.rble";
const admin = flags.includes("--admin");
const screenshots = flags.includes("--screenshots");
const activity = flags.includes("--activity");
const media = flags.includes("--media");
const expire = flags.includes("--expire");
const suspend = flags.includes("--suspend") || expire;
const switchApps = suspend || flags.includes("--background");
function simulator(args:string[], extra:Record<string,string> = {}) {
  const result = spawnSync("xcrun", ["simctl", ...args], {
    encoding: "utf8", env: {...process.env, ...extra}, timeout: 30000
  });
  if (result.status !== 0) throw Error("simctl " + args[0] + " failed");
  return result.stdout.trim();
}

const data = simulator(["get_app_container", device, bundle, "data"]);
if (!data.includes("/CoreSimulator/Devices/") || !data.includes("/Containers/Data/Application/")) {
  throw Error("Unexpected simulator directory");
}
const dir = mkdtempSync(join(data, "Library/Caches/RbleTest-"));
try {
  mkdirSync(join(dir, "certificates"));
  copyFileSync(join(sandbox, "certificates/ca.pem"), join(dir, "certificates/ca.pem"));
  if(media&&existsSync(join(sandbox,"welcome.wasm"))) copyFileSync(join(sandbox,"welcome.wasm"),join(dir,"welcome.wasm"));
  if(media) for(const name of ["photo.png","sample.mp4"]) copyFileSync(join(sandbox,name),join(dir,name));
  const input = join(sandbox, "private", admin ? "test-owner.local" : "member.invite");
  copyFileSync(input, join(dir, "login.local"));
  chmodSync(join(dir, "login.local"), 0o600);
  const processName = simulator(["launch", "--terminate-running-process", device, bundle, "-AppleLanguages", "(zh-Hans)"], {
    SIMCTL_CHILD_RBLE_LOCAL_TEST: dir,
    SIMCTL_CHILD_RBLE_SMOKE: "1",
    SIMCTL_CHILD_RBLE_ORNAMENTS: flags.includes("--ornaments") ? "1" : "0",
    SIMCTL_CHILD_RBLE_MEDIA: media ? "1" : "0",
    SIMCTL_CHILD_RBLE_SMOKE_OWNER: admin ? "1" : "0",
    SIMCTL_CHILD_RBLE_SWITCH_APPS: switchApps ? "1" : "0",
    SIMCTL_CHILD_RBLE_EXPIRE: expire ? "1" : "0",
    SIMCTL_CHILD_RBLE_LIVE_ACTIVITY: activity ? "1" : "0",
    SIMCTL_CHILD_RBLE_NAVIGATION: flags.includes("--navigation") ? "1" : "0",
    SIMCTL_CHILD_RBLE_SCREENSHOT: screenshots ? "1" : "0"
  });
  const result = join(dir, "result");
  let captured = false, checked = false, switched = false;
  const saved = new Set<string>();
  const started = Date.now();
  while (!existsSync(result) && Date.now() - started < (switchApps ? 110000 : 60000)) {
    if (screenshots) for(const stage of ["home","chat","joined","forum","manager","thread","located","find"]){
      if(!saved.has(stage)&&existsSync(join(dir,stage))){
        await Bun.sleep(600);
        simulator(["io",device,"screenshot",join(sandbox,"ios-"+stage+".png")]);
        if(stage==="manager") writeFileSync(join(dir,"manager-captured"),"done",{mode:0o600});
        if(["chat","joined","located","find"].includes(stage)) writeFileSync(join(dir,stage+"-captured"),"done",{mode:0o600});
        saved.add(stage);
      }
    }
    if (switchApps && !switched && existsSync(join(dir, "switch"))) {
      const capability = readFileSync(join(dir, "picture"), "utf8");
      if(["ready","unsupported","unavailable"].includes(capability))console.log("AVKit capability: "+capability);
      simulator(["launch", device, "com.apple.Preferences"]);
      if (suspend) {
        await Bun.sleep(5000);
        // Pause only this freshly launched simulator app. Exercise the
        // client heartbeat window or the server's longer idle deadline.
        const pid = Number(processName.match(/^com\.chaozj\.rble: (\d+)$/)?.[1]);
        const ownsProcess = () => {
          if (!Number.isSafeInteger(pid) || pid < 2) return false;
          const executable = spawnSync("/bin/ps", ["-p", String(pid), "-o", "comm="], { encoding: "utf8" }).stdout.trim();
          return executable.includes("/CoreSimulator/Devices/" + device + "/") && executable.endsWith("/Rble.app/Rble");
        };
        if (!ownsProcess()) throw Error("Could not verify simulator app process.");
        process.kill(pid, "SIGSTOP");
        try { await Bun.sleep(expire ? 42000 : 21000); }
        finally { if (ownsProcess()) process.kill(pid, "SIGCONT"); }
        await Bun.sleep(9000);
      } else {
        await Bun.sleep(5000);
        if (screenshots && activity) simulator(["io", device, "screenshot", join(sandbox, "ios-island.png")]);
        await Bun.sleep(30000);
      }
      const resumed = simulator(["launch", device, bundle]);
      if (resumed !== processName) throw Error("App process was replaced during background test.");
      switched = true;
    }
    if (screenshots && !admin && !checked && existsSync(join(dir, "checked"))) {
      await Bun.sleep(600);
      simulator(["io", device, "screenshot", join(sandbox, "ios-check.png")]);
      checked = true;
    }
    if (screenshots && !captured && existsSync(join(dir, "room"))) {
      await Bun.sleep(800);
      simulator(["io", device, "screenshot", join(sandbox, admin ? "ios-admin.png" : "ios-room.png")]);
      captured = true;
    }
    await Bun.sleep(100);
  }
  if (!existsSync(result)) throw Error("Simulator smoke test timed out.");
  const outcome = readFileSync(result, "utf8");
  if (outcome !== "PASS") throw Error(/^FAIL [a-z ]+$/.test(outcome) ? outcome : "Smoke test failed");
  if (switchApps && !switched) throw Error("App switch was not exercised.");
  if (switchApps) console.log("PASS listen-only media, duplex speaker configuration, simulated HFP handoff, missing headset rejection, playback callbacks, output recovery, transient focus, draft and call continuity");
  if(media) {
    const sizes=readFileSync(join(dir,"movie-bytes"),"utf8");
    if(!/^\d+ \d+$/.test(sizes))throw Error("Simulator video metrics");
    console.log("PASS iOS local compression, audio track and dimensions, input/output bytes", sizes);
  }
  if (activity) console.log("PASS Live Activity creation, channel switch, privacy toggle and immediate dismissal");
  if (flags.includes("--navigation")) console.log("PASS iOS visible send, nested quote return, local find, withdrawal, paragraph restore across chats, preserved draft and voice visit");
  if (expire) console.log("PASS 42s suspended, real server expiry, recovered room and visit, live playback, no mic");
  else if (switched) console.log("PASS 35s app switch" + (suspend ? " (21s suspended)" : "") + ", same process / session / visit, no reconnect, live playback, no mic");
  console.log("PASS iOS light appearance, switcher privacy, actual output mapping, " + (admin ? "admin and pin" : "member") + ", anonymous checks, cancellation, interruption during reconnect, headset privacy, TLS, UDP, diagnostics, tunnel recovery, profile, IP privacy, devices, pre-voice chat, quote, edit, withdraw, move, logout");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
