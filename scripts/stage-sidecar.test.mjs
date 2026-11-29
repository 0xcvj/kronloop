// @vitest-environment node
import { describe, expect, it } from 'vitest';
import { SIDECARS, stagedNames, staleNames } from './stage-sidecar.mjs';

const LINUX = 'x86_64-unknown-linux-gnu';
const UNIVERSAL = 'universal-apple-darwin';

describe('stage-sidecar', () => {
  it('stages both sidecars', () => {
    expect(SIDECARS).toEqual(['kronloop-run', 'kronloopctl']);
  });

  it('stages one file per sidecar for a plain triple', () => {
    expect(stagedNames('kronloop-run', LINUX)).toEqual([`kronloop-run-${LINUX}`]);
    expect(stagedNames('kronloopctl', 'x86_64-pc-windows-msvc')).toEqual([
      'kronloopctl-x86_64-pc-windows-msvc.exe',
    ]);
  });

  it('stages the universal file plus each arch for universal-apple-darwin', () => {
    expect(stagedNames('kronloopctl', UNIVERSAL)).toEqual([
      'kronloopctl-universal-apple-darwin',
      'kronloopctl-aarch64-apple-darwin',
      'kronloopctl-x86_64-apple-darwin',
    ]);
  });

  const existing = [
    `kronloop-run-${LINUX}`,
    'kronloop-run-universal-apple-darwin',
    'kronloop-run-aarch64-apple-darwin',
    'kronloop-run-x86_64-apple-darwin',
    `kronloopctl-${LINUX}`,
    'kronloopctl-aarch64-apple-darwin',
    '.gitkeep',
  ];

  it('keeps the three mac files and removes other triples for universal', () => {
    expect(staleNames(existing, 'kronloop-run', UNIVERSAL)).toEqual([`kronloop-run-${LINUX}`]);
    expect(staleNames(existing, 'kronloopctl', UNIVERSAL)).toEqual([`kronloopctl-${LINUX}`]);
  });

  it('removes every other triple, mac per-arch files included, for a plain triple', () => {
    expect(staleNames(existing, 'kronloop-run', LINUX)).toEqual([
      'kronloop-run-universal-apple-darwin',
      'kronloop-run-aarch64-apple-darwin',
      'kronloop-run-x86_64-apple-darwin',
    ]);
    expect(staleNames(existing, 'kronloopctl', LINUX)).toEqual(['kronloopctl-aarch64-apple-darwin']);
  });
});
