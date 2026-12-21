import { createHash } from "node:crypto";
import { chmodSync, lstatSync, mkdtempSync, readFileSync, readdirSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";

// A repeated local build can contain old files, links or extra resource forks.
// Check the tree before writing into it, then require the complete layout.
export function checkBundle(root: string, files: string[], complete = true) {
  const missing = new Set(files);
  function visit(relative: string) {
    const path = join(root, relative);
    const stat = lstatSync(path, { throwIfNoEntry: false });
    if (!stat && !relative && !complete) return;
    if (stat?.isFile() && stat.nlink === 1 && missing.delete(relative)) return;
    const prefix = relative ? relative + "/" : "";
    if (!stat?.isDirectory() || !files.some(file => file.startsWith(prefix)))
      throw new Error("Unexpected file or link in desktop bundle.");
    for (const name of readdirSync(path)) visit(prefix + name);
  }
  visit("");
  if (complete && missing.size) throw new Error("Incomplete desktop bundle.");
}

// webview2-com-sys 0.39.1 statically links the loader on MSVC. MinGW
// imports the x64 DLL. Never load or package one from the build machine PATH.
export const webViewLoader = "WebView2Loader.dll";
export function verifyLoader(file:string) {
  if (createHash("sha256").update(readFileSync(file)).digest("hex") !==
      "86545b66cdb0603bc26b626fb9ad610cb6e71f28d468f5ea66df23b03dda96d5")
    throw Error("Unexpected WebView2 loader. Review the locked SDK before packaging.");
}

export const macExecutables = ["Contents/MacOS/Rble", "Contents/MacOS/RbleMedia"];

// The signing workspace stays private even when a restrictive umask is in
// effect. Normalize only the verified bundle destined for /Applications.
export function setMacModes(root: string, files: string[]) {
  if (!macExecutables.every(name => files.includes(name))) throw Error("Missing Mac executable.");
  checkBundle(root, files);
  const folders = new Set([root]);
  for (const file of files) {
    const path = join(root, file);
    chmodSync(path, macExecutables.includes(file) ? 0o755 : 0o644);
    for (let dir = dirname(file); dir !== "."; dir = dirname(dir)) folders.add(join(root, dir));
  }
  for (const folder of folders) chmodSync(folder, 0o755);
}

export function archiveBundle(product: string, files: string[], archive: string) {
  checkBundle(product, files);
  const parent = dirname(product);
  const name = basename(product);
  // ZIP tools may update old archives in place, retaining deleted entries.
  const staging = mkdtempSync(join(dirname(archive), ".package-"));
  const zip = join(staging, basename(archive));
  try {
    const windows = process.platform === "win32";
    // Git Bash may put GNU tar before the system bsdtar. Only the latter writes ZIP.
    const tar = join(process.env.SystemRoot ?? "C:\\Windows", "System32", "tar.exe");
    const cmd = windows ? [tar, "-a", "-cf", zip, name]
      : process.platform === "darwin"
        ? ["ditto", "-c", "-k", "--norsrc", "--noextattr", "--noacl", "--keepParent", name, zip]
        : ["zip", "-q", "-X", "-r", zip, name];
    const built = Bun.spawnSync(cmd, { cwd: parent });
    if (!built.success) throw new Error("Desktop packaging failed.");
    const list = Bun.spawnSync(windows ? [tar, "-tf", zip] : ["unzip", "-Z1", zip]);
    const entries = list.stdout.toString().trimEnd().split(/\r?\n/).filter(path => !path.endsWith("/"));
    const expected = new Set(files.map(file => name + "/" + file));
    if (!list.success || entries.some(path => !expected.delete(path)) || expected.size)
      throw new Error("Archive contents do not match the desktop bundle.");
    const hash = createHash("sha256").update(readFileSync(zip)).digest("hex");
    writeFileSync(zip + ".sha256", hash + "  " + basename(archive) + "\n");
    renameSync(zip, archive);
    renameSync(zip + ".sha256", archive + ".sha256");
    return hash;
  } finally {
    rmSync(staging, { recursive: true, force: true });
  }
}
