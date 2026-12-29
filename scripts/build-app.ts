#!/usr/bin/env bun
// Builds the standalone macOS bundle; the private workspace also enters here.
import { createHash } from "node:crypto";
import { cpSync, existsSync, mkdirSync, readFileSync, readdirSync, renameSync, rmSync, chmodSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { parseArgs } from "node:util";

const root = resolve(import.meta.dir, "..");
const rustVersion = "1.100.1";
const cmakeVersion = "4.1.2";
const cmakeSha = "415396a7320856c64bd27ca00950b2bbb161604bff60ae5ebf256e2ca08b81ab";
const rustupSha = "217d1f3386b158fa54c14e234bf59b060abfb955d511e2603e94ace0467796f8";

function run(args: string[], env = process.env, cwd = root): string {
  const result = Bun.spawnSync(args, { cwd, env, stdin: "ignore", stdout: "pipe", stderr: "inherit" });
  if (result.exitCode !== 0) throw new Error(`${args[0]} failed (exit ${result.exitCode})`);
  return result.stdout.toString().trim();
}

function git(args: string[]): string {
  const result = Bun.spawnSync(["git", ...args], { cwd: root, stdout: "pipe", stderr: "ignore" });
  return result.exitCode === 0 ? result.stdout.toString().trim() : "";
}

export function versionInfo(env: NodeJS.ProcessEnv, tag: string, count: string, revision: string, dirty: boolean) {
  return {
    version: env.HEN_VERSION || tag.replace(/^v/, "") || "0.0.0",
    build: env.HEN_BUILD || count || "0",
    revision: env.HEN_REVISION || (revision ? `${revision}${dirty ? "-dirty" : ""}` : "dev"),
  };
}

export function verifyTeam(details: string, expected: string | undefined) {
  if (expected && !details.split(/\r?\n/).includes(`TeamIdentifier=${expected}`)) {
    throw new Error("signed bundle team identifier did not match HEN_EXPECTED_TEAM");
  }
}

function checkHash(file: string, expected: string) {
  if (createHash("sha256").update(readFileSync(file)).digest("hex") !== expected) {
    throw new Error(`checksum mismatch: ${file}`);
  }
}

async function main() {
  const { values } = parseArgs({ options: { help: { type: "boolean" }, prepare: { type: "boolean" } }, strict: true });
  if (values.help) {
    console.log("Usage: bun scripts/build-app.ts [--prepare]\nBuild Hen.app, or prepare Rust and CMake only.\nEnvironment: HEN_APP, HEN_BUILD_DIR, HEN_SIGN_IDENTITY (default: -), HEN_EXPECTED_TEAM,\nHEN_VERSION, HEN_BUILD, HEN_REVISION, RUSTUP_HOME, CARGO_HOME, CARGO_TARGET_DIR, RUSTUP_INIT.");
    return;
  }
  if (process.platform !== "darwin" || process.arch !== "arm64") throw new Error("Hen requires Apple Silicon macOS");
  const build = resolve(process.env.HEN_BUILD_DIR || join(root, ".build"));
  const cargoHome = resolve(process.env.CARGO_HOME || join(build, "cargo-home"));
  const rustupHome = resolve(process.env.RUSTUP_HOME || join(build, "rustup-home"));
  const target = resolve(process.env.CARGO_TARGET_DIR || join(build, "cargo-target"));
  const rustupInit = resolve(process.env.RUSTUP_INIT || join(build, "rust-toolchain/rustup-init"));
  const cmakeVenv = join(build, "engine/cmake-venv");
  const env = { ...process.env, RUSTUP_HOME: rustupHome, CARGO_HOME: cargoHome,
    RUSTUP_TOOLCHAIN: rustVersion, CARGO_TARGET_DIR: target, MACOSX_DEPLOYMENT_TARGET: "15.0",
    PATH: `${cargoHome}/bin:${cmakeVenv}/bin:${process.env.PATH}` };
  mkdirSync(build, { recursive: true });
  if (!existsSync(join(rustupHome, `toolchains/${rustVersion}-aarch64-apple-darwin/bin/rustc`))) {
    mkdirSync(dirname(rustupInit), { recursive: true });
    if (!existsSync(rustupInit)) {
      run(["curl", "--fail", "--location", "--silent", "--show-error", `https://static.rust-lang.org/rustup/archive/1.29.4/aarch64-apple-darwin/rustup-init`, "-o", rustupInit]);
    }
    checkHash(rustupInit, rustupSha);
    chmodSync(rustupInit, 0o700);
    run([rustupInit, "-y", "--no-modify-path", "--profile", "minimal", "--default-toolchain", rustVersion], env);
  }
  if (!existsSync(join(cmakeVenv, "bin/cmake"))) {
    const wheels = join(build, "engine/cmake-wheels");
    const wheel = join(wheels, `cmake-${cmakeVersion}-py3-none-macosx_10_10_universal2.whl`);
    mkdirSync(wheels, { recursive: true });
    if (!existsSync(wheel)) run(["python3", "-m", "pip", "download", "--disable-pip-version-check", "--no-deps", "--only-binary=:all:", "--dest", wheels, `cmake==${cmakeVersion}`]);
    checkHash(wheel, cmakeSha);
    run(["python3", "-m", "venv", cmakeVenv]);
    run([join(cmakeVenv, "bin/python"), "-m", "pip", "install", "--disable-pip-version-check", "--no-deps", "--no-index", "--find-links", wheels, `cmake==${cmakeVersion}`]);
  }
  if (values.prepare) return;
  const version = versionInfo(process.env, git(["describe", "--tags", "--abbrev=0", "--match", "[0-9]*", "--match", "v[0-9]*"]), git(["rev-list", "--count", "HEAD"]), git(["rev-parse", "--short", "HEAD"]), !!git(["status", "--porcelain"]));
  run([join(cargoHome, "bin/cargo"), "build", "--locked", "--bin", "hex", "-j", "4"], {
    ...env, CARGO_PROFILE_DEV_DEBUG_ASSERTIONS: "false", CARGO_PROFILE_DEV_OPT_LEVEL: "2", HEX_LOCAL_BUILD: "1",
    HEX_VERSION: version.version, HEX_BUILD_NUMBER: version.build, HEX_REVISION: version.revision,
  });
  const app = resolve(process.env.HEN_APP || join(build, "Hen.app"));
  const stage = `${app}.stage`;
  const previous = `${app}.previous`;
  rmSync(stage, { recursive: true, force: true });
  // Only discard the previous bundle after the replacement is safely in place.
  if (existsSync(previous)) throw new Error(`previous bundle still exists: ${previous}`);
  try {
    mkdirSync(join(stage, "Contents/MacOS"), { recursive: true });
    const resources = join(stage, "Contents/Resources");
    mkdirSync(resources, { recursive: true });
    cpSync(join(target, "debug/hex"), join(stage, "Contents/MacOS/hen"));
    const plist = join(stage, "Contents/Info.plist");
    cpSync(join(root, "macos/Info.plist"), plist);
    run(["plutil", "-replace", "CFBundleShortVersionString", "-string", version.version, plist]);
    run(["plutil", "-replace", "CFBundleVersion", "-string", version.build, plist]);
    cpSync(join(root, "macos/resources/Hen.icns"), join(resources, "Hen.icns"));
    for (const file of ["LICENSE", "THIRD_PARTY_NOTICES.md"]) cpSync(join(root, file), join(resources, file));
    const checkouts = join(cargoHome, "git/checkouts");
    const checkout = readdirSync(checkouts).filter(name => name.startsWith("transcribe.cpp-")).map(name => join(checkouts, name, "e5570b1")).find(existsSync);
    if (!checkout) throw new Error("Cargo transcribe.cpp source checkout is missing");
    let licenses = "Hen transcribe.cpp third-party licenses\n======================================\n\n";
    for (const file of ["LICENSE", "ggml/LICENSE", "src/third_party/silero_vad/LICENSE", "src/third_party/miniz/LICENSE"]) {
      licenses += `\n--- LICENSE ---\n\n${readFileSync(join(checkout, file), "utf8")}`;
    }
    await Bun.write(join(resources, "THIRD-PARTY-LICENSES.md"), licenses);
    run(["codesign", "--force", "--sign", process.env.HEN_SIGN_IDENTITY || "-", stage]);
    run(["codesign", "--verify", "--deep", "--strict", "-vv", stage]);
    const details = Bun.spawnSync(["codesign", "-dv", "--verbose=4", stage], { stdout: "pipe", stderr: "pipe" });
    if (details.exitCode !== 0) throw new Error("could not read bundle signing details");
    verifyTeam(details.stderr.toString(), process.env.HEN_EXPECTED_TEAM);
    if (existsSync(app)) renameSync(app, previous);
    try { renameSync(stage, app); }
    catch (error) { if (existsSync(previous)) renameSync(previous, app); throw error; }
    rmSync(previous, { recursive: true, force: true });
    console.log(app);
  } finally { rmSync(stage, { recursive: true, force: true }); }
}

if (import.meta.main) await main();
