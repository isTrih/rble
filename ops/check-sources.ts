// Confirm the Linux image builds the relay and no upstream desktop code.
import assert from "node:assert/strict";
import { relative, resolve } from "node:path";

const root = resolve(import.meta.dir, "..");
const commands: { directory: string; file: string }[] =
  await Bun.file(resolve(root, "build/compile_commands.json")).json();
const paths = commands.map(row => relative(root, resolve(row.directory, row.file)));
assert(paths.includes("src/murmur/Server.cpp"));
assert(paths.includes("src/murmur/AccountRegistry.cpp"));
const reference = /^(?:src\/mumble|plugins|overlay|overlay_gl|overlay_winx64|macx\/osax|clients)\//;
assert(!paths.some(file => reference.test(file)), "Unexpected desktop source in the voice build.");
console.log("Checked", paths.length, "server build units.");
