const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const {
  chmodSync, mkdirSync, mkdtempSync, readFileSync, renameSync, writeFileSync,
} = require('node:fs');
const { tmpdir } = require('node:os');
const { dirname, join, relative, resolve } = require('node:path');
const { test } = require('node:test');
const optimize = require('../../npm/lib/windows-bin');

const BINARY = 'agent-desktop-win32-x64.exe';
const LOCAL = 'node_modules\\agent-desktop\\bin\\agent-desktop-win32-x64.exe';
const SHIM_NAMES = ['agent-desktop.cmd', 'agent-desktop.ps1', 'agent-desktop'];

/**
 * npm's `read-cmd-shim` 6.x grammar, mirrored: the .cmd call, the .ps1 call and
 * the sh call an extensionless shim carries. The tests compare the real module
 * against these patterns whenever npm's copy is installed, so drift in either
 * direction fails.
 */
const SHIM_GRAMMAR = [
  [/[.]cmd$/, /"%(?:~dp0|dp0%)\\([^"]+?)"\s+%[*]/],
  [/[.]ps1$/, /"[$]basedir[/]([^"]+?)"\s+[$]args/],
  [/.*/, /"[$]basedir[/]([^"]+?)"\s+"[$]@"/],
];

/** npm's own copy of read-cmd-shim, or null when this host has no npm to borrow it from. */
function loadReadCmdShim() {
  const nodeDir = dirname(process.execPath);
  const globalRoots = [];
  try {
    globalRoots.push(execFileSync('npm', ['root', '-g'], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }).trim());
  } catch {}
  const candidates = [
    ...globalRoots.map((root) => join(root, 'npm', 'node_modules', 'read-cmd-shim')),
    join(nodeDir, '..', 'lib', 'node_modules', 'npm', 'node_modules', 'read-cmd-shim'),
    join(nodeDir, 'node_modules', 'npm', 'node_modules', 'read-cmd-shim'),
    join(nodeDir, '..', 'node_modules', 'npm', 'node_modules', 'read-cmd-shim'),
  ];
  for (const candidate of candidates) {
    try {
      return require(candidate);
    } catch {}
  }
  return null;
}

const readCmdShim = loadReadCmdShim();

function grammarTarget(path) {
  const contents = readFileSync(path, 'utf8');
  const [, pattern] = SHIM_GRAMMAR.find(([name]) => name.test(path));
  const match = contents.match(pattern);
  return match ? match[1] : null;
}

/** Resolves a shim target the way bin-links does, on both separator conventions. */
function resolveFromShim(path, target) {
  return resolve(dirname(path), ...target.split(/[\\/]/));
}

