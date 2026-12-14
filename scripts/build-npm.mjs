#!/usr/bin/env node
// Copy a Cargo release binary into the matching npm platform package.

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

export const TARGETS = {
  'x86_64-pc-windows-msvc': {
    package: 'sililand-win32-x64',
    source: 'sililand.exe',
    binary: 'sililand.exe',
  },
  'aarch64-pc-windows-msvc': {
    package: 'sililand-win32-arm64',
    source: 'sililand.exe',
    binary: 'sililand.exe',
  },
  'x86_64-apple-darwin': {
    package: 'sililand-darwin-x64',
    source: 'sililand',
    binary: 'sililand',
  },
  'aarch64-apple-darwin': {
    package: 'sililand-darwin-arm64',
    source: 'sililand',
    binary: 'sililand',
  },
  'x86_64-unknown-linux-musl': {
    package: 'sililand-linux-x64',
    source: 'sililand',
    binary: 'sililand',
  },
  'aarch64-unknown-linux-musl': {
    package: 'sililand-linux-arm64',
    source: 'sililand',
    binary: 'sililand',
  },
  'x86_64-unknown-linux-gnu': {
    package: 'sililand-linux-x64',
    source: 'sililand',
    binary: 'sililand',
  },
  'aarch64-unknown-linux-gnu': {
    package: 'sililand-linux-arm64',
    source: 'sililand',
    binary: 'sililand',
  },
};

export function normalizeTriple(triple) {
  return triple.trim().replace(/\.\d+\.\d+(?:\.\d+)?$/, '');
}

function parseArgs(argv) {
  const options = { targets: [], all: false, help: false };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--all') {
      options.all = true;
    } else if (arg === '--help' || arg === '-h') {
      options.help = true;
    } else if (arg === '--target' || arg === '-t') {
      const value = argv[i + 1];
      if (!value) throw new Error(`${arg} requires a value`);
      options.targets.push(...value.split(',').map(normalizeTriple).filter(Boolean));
      i += 1;
    } else if (arg.startsWith('--target=')) {
      options.targets.push(
        ...arg
          .slice('--target='.length)
          .split(',')
          .map(normalizeTriple)
          .filter(Boolean),
      );
    } else {
      throw new Error(`unknown argument: ${arg}`);
    }
  }
  return options;
}

function hostTriple() {
  try {
    const out = execFileSync('rustc', ['-vV'], { encoding: 'utf8' });
    const match = out.match(/^host:\s*(\S+)$/m);
    if (match) return match[1];
  } catch {
    // Fall back to Node platform/arch mapping.
  }

  const fallback = {
    'win32-x64': 'x86_64-pc-windows-msvc',
    'win32-arm64': 'aarch64-pc-windows-msvc',
    'darwin-x64': 'x86_64-apple-darwin',
    'darwin-arm64': 'aarch64-apple-darwin',
    'linux-x64': 'x86_64-unknown-linux-musl',
    'linux-arm64': 'aarch64-unknown-linux-musl',
  }[`${process.platform}-${process.arch}`];

  if (!fallback) {
    throw new Error(
      `cannot infer host target for ${process.platform}-${process.arch}; pass --target <triple>`,
    );
  }
  return fallback;
}

function candidatePaths(triple, binary) {
  const cargoTargetDir = process.env.CARGO_TARGET_DIR
    ? path.resolve(process.env.CARGO_TARGET_DIR)
    : path.join(ROOT, 'target');

  const candidates = [path.join(cargoTargetDir, triple, 'release', binary)];
  if (triple === hostTriple()) {
    candidates.push(path.join(cargoTargetDir, 'release', binary));
  }
  return candidates;
}

function findBinary(triple, source) {
  for (const candidate of candidatePaths(triple, source)) {
    if (fs.existsSync(candidate)) return candidate;
  }
  return null;
}

function copyBinary(source, packageDir, binary) {
  const binDir = path.join(packageDir, 'bin');
  const destination = path.join(binDir, binary);
  fs.mkdirSync(binDir, { recursive: true });
  fs.copyFileSync(source, destination);
  if (binary !== 'sililand.exe') fs.chmodSync(destination, 0o755);
  return destination;
}

export function build(triple) {
  const normalized = normalizeTriple(triple);
  const mapping = TARGETS[normalized];
  if (!mapping) {
    throw new Error(
      `unsupported target "${triple}". Supported: ${Object.keys(TARGETS).join(', ')}`,
    );
  }

  const source = findBinary(normalized, mapping.source);
  if (!source) {
    return {
      triple: normalized,
      ok: false,
      reason: `binary not found: ${candidatePaths(normalized, mapping.source).join(' or ')}`,
    };
  }

  const packageDir = path.join(ROOT, 'npm', mapping.package);
  const packageJson = path.join(packageDir, 'package.json');
  if (!fs.existsSync(packageJson)) {
    return { triple: normalized, ok: false, reason: `missing package manifest: ${packageJson}` };
  }

  fs.copyFileSync(path.join(ROOT, 'LICENSE'), path.join(packageDir, 'LICENSE'));
  const destination = copyBinary(source, packageDir, mapping.binary);
  return {
    triple: normalized,
    ok: true,
    package: mapping.package,
    source,
    destination,
    bytes: fs.statSync(destination).size,
  };
}

function main() {
  const options = parseArgs(process.argv.slice(2));

  if (options.help) {
    console.log(`Usage: node scripts/build-npm.mjs [--target <triple>]... [--all]

Supported targets:
${Object.keys(TARGETS).map((t) => `  ${t} -> ${TARGETS[t].package}`).join('\n')}`);
    return;
  }

  const targets = options.all
    ? Object.keys(TARGETS)
    : options.targets.length > 0
      ? options.targets
      : [hostTriple()];

  const results = targets.map((triple) => {
    try {
      return build(triple);
    } catch (error) {
      return { triple, ok: false, reason: error.message };
    }
  });

  let failed = false;
  for (const result of results) {
    if (result.ok) {
      console.log(
        `[build-npm] ${result.triple} -> npm/${result.package}/bin (${result.bytes} bytes)`,
      );
    } else {
      console.error(`[build-npm] ${result.triple}: ${result.reason}`);
      if (!options.all) failed = true;
    }
  }

  if (failed) process.exitCode = 1;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    main();
  } catch (error) {
    console.error(`[build-npm] ${error.message}`);
    process.exit(1);
  }
}
