// Run with a verified RustFS binary on PATH or pass its path as the sole argument.
// No cloud credentials or existing bucket are used.
import { chmodSync, mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { randomBytes } from "node:crypto";
import { createServer } from "node:net";

const binary = Bun.which(process.argv[2] || "rustfs");
if (!binary) throw Error("Expected a RustFS binary");
const root = mkdtempSync(join(tmpdir(), "rble-media-"));
chmodSync(root, 0o700);
const listener = createServer();
await new Promise<void>((ok, fail) => listener.once("error", fail).listen(0, "127.0.0.1", ok));
const address = listener.address();
if (!address || typeof address === "string") throw Error("No loopback port");
await new Promise<void>((ok) => listener.close(() => ok()));
const port = String(address.port);
const host = "127.0.0.1:" + port;
const data = join(root, "data");
mkdirSync(data, {mode: 0o700});
for (const [filename, size] of [["access",10],["secret",20]] as const)
  writeFileSync(join(root,filename), randomBytes(size).toString("hex"), {mode:0o600});
const privateEnv = {
  MEDIA_S3_ACCESS_KEY_FILE: join(root,"access"),
  MEDIA_S3_SECRET_KEY_FILE: join(root,"secret"),
  RBLE_TEST_PORT:port,
};
const store = Bun.spawn([binary,"server",data], {
  cwd:root,stdout:"ignore",stderr:"ignore",
  env:{HOME:root,PATH:process.env.PATH,RUSTFS_ADDRESS:host,RUSTFS_CONSOLE_ENABLE:"false",
    RUSTFS_CONSOLE_ADDRESS:"127.0.0.1:0",RUSTFS_REGION:"us-east-1",
    RUSTFS_ACCESS_KEY_FILE:privateEnv.MEDIA_S3_ACCESS_KEY_FILE,
    RUSTFS_SECRET_KEY_FILE:privateEnv.MEDIA_S3_SECRET_KEY_FILE}
});
try {
  let ready = false;
  for (let i=0; i<150 && store.exitCode === null; ++i) {
    try {
      const res = await fetch("http://"+host+"/health",{signal:AbortSignal.timeout(800)});
      if (res.status < 500) {ready = true;break;}
    } catch {}
    await Bun.sleep(200);
  }
  if (!ready) throw Error("Isolated RustFS failed to start");
  const test=Bun.spawn(["cargo","test","--locked","-p","rble-accounts","--test","identity","media::real_store","--","--ignored","--exact"],{
    cwd:join(import.meta.dir,".."), env:{...process.env,...privateEnv},stdout:"inherit",stderr:"inherit",
  });
  if (await test.exited !== 0) process.exitCode=1;
} finally {
  if (store.exitCode === null) store.kill("SIGTERM");
  const stop=setTimeout(()=>{if(store.exitCode===null)store.kill("SIGKILL")},8000);
  await store.exited;
  clearTimeout(stop);
  rmSync(root,{recursive:true,force:true});
}
