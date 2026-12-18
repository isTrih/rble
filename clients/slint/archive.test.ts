import { expect, test } from "bun:test";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, renameSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { archiveBundle, checkBundle } from "./archive";

const files = ["Rble.exe", "Notices/LICENSE"];
function fixture(check: (product: string, archive: string) => void) {
  const root = mkdtempSync(join(tmpdir(), "rble package "));
  const product = join(root, "Rble");
  try {
    checkBundle(product, files, false);
    mkdirSync(join(product, "Notices"), { recursive: true });
    for (const file of files) writeFileSync(join(product, file), file);
    check(product, join(root, "test.zip"));
    expect(readdirSync(root).some(name => name.startsWith(".package-"))).toBe(false);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test("repeated desktop builds only include the current manifest and sidecar", () => {
  fixture((product, archive) => {
    const old = [...files, "Notices/obsolete"];
    const stale = join(product, old[2]);
    writeFileSync(stale, "obsolete");
    const previous = archiveBundle(product, old, archive);
    expect(() => archiveBundle(product, files, archive)).toThrow("Unexpected file");
    rmSync(stale);
    expect(() => archiveBundle(product, old, archive)).toThrow("Incomplete");
    expect(createHash("sha256").update(readFileSync(archive)).digest("hex")).toBe(previous);
    const hash = archiveBundle(product, files, archive);
    expect(hash).not.toBe(previous);
    expect(createHash("sha256").update(readFileSync(archive)).digest("hex")).toBe(hash);
    expect(readFileSync(archive + ".sha256", "utf8")).toBe(hash + "  test.zip\n");
  });
});

test("a link cannot replace a notices directory before a build", () => {
  fixture((product, archive) => {
    const notices = join(product, "Notices");
    const outside = archive + ".outside";
    renameSync(notices, outside);
    symlinkSync(outside, notices, process.platform === "win32" ? "junction" : "dir");
    expect(() => checkBundle(product, files, false)).toThrow("Unexpected file");
    expect(() => archiveBundle(product, files, archive)).toThrow("Unexpected file");
  });
});
