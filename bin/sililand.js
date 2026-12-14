#!/usr/bin/env node
'use strict';

const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const path = require('node:path');

const PLATFORM_PACKAGES = {
  'win32-x64': '@bitefoundry/sililand-win32-x64',
  'win32-arm64': '@bitefoundry/sililand-win32-arm64',
  'darwin-x64': '@bitefoundry/sililand-darwin-x64',
  'darwin-arm64': '@bitefoundry/sililand-darwin-arm64',
  'linux-x64': '@bitefoundry/sililand-linux-x64',
  'linux-arm64': '@bitefoundry/sililand-linux-arm64',
};

function resolveBinary() {
  if (process.env.SILILAND_BIN_PATH && fs.existsSync(process.env.SILILAND_BIN_PATH)) {
    return process.env.SILILAND_BIN_PATH;
  }

  const binaryName = process.platform === 'win32' ? 'sililand.exe' : 'sililand';
  const localLinked = path.join(__dirname, binaryName);
  if (fs.existsSync(localLinked)) {
    return localLinked;
  }

  const key = `${process.platform}-${process.arch}`;
  const pkgName = PLATFORM_PACKAGES[key];
  if (!pkgName) {
    console.error(
      `[sililand] Unsupported platform: ${key}. Supported: ${Object.keys(PLATFORM_PACKAGES).join(', ')}`,
    );
    process.exit(1);
  }

  try {
    const pkgJsonPath = require.resolve(`${pkgName}/package.json`);
    const candidate = path.join(path.dirname(pkgJsonPath), 'bin', binaryName);
    if (fs.existsSync(candidate)) {
      return candidate;
    }
  } catch {
    // Fall through to diagnostic error below.
  }

  console.error(
    `[sililand] Could not locate prebuilt binary from optional dependency "${pkgName}".\n` +
      `Try reinstalling without --omit=optional, or build from source with \`cargo install --path .\`.`,
  );
  process.exit(1);
}

const binPath = resolveBinary();
const result = spawnSync(binPath, process.argv.slice(2), { stdio: 'inherit' });

if (result.error) {
  console.error(`[sililand] Failed to launch ${binPath}: ${result.error.message}`);
  process.exit(1);
}

if (result.signal) {
  process.kill(process.pid, result.signal);
}

process.exit(result.status ?? 0);
