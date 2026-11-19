// Cargo leaves variables in rustflags literal. Resolve local roots only for production builds.
import { existsSync, mkdirSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { spawnSync } from "node:child_process";
import { createRequire } from "node:module";

const project = resolve(import.meta.dirname, "..");
const cli = createRequire(import.meta.url).resolve("@tauri-apps/cli/tauri.js");
const args = process.argv.slice(2);
const env = { ...process.env };
const drives = [];

// Native dependencies embed their input and output paths independently of rustc.
function buildDrive(directory) {
  for (const letter of "ZYXWVUTSRQPONMLKJIHGFED") {
    const drive = letter + ":";
    if (existsSync(drive + "\\")) continue;
    const result = spawnSync("subst.exe", [drive, directory], { stdio: "pipe" });
    if (result.status === 0) {
      drives.push(drive);
      return drive + "\\";
    }
  }
  throw new Error("No drive letter available for the private build paths.");
}

try {
  if (process.platform === "win32" && args[0] === "build") {
    const cargo = resolve(env.CARGO_HOME || join(homedir(), ".cargo"));
    const rustup = resolve(env.RUSTUP_HOME || join(homedir(), ".rustup"));
    const target = resolve(env.CARGO_TARGET_DIR || join(project, "src-tauri", "target"));
    mkdirSync(target, { recursive: true });
    env.CARGO_HOME = buildDrive(cargo);
    env.CARGO_TARGET_DIR = buildDrive(target);
    // AWS-LC canonicalizes its source directory before expanding C __FILE__ assertions.
    const nativeFlags = env.AWS_LC_SYS_CFLAGS || env.CFLAGS || "";
    env.AWS_LC_SYS_CFLAGS = [nativeFlags, "/experimental:deterministic", `/pathmap:${homedir()}=R:\\build`].filter(Boolean).join(" ");
    const flags = env.CARGO_ENCODED_RUSTFLAGS?.split("\x1f") ?? env.RUSTFLAGS?.split(/\s+/).filter(Boolean) ?? [];
    for (const [path, prefix] of [[cargo, "/cargo"], [rustup, "/rustup"], [project, "/altharbor"]]) {
      flags.push(`--remap-path-prefix=${path}=${prefix}`);
    }
    flags.push("-C", "link-arg=/PDBALTPATH:%_PDB%");
    env.CARGO_ENCODED_RUSTFLAGS = flags.join("\x1f");
  }
  const run = spawnSync(process.execPath, [cli, ...args], { env, stdio: "inherit" });
  if (run.error) throw run.error;
  process.exitCode = run.status ?? 1;
} finally {
  for (const drive of drives.reverse()) spawnSync("subst.exe", [drive, "/D"]);
}
