#!/usr/bin/env node
// Build and stage the `kronloop-run` workspace binary as a Tauri sidecar.
//
// Tauri's `externalBin` bundling expects each sidecar as `<name>-<target-triple>`
// (plus `.exe` on Windows, appended *after* the triple). Our workspace produces
// a plain `target/<triple>/release/kronloop-run[.exe]`, so this script bridges the
// gap: it invokes `cargo build -p kronloop-run` with the right profile/target and
// copies the output into `src-tauri/binaries/kronloop-run-<triple>[.exe]`.
//
// Invoked automatically by `beforeDevCommand` and `beforeBuildCommand` in
// tauri.conf.json, and explicitly from .github/workflows/release.yml for CI.
//
// Flags:
//   --release       Build with --release (default: debug, for `tauri dev`)
//   --target=<t>    Target triple to build for (default: host triple).
//                   `universal-apple-darwin` builds aarch64 + x86_64 and merges
//                   each sidecar with `lipo` (macOS only), as Tauri's universal
//                   bundle expects `<name>-universal-apple-darwin`.
//
// Environment variables:
//   TAURI_ENV_TARGET_TRIPLE   If set (as Tauri sets it for hooks), used as the
//                             default target triple.
import { spawnSync } from 'node:child_process';
import { copyFileSync, mkdirSync, existsSync, readdirSync, unlinkSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const repoRoot = resolve(here, '..');

function run(cmd, args, opts = {}) {
  const res = spawnSync(cmd, args, { stdio: 'inherit', ...opts });
  if (res.status !== 0) {
    console.error(`[stage-sidecar] ${cmd} ${args.join(' ')} failed`);
    process.exit(res.status ?? 1);
  }
  return res;
}

function capture(cmd, args) {
  const res = spawnSync(cmd, args, { encoding: 'utf8' });
  if (res.status !== 0) return '';
  return (res.stdout || '').trim();
}

const args = process.argv.slice(2);
const release = args.includes('--release');
const targetArg = args.find((a) => a.startsWith('--target='));
const target =
  (targetArg && targetArg.split('=')[1]) ||
  process.env.TAURI_ENV_TARGET_TRIPLE ||
  capture('rustc', ['--print', 'host-tuple']) ||
  // Fallback for rustc < 1.84 that lacks --print host-tuple
  (capture('rustc', ['-vV']).split('\n').find((l) => l.startsWith('host:')) || '')
    .split(/\s+/)[1];

if (!target) {
  console.error('[stage-sidecar] could not determine target triple');
  process.exit(1);
}

const isWindows = target.includes('windows');
const exe = isWindows ? '.exe' : '';
const profile = release ? 'release' : 'debug';

// Every binary bundled next to the app. kronloopctl must sit beside
// kronloop-run: it resolves the runner as its own sibling (release builds
// have no other fallback), so both ship in the same bin dir.
const SIDECARS = ['kronloop-run', 'kronloopctl'];

const destDir = join(repoRoot, 'src-tauri', 'binaries');
mkdirSync(destDir, { recursive: true });

const UNIVERSAL = 'universal-apple-darwin';
const MAC_ARCHES = ['aarch64-apple-darwin', 'x86_64-apple-darwin'];

function buildOne(name, triple) {
  console.log(`[stage-sidecar] building ${name} (${profile}) for ${triple}`);
  const cargoArgs = ['build', '-p', name, '--target', triple];
  if (release) cargoArgs.push('--release');
  run('cargo', cargoArgs, { cwd: repoRoot });
  const bin = join(repoRoot, 'target', triple, profile, `${name}${exe}`);
  if (!existsSync(bin)) {
    console.error(`[stage-sidecar] expected binary missing: ${bin}`);
    process.exit(1);
  }
  return bin;
}

for (const name of SIDECARS) {
  // Tauri's naming: `<name>-<triple>[.exe]` — extension goes AFTER the triple.
  const destName = `${name}-${target}${exe}`;
  const destBin = join(destDir, destName);

  // Remove stale sidecars from other target triples so the bundler only picks
  // up the current target's binary. Without this, a developer who builds for
  // multiple triples locally would ship every staged sidecar in the bundle.
  for (const f of readdirSync(destDir)) {
    if (f.startsWith(`${name}-`) && f !== destName) {
      unlinkSync(join(destDir, f));
      console.log(`[stage-sidecar] removed stale sidecar ${f}`);
    }
  }

  if (target === UNIVERSAL) {
    const parts = MAC_ARCHES.map((t) => buildOne(name, t));
    run('lipo', ['-create', '-output', destBin, ...parts]);
    console.log(`[stage-sidecar] lipo ${parts.join(' + ')} -> ${destBin}`);
  } else {
    const srcBin = buildOne(name, target);
    copyFileSync(srcBin, destBin);
    console.log(`[stage-sidecar] staged ${srcBin} -> ${destBin}`);
  }
}
