#!/usr/bin/env node
// Sync the version from Cargo.toml's [workspace.package] to the workspace crate
// entries in [workspace.dependencies] and the root and platform package.json files.
// Every Cargo [package] (root and crates/*) must inherit it via version.workspace.
//
// Usage:
//   node scripts/sync-version.mjs           # update files in place
//   node scripts/sync-version.mjs --check   # exit 1 if anything is out of date

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const CHECK = process.argv.includes('--check');

// Body of TOML table `[name]` in `text` (LF or CRLF): from its header line up to
// the next table header or the end of the file.
function tomlSection(text, name) {
  const header = name.replace(/[.[\]]/g, '\\$&');
  const re = new RegExp(`^\\[${header}\\][ \\t]*\\r?\\n([\\s\\S]*?)(?=^\\[|(?![\\s\\S]))`, 'm');
  const match = re.exec(text);
  if (!match) return null;
  const start = match.index + match[0].length - match[1].length;
  return { body: match[1], start, end: start + match[1].length };
}

function readCargoVersion() {
  const cargoToml = path.join(ROOT, 'Cargo.toml');
  const text = fs.readFileSync(cargoToml, 'utf8');

  const section = tomlSection(text, 'workspace.package');
  if (!section) throw new Error(`could not find [workspace.package] in ${cargoToml}`);

  const version = section.body.match(/^[ \t]*version[ \t]*=[ \t]*"([^"]+)"[ \t]*\r?$/m);
  if (!version) throw new Error(`could not find workspace.package.version in ${cargoToml}`);

  return version[1];
}

// Cargo manifests whose [package] must inherit the workspace version: the root
// package and every crates/*/Cargo.toml.
function cargoManifests() {
  const manifests = [path.join(ROOT, 'Cargo.toml')];
  const cratesDir = path.join(ROOT, 'crates');
  if (fs.existsSync(cratesDir)) {
    for (const entry of fs.readdirSync(cratesDir, { withFileTypes: true })) {
      if (!entry.isDirectory()) continue;
      const manifest = path.join(cratesDir, entry.name, 'Cargo.toml');
      if (fs.existsSync(manifest)) manifests.push(manifest);
    }
  }
  return manifests;
}

// Manifests whose [package] lacks `version.workspace = true`.
function uninheritedManifests() {
  return cargoManifests().filter((manifest) => {
    const section = tomlSection(fs.readFileSync(manifest, 'utf8'), 'package');
    return !section || !/^[ \t]*version\.workspace[ \t]*=[ \t]*true[ \t]*\r?$/m.test(section.body);
  });
}

// Sets the `version` of every inline [workspace.dependencies] entry with a
// `path = "crates/..."` to `version`, keeping everything else byte for byte.
// Returns the new Cargo.toml text and the entries that were stale.
function syncWorkspaceDeps(text, version) {
  const section = tomlSection(text, 'workspace.dependencies');
  if (!section) return { text, stale: [] };
  const stale = [];
  const body = section.body.replace(/^[ \t]*([A-Za-z0-9_-]+)[ \t]*=[ \t]*\{[^\r\n]*\}/gm, (line, name) => {
    if (!/\bpath[ \t]*=[ \t]*"crates\//.test(line)) return line;
    const current = line.match(/\bversion[ \t]*=[ \t]*"([^"]*)"/);
    if (!current || current[1] === version) return line;
    stale.push(`${name} ${current[1]}`);
    return line.replace(/(\bversion[ \t]*=[ \t]*")[^"]*(")/, `$1${version}$2`);
  });
  return { text: text.slice(0, section.start) + body + text.slice(section.end), stale };
}

function readJson(file) {
  return JSON.parse(fs.readFileSync(file, 'utf8'));
}

function writeJson(file, data) {
  const next = `${JSON.stringify(data, null, 2)}\n`;
  const current = fs.readFileSync(file, 'utf8').replace(/\r\n/g, '\n');
  if (current === next) return false;
  fs.writeFileSync(file, next);
  return true;
}

function main() {
  const version = readCargoVersion();

  if (!/^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$/.test(version)) {
    throw new Error(`Cargo.toml version "${version}" is not a valid semver version`);
  }

  const uninherited = uninheritedManifests();
  if (uninherited.length > 0) {
    const names = uninherited.map((manifest) => path.relative(ROOT, manifest)).join(', ');
    throw new Error(`[package] must set version.workspace = true in: ${names}`);
  }

  const cargoToml = path.join(ROOT, 'Cargo.toml');
  const deps = syncWorkspaceDeps(fs.readFileSync(cargoToml, 'utf8'), version);

  const files = [path.join(ROOT, 'package.json')];

  const npmDir = path.join(ROOT, 'npm');
  if (fs.existsSync(npmDir)) {
    for (const entry of fs.readdirSync(npmDir, { withFileTypes: true })) {
      if (!entry.isDirectory()) continue;
      const manifest = path.join(npmDir, entry.name, 'package.json');
      if (fs.existsSync(manifest)) files.push(manifest);
    }
  }

  let changed = 0;
  let stale = 0;

  if (CHECK) {
    for (const dep of deps.stale) {
      console.error(`[sync-version] out of date: Cargo.toml [workspace.dependencies] ${dep}`);
    }
    changed += deps.stale.length;
  } else if (deps.stale.length > 0) {
    fs.writeFileSync(cargoToml, deps.text);
    console.log(
      `[sync-version] Cargo.toml [workspace.dependencies]: ${deps.stale.join(', ')} -> ${version}`,
    );
    changed += 1;
    stale += deps.stale.length;
  }

  for (const file of files) {
    const data = readJson(file);
    const previous = data.version;

    data.version = version;

    if (data.optionalDependencies) {
      for (const name of Object.keys(data.optionalDependencies)) {
        data.optionalDependencies[name] = version;
      }
    }

    if (previous !== version) stale += 1;

    if (CHECK) {
      const serialized = `${JSON.stringify(data, null, 2)}\n`;
      const current = fs.readFileSync(file, 'utf8').replace(/\r\n/g, '\n');
      if (current !== serialized) {
        console.error(`[sync-version] out of date: ${path.relative(ROOT, file)}`);
        changed += 1;
      }
      continue;
    }

    if (writeJson(file, data)) {
      console.log(
        `[sync-version] ${path.relative(ROOT, file)}: ${previous ?? '(none)'} -> ${version}`,
      );
      changed += 1;
    }
  }

  if (CHECK) {
    if (changed > 0) {
      console.error(
        `[sync-version] ${changed} file(s) need updating; run node scripts/sync-version.mjs`,
      );
      process.exitCode = 1;
    } else {
      console.log(`[sync-version] all package versions are ${version}`);
    }
    return;
  }

  if (changed === 0) {
    console.log(`[sync-version] all package versions already ${version}`);
  } else {
    console.log(
      `[sync-version] updated ${changed} file(s) to ${version} (${stale} version changes)`,
    );
  }
}

try {
  main();
} catch (error) {
  console.error(`[sync-version] ${error.message}`);
  process.exit(1);
}
