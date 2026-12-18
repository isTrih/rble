// Optional parity check. Node is only used to instantiate the historical store.
// Production and routine Rust tests have no dependency on Node or git history.
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { spawnSync } from "node:child_process";
const root=resolve(import.meta.dir,"..");
process.umask(0o077);
const temp=mkdtempSync(join(tmpdir(),"rble-legacy-"));
const env={HOME:process.env.HOME,PATH:process.env.PATH,TMPDIR:process.env.TMPDIR};
try {
  const snapshot=spawnSync("git",["show","ebc573635:accounts/store.mjs"],{cwd:root,env,encoding:"utf8"});
  if(snapshot.status!==0) throw new Error("Fetch the prototype commit before running this optional test.");
  writeFileSync(join(temp,"store.mjs"),snapshot.stdout);
  const source = `
    import {Store} from './store.mjs';
    import {mkdirSync,readFileSync,chmodSync} from 'node:fs';
    process.umask(0o077);
    mkdirSync("private",{mode:0o700});
    const code="test-invite-for-local-only";
    const db=new Store({path:"registry.sqlite",privateDir:"private",env:{RBLE_INVITE_CODE:code,RBLE_INVITE_USES:"64"}});
    const register=(username,inviteCode=code)=>db.register({username,password:"test-only credential 123",inviteCode});
    const owner=await register("LegacyAdmin",readFileSync("private/first-admin.invite","utf8"));
    const invite=db.createInvite(owner.token,{maxUses:2,hours:24});
    await register("跨端成员",invite.code);
    db.manage(owner.token,(await register("DisabledLegacy")).user.id,"disable");
    db.manage(owner.token,(await register("PendingLegacy")).user.id,"reset");
    db.close();
    chmodSync("registry.sqlite",0o600);
  `;
  const run=spawnSync("node",["--input-type=module","-"],{input:source,env,cwd:temp});
  if(run.status!==0) throw new Error("A Node build with node:sqlite and crypto.argon2 is required.");
  const result=spawnSync("rustup",["run","stable","cargo","test","--locked","-p","rble-accounts","--test","identity","actual_node_registry","--","--ignored"],{
    cwd:root,env:{...env,RBLE_LEGACY_FIXTURE:join(temp,"registry.sqlite")}, stdio:"inherit"
  });
  process.exitCode=result.status??1;
} finally {rmSync(temp,{recursive:true,force:true})}
