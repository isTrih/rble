// Run after installing a Debug build on a dedicated iOS 26 simulator.
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { join, resolve } from "node:path";
import { spawnSync } from "node:child_process";

const [device, path, ...flags] = process.argv.slice(2);
if (!device?.match(/^[0-9a-f-]{36}$/i) || !path) throw Error("Expected simulator UUID and private sandbox directory.");
const sandbox = resolve(path);
const bundle = "com.chaozj.rble";
const admin = flags.includes("--admin");
const screenshots = flags.includes("--screenshots");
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
  const input = join(sandbox, "private", admin ? "test-owner.local" : "member.invite");
  copyFileSync(input, join(dir, "login.local"));
  chmodSync(join(dir, "login.local"), 0o600);
  simulator(["launch", "--terminate-running-process", device, bundle, "-AppleLanguages", "(zh-Hans)"], {
    SIMCTL_CHILD_RBLE_LOCAL_TEST: dir,
    SIMCTL_CHILD_RBLE_SMOKE: "1",
    SIMCTL_CHILD_RBLE_SMOKE_OWNER: admin ? "1" : "0",
    SIMCTL_CHILD_RBLE_SCREENSHOT: screenshots ? "1" : "0"
  });
  const result = join(dir, "result");
  let captured = false, checked = false;
  const started = Date.now();
  while (!existsSync(result) && Date.now() - started < 60000) {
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
  if (outcome !== "PASS") throw Error(/^FAIL [a-z]+$/.test(outcome) ? outcome : "Smoke test failed");
  console.log("PASS iOS " + (admin ? "admin and pin" : "member") + ", anonymous checks, cancellation, interruption during reconnect, headset privacy, TLS, UDP, diagnostics, tunnel recovery, profile, IP privacy, devices, card, quote, edit, withdraw, move, logout");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