/** The target a shim of each kind must carry: .cmd keeps Windows separators, the other two use `/`. */
function shimTarget(name, forward) {
  return name.endsWith('.cmd') ? forward.replace(/\//g, '\\') : forward;
}

function assertParses(path, expectedTarget, label) {
  assert.equal(grammarTarget(path), expectedTarget, `${label}: read-cmd-shim grammar`);
  if (readCmdShim) {
    assert.equal(readCmdShim.sync(path), expectedTarget, `${label}: npm read-cmd-shim`);
  }
}

function assertResolves(path, expectedTarget, binary, label) {
  assertParses(path, expectedTarget, label);
  assert.equal(resolveFromShim(path, expectedTarget), resolve(binary), `${label}: resolves to the binary`);
  if (readCmdShim) {
    assert.equal(resolveFromShim(path, readCmdShim.sync(path)), resolve(binary), `${label}: read-cmd-shim resolves`);
  }
}

function install(prefix, packageDirectory = 'agent-desktop') {
  const root = join(mkdtempSync(join(tmpdir(), 'ad-windows-bin-')), prefix);
  const bin = join(root, 'node_modules', packageDirectory, 'bin');
  mkdirSync(bin, { recursive: true });
  const launcher = join(bin, 'agent-desktop');
  writeFileSync(launcher, '#!/usr/bin/env node\nrequire("./agent-desktop");\n');
  const target = relative(root, launcher);
  writeFileSync(join(root, 'agent-desktop.cmd'), `@echo off\r\nnode "%~dp0/${target}" %*\r\n`);
  writeFileSync(join(root, 'agent-desktop.ps1'), `& node "$basedir/${target}" $args\n`);
  writeFileSync(join(root, 'agent-desktop'), [
    '#!/bin/sh',
    'basedir=$(dirname "$(echo "$0" | sed -e \'s,\\\\,/,g\')")',
    'if [ -x "$basedir/node" ]; then',
    `  exec "$basedir/node"  "$basedir/${target}" "$@"`,
    'else',
    `  exec node  "$basedir/${target}" "$@"`,
    'fi',
    '',
  ].join('\n'));
  return { root, bin, launcher };
}

function shimBytes(root) {
  return SHIM_NAMES.map((name) => readFileSync(join(root, name)));
}

for (const prefix of ['ascii prefix', 'Пользователь', '用户']) {
  test(`shims for a "${prefix}" install hold no absolute path, stay ASCII and survive a move`, () => {
    const { root, bin, launcher } = install(prefix);
    const launcherSource = readFileSync(launcher, 'utf8');
    writeFileSync(join(bin, BINARY), '#!/bin/sh\necho native "$@"\n');
    chmodSync(join(bin, BINARY), 0o755);
    assert.equal(optimize(bin, BINARY), true);

    assert.equal(readFileSync(join(root, 'agent-desktop.cmd'), 'utf8'),
      `@echo off\r\n"%~dp0\\${LOCAL}" %*\r\nexit /b %errorlevel%\r\n`);
    assert.equal(readFileSync(join(root, 'agent-desktop.ps1'), 'utf8'),
      '#!/usr/bin/env pwsh\r\n$basedir=$PSScriptRoot\r\n'
        + `& "$basedir/node_modules/agent-desktop/bin/${BINARY}" $args\r\nexit $LASTEXITCODE\r\n`);
    for (const contents of shimBytes(root)) {
      assert.ok(contents.every((byte) => byte < 0x80), 'shim is ASCII');
      assert.ok(!contents.toString().includes(root), 'shim holds no absolute install path');
      assert.doesNotMatch(contents.toString(), /node(?:\.exe)?[ "\t]/);
    }
    assert.equal(readFileSync(launcher, 'utf8'), launcherSource, 'the Node launcher is untouched');

    const globalTarget = LOCAL.replace(/\\/g, '/');
    for (const name of SHIM_NAMES) {
      assertResolves(join(root, name), shimTarget(name, globalTarget), join(bin, BINARY), name);
    }
    assert.equal(readFileSync(join(bin, 'agent-desktop'), 'utf8'), launcherSource, 'the package bin stays the launcher');

    const moved = `${root}-moved`;
    renameSync(root, moved);
    for (const name of SHIM_NAMES) {
      assertResolves(join(moved, name), shimTarget(name, globalTarget),
        join(moved, 'node_modules/agent-desktop/bin', BINARY), `${name} after the move`);
    }
    if (process.platform !== 'win32') {
      assert.equal(execFileSync('sh', [join(moved, 'agent-desktop'), 'a', 'b c'], { encoding: 'utf8' }),
        'native a b c\n');
    }
    assert.equal(optimize(join(moved, 'node_modules/agent-desktop/bin'), BINARY), false, 'a second run changes nothing');
  });
}

test('both Windows shims keep the call shape npm relinks from', () => {
  const { root, bin } = install('prefix');
  writeFileSync(join(bin, BINARY), 'native');
  assert.equal(optimize(bin, BINARY), true);

  const cmd = readFileSync(join(root, 'agent-desktop.cmd'), 'utf8');
  assert.match(cmd, /"%~dp0\\node_modules\\agent-desktop\\bin\\agent-desktop-win32-x64[.]exe" %\*/,
    '.cmd carries the read-cmd-shim call shape');
  assert.doesNotMatch(cmd, /%~dp0"/, '.cmd holds no bare %~dp0 call');

  const ps1 = readFileSync(join(root, 'agent-desktop.ps1'), 'utf8');
  assert.match(ps1, /"\$basedir\/node_modules\/agent-desktop\/bin\/agent-desktop-win32-x64[.]exe" \$args/,
    '.ps1 carries the read-cmd-shim call shape');
  assert.equal(grammarTarget(join(root, 'agent-desktop.ps1')), LOCAL.replace(/\\/g, '/'));
});

test("npm's own read-cmd-shim parses both generated Windows shims", {
  skip: readCmdShim ? false : 'npm read-cmd-shim is not installed on this host',
}, () => {
  const { root, bin } = install('relink');
  writeFileSync(join(bin, BINARY), 'native');
  assert.equal(optimize(bin, BINARY), true);
  assert.equal(readCmdShim.sync(join(root, 'agent-desktop.cmd')), LOCAL);
  assert.equal(readCmdShim.sync(join(root, 'agent-desktop.ps1')), LOCAL.replace(/\\/g, '/'));
  assert.equal(readCmdShim.sync(join(root, 'agent-desktop')), LOCAL.replace(/\\/g, '/'));
});

test('the .bin shims of a local install parse and resolve after the tree moves', () => {
  const { root, bin } = install('project');
  writeFileSync(join(bin, BINARY), '#!/bin/sh\necho native "$@"\n');
  chmodSync(join(bin, BINARY), 0o755);
  const dotBin = join(root, 'node_modules/.bin');
  mkdirSync(dotBin, { recursive: true });
  const launcherTarget = '../agent-desktop/bin/agent-desktop';
  writeFileSync(join(dotBin, 'agent-desktop.cmd'), `@echo off\r\nnode "%~dp0\\${launcherTarget.replace(/\//g, '\\')}" %*\r\n`);
  writeFileSync(join(dotBin, 'agent-desktop.ps1'), `& node "$basedir/${launcherTarget}" $args\n`);
  writeFileSync(join(dotBin, 'agent-desktop'), [
    '#!/bin/sh',
    'basedir=$(dirname "$(echo "$0" | sed -e \'s,\\\\,/,g\')")',
    `exec node "$basedir/${launcherTarget}" "$@"`,
    '',
  ].join('\n'));
  assert.equal(optimize(bin, BINARY), true);

  const expected = '../agent-desktop/bin/agent-desktop-win32-x64.exe';
  for (const name of SHIM_NAMES) {
    assertResolves(join(dotBin, name), shimTarget(name, expected), join(bin, BINARY), `.bin ${name}`);
  }

  const moved = `${root}-moved`;
  renameSync(root, moved);
  const movedBin = join(moved, 'node_modules/.bin');
  for (const name of SHIM_NAMES) {
    assertResolves(join(movedBin, name), shimTarget(name, expected),
      join(moved, 'node_modules/agent-desktop/bin', BINARY), `.bin ${name} after the move`);
  }
  if (process.platform !== 'win32') {
    assert.equal(execFileSync('sh', [join(movedBin, 'agent-desktop'), 'x'], { encoding: 'utf8' }), 'native x\n');
  }
});

test('only shims that target this installation change', () => {
  const { root, bin } = install('prefix');
  writeFileSync(join(bin, BINARY), 'native');
  mkdirSync(join(root, 'node_modules/.bin'), { recursive: true });
  const unrelated = '@echo off\nnode other-package/cli.js %*\n';
  const unrelatedShell = '#!/bin/sh\nexec node other-package/cli.js "$@"\n';
  writeFileSync(join(root, 'node_modules/.bin/agent-desktop.cmd'), unrelated);
  writeFileSync(join(root, 'node_modules/.bin/agent-desktop'), unrelatedShell);
  assert.equal(optimize(bin, BINARY), true);
  assert.equal(readFileSync(join(root, 'node_modules/.bin/agent-desktop.cmd'), 'utf8'), unrelated);
  assert.equal(readFileSync(join(root, 'node_modules/.bin/agent-desktop'), 'utf8'), unrelatedShell);
});

test('a local install links the .bin shims by their own relative path', () => {
  const { root, bin } = install('project');
  writeFileSync(join(bin, BINARY), 'native');
  const dotBin = join(root, 'node_modules/.bin');
  mkdirSync(dotBin, { recursive: true });
  writeFileSync(join(dotBin, 'agent-desktop.cmd'), '@echo off\r\nnode "%~dp0\\..\\agent-desktop\\bin\\agent-desktop" %*\r\n');
  assert.equal(optimize(bin, BINARY), true);
  assert.equal(readFileSync(join(dotBin, 'agent-desktop.cmd'), 'utf8'),
    '@echo off\r\n"%~dp0\\..\\agent-desktop\\bin\\agent-desktop-win32-x64.exe" %*\r\nexit /b %errorlevel%\r\n');
});

test('a target that no shim can carry safely keeps the Node launcher', () => {
  const { root, bin } = install('prefix', 'agent-desktop 100%');
  writeFileSync(join(bin, BINARY), 'native');
  const before = shimBytes(root);
  assert.equal(optimize(bin, BINARY), false);
  assert.deepEqual(shimBytes(root), before);
});

test('the sh shim is rewritten only when it is an npm sh shim', () => {
  const { root, bin } = install('prefix');
  writeFileSync(join(bin, BINARY), 'native');
  const foreign = '#!/usr/bin/env node\nconsole.log("node_modules/agent-desktop/bin/agent-desktop")\n';
  writeFileSync(join(root, 'agent-desktop'), foreign);
  assert.equal(optimize(bin, BINARY), true);
  assert.equal(readFileSync(join(root, 'agent-desktop'), 'utf8'), foreign);
});
