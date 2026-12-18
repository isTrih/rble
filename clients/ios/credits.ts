import { notices } from "../notices";
import { resolve } from "node:path";
notices(resolve(import.meta.dir,"../desktop"),"aarch64-apple-ios",process.argv[2]);
