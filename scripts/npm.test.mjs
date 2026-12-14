import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

import { runPostinstall } from './postinstall.mjs';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

test('sync-version --check passes and all optionalDependencies match npm/ manifests', () => {
  execFileSync(process.execPath, [path.join(ROOT, 'scripts/sync-version.mjs'), '--check'], {
    stdio: 'pipe',
  });

  const rootPkg = JSON.parse(fs.readFileSync(path.join(ROOT, 'package.json'), 'utf8'));
  assert.equal(rootPkg.name, 'sililand');
  const expectedPlatforms = [
    ['sililand-win32-x64', '@bitefoundry/sililand-win32-x64', 'win32', 'x64'],
    ['sililand-win32-arm64', '@bitefoundry/sililand-win32-arm64', 'win32', 'arm64'],
    ['sililand-darwin-x64', '@bitefoundry/sililand-darwin-x64', 'darwin', 'x64'],
    ['sililand-darwin-arm64', '@bitefoundry/sililand-darwin-arm64', 'darwin', 'arm64'],
    ['sililand-linux-x64', '@bitefoundry/sililand-linux-x64', 'linux', 'x64'],
    ['sililand-linux-arm64', '@bitefoundry/sililand-linux-arm64', 'linux', 'arm64'],
  ];

  for (const [dirName, pkgName, osName, cpuName] of expectedPlatforms) {
    assert.equal(rootPkg.optionalDependencies[pkgName], rootPkg.version);
    const manifest = JSON.parse(
      fs.readFileSync(path.join(ROOT, 'npm', dirName, 'package.json'), 'utf8'),
    );
    assert.equal(manifest.name, pkgName);
    assert.equal(manifest.version, rootPkg.version);
    assert.deepEqual(manifest.os, [osName]);
    assert.deepEqual(manifest.cpu, [cpuName]);
    assert.ok(manifest.files.includes('bin'));
  }
});

test('postinstall skips inside dev repository', () => {
  const result = runPostinstall({ pkgRoot: ROOT });
  assert.deepEqual(result, { skipped: true, reason: 'dev_repo' });
});

test('postinstall links native binary and rewrites shims in simulated node_modules install', () => {
  const tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'sililand-npm-test-'));
  try {
    const nodeModules = path.join(tmpRoot, 'node_modules');
    const pkgRoot = path.join(nodeModules, 'sililand');
    const binDir = path.join(pkgRoot, 'bin');
    const dotBin = path.join(nodeModules, '.bin');
    const platPkg = path.join(nodeModules, '@bitefoundry', 'sililand-win32-x64');
    const platBin = path.join(platPkg, 'bin');

    fs.mkdirSync(binDir, { recursive: true });
    fs.mkdirSync(dotBin, { recursive: true });
    fs.mkdirSync(platBin, { recursive: true });

    fs.writeFileSync(
      path.join(pkgRoot, 'package.json'),
      JSON.stringify({ name: 'sililand', version: '0.1.0' }),
    );
    fs.writeFileSync(path.join(binDir, 'sililand.js'), '#!/usr/bin/env node\n');
    fs.writeFileSync(
      path.join(platPkg, 'package.json'),
      JSON.stringify({ name: '@bitefoundry/sililand-win32-x64', version: '0.1.0' }),
    );
    fs.writeFileSync(path.join(platBin, 'sililand.exe'), 'FAKE_BINARY');
    fs.writeFileSync(
      path.join(dotBin, 'sililand.cmd'),
      '@ECHO off\r\nnode "%~dp0\\..\\sililand\\bin\\sililand.js" %*\r\n',
    );
    fs.writeFileSync(
      path.join(dotBin, 'sililand.ps1'),
      '#!/usr/bin/env pwsh\n& node "$basedir/../sililand/bin/sililand.js" $args\n',
    );

    const res = runPostinstall({
      pkgRoot,
      platform: 'win32',
      arch: 'x64',
      env: {},
    });
    assert.equal(res.skipped, false);
    assert.equal(res.linked, 1);
    assert.equal(res.shimsRewritten, 2);
    assert.equal(fs.readFileSync(path.join(binDir, 'sililand.exe'), 'utf8'), 'FAKE_BINARY');
    assert.match(fs.readFileSync(path.join(dotBin, 'sililand.cmd'), 'utf8'), /sililand\.exe/);
    assert.match(fs.readFileSync(path.join(dotBin, 'sililand.ps1'), 'utf8'), /sililand\.exe/);
  } finally {
    fs.rmSync(tmpRoot, { recursive: true, force: true });
  }
});
