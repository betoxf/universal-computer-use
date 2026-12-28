const assert = require('node:assert/strict');
const { execFileSync, spawnSync } = require('node:child_process');
const { mkdirSync, mkdtempSync, writeFileSync } = require('node:fs');
const { tmpdir } = require('node:os');
const { join, resolve } = require('node:path');
const { test } = require('node:test');
const { check, newestRelease } = require('../../scripts/check-docs-changelog');

const SCRIPT = resolve(__dirname, '../../scripts/check-docs-changelog.js');
const DOCS_PATH = 'apps/docs/content/docs/changelog.mdx';

function run(root) {
  return spawnSync('node', [SCRIPT], { cwd: root, encoding: 'utf8' });
}

function changelog(version, date) {
  return `# Changelog

## [${version}](https://example.test/compare/v0.9.0...v${version}) (${date})

### Features

* add a feature
`;
}

function docsPage(version) {
  return `---
title: Changelog
---

## [${version}](https://example.test/compare/v0.9.0...v${version}) (2026-01-01)

### Features

* add a feature
`;
}

function fixture() {
  const root = mkdtempSync(join(tmpdir(), 'ad-docs-changelog-'));
  mkdirSync(join(root, 'apps/docs/content/docs'), { recursive: true });
  writeFileSync(join(root, 'Cargo.toml'), '[workspace.package]\nversion = "1.0.0"\n');
  writeFileSync(join(root, 'CHANGELOG.md'), changelog('1.0.0', '2026-01-01'));
  writeFileSync(join(root, DOCS_PATH), docsPage('1.0.0'));
  const git = (...args) => execFileSync('git', args, { cwd: root, encoding: 'utf8' }).trim();
  git('init', '-q');
  git('config', 'user.name', 'Docs Fixture');
  git('config', 'user.email', 'fixture@example.invalid');
  git('add', '.');
  git('commit', '-qm', 'test: create docs changelog fixture');
  return root;
}

test('reads the newest version from either heading form', () => {
  assert.equal(newestRelease('## [1.4.0](url) (2026-11-29)\n'), '1.4.0');
  assert.equal(newestRelease('## v0.45.0\n'), '0.45.0');
  assert.equal(newestRelease('## 2.0.0-rc.1\n'), '2.0.0-rc.1');
  assert.equal(newestRelease('# Changelog\n'), null);
});

test('passes when the version did not change', { skip: process.platform === 'win32' }, () => {
  const root = fixture();
  const result = run(root);
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /version is unchanged at 1\.0\.0, skipping/);
});

test('fails a release bump until the changelog and the docs page cover it', { skip: process.platform === 'win32' }, () => {
  const root = fixture();
  writeFileSync(join(root, 'Cargo.toml'), '[workspace.package]\nversion = "1.1.0"\n');

  const missingEntry = run(root);
  assert.equal(missingEntry.status, 1);
  assert.match(missingEntry.stderr, /Add the 1\.1\.0 section to CHANGELOG\.md/);

  writeFileSync(join(root, 'CHANGELOG.md'), changelog('1.1.0', '2026-02-01'));
  const staleDocs = run(root);
  assert.equal(staleDocs.status, 1);
  assert.match(staleDocs.stderr, /apps\/docs\/content\/docs\/changelog\.mdx starts at 1\.0\.0/);
  assert.match(staleDocs.stderr, /Add the 1\.1\.0 section to the docs changelog/);

  writeFileSync(join(root, DOCS_PATH), docsPage('1.1.0'));
  const updated = run(root);
  assert.equal(updated.status, 0, updated.stderr);
  assert.match(updated.stdout, /covers 1\.1\.0/);
});

test('check reports a skip without throwing', { skip: process.platform === 'win32' }, () => {
  assert.doesNotThrow(() => check(fixture(), 'HEAD'));
});
