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
//                   bundle expects `<name>-universal-apple-darwin`. It also
//                   copies each per-arch binary to `<name>-aarch64-apple-darwin`
//                   and `<name>-x86_64-apple-darwin`: `tauri build --target
//                   universal-apple-darwin` compiles the app crate once per
//                   arch, and both src-tauri/build.rs and tauri-build look for
//                   `binaries/<name>-$TARGET` with TARGET set to that arch.
//                   All three files are kept; only other triples are removed.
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

const UNIVERSAL = 'universal-apple-darwin';
const MAC_ARCHES = ['aarch64-apple-darwin', 'x86_64-apple-darwin'];

// Every binary bundled next to the app. kronloopctl must sit beside
// kronloop-run: it resolves the runner as its own sibling (release builds
// have no other fallback), so both ship in the same bin dir.
export const SIDECARS = ['kronloop-run', 'kronloopctl'];

// The file names staged for one sidecar. Tauri's naming is
// `<name>-<triple>[.exe]`, the extension goes AFTER the triple. The universal
// target stages the lipo'd file plus one copy per arch (see header).
export function stagedNames(name, target) {
  if (target === UNIVERSAL) {
    return [UNIVERSAL, ...MAC_ARCHES].map((t) => `${name}-${t}`);
  }
  const exe = target.includes('windows') ? '.exe' : '';
  return [`${name}-${target}${exe}`];
}

// Files in src-tauri/binaries left over from other target triples. Without this
// cleanup, a developer who builds for several triples locally would ship every
// staged sidecar in the bundle.
export function staleNames(existing, name, target) {
  const keep = stagedNames(name, target);
  return existing.filter((f) => f.startsWith(`${name}-`) && !keep.includes(f));
}

function main() {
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

  const exe = target.includes('windows') ? '.exe' : '';
  const profile = release ? 'release' : 'debug';

  const destDir = join(repoRoot, 'src-tauri', 'binaries');
  mkdirSync(destDir, { recursive: true });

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
    for (const f of staleNames(readdirSync(destDir), name, target)) {
      unlinkSync(join(destDir, f));
      console.log(`[stage-sidecar] removed stale sidecar ${f}`);
    }

    if (target === UNIVERSAL) {
      const parts = MAC_ARCHES.map((t) => buildOne(name, t));
      const destBin = join(destDir, `${name}-${UNIVERSAL}`);
      run('lipo', ['-create', '-output', destBin, ...parts]);
      console.log(`[stage-sidecar] lipo ${parts.join(' + ')} -> ${destBin}`);
      MAC_ARCHES.forEach((t, i) => {
        const archBin = join(destDir, `${name}-${t}`);
        copyFileSync(parts[i], archBin);
        console.log(`[stage-sidecar] staged ${parts[i]} -> ${archBin}`);
      });
    } else {
      const srcBin = buildOne(name, target);
      const destBin = join(destDir, stagedNames(name, target)[0]);
      copyFileSync(srcBin, destBin);
      console.log(`[stage-sidecar] staged ${srcBin} -> ${destBin}`);
    }
  }
}

// Run only when executed as a script, not when imported (by the unit test).
if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
