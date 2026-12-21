const assert = require('node:assert/strict');
const { spawn } = require('node:child_process');
const { once } = require('node:events');
const {
  chmodSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync,
} = require('node:fs');
const { tmpdir } = require('node:os');
const { delimiter, dirname, join } = require('node:path');
const { test } = require('node:test');
const { resolve } = require('../../npm/lib/platform.js');

const PROCESS_TIMEOUT_MS = 8000;

function install(nativeSource) {
  const root = mkdtempSync(join(tmpdir(), 'agent-desktop-launcher-signal-'));
  const bin = join(root, 'bin');
  mkdirSync(bin);
  cpSync(join(__dirname, '../../npm/bin/agent-desktop'), join(bin, 'agent-desktop'));
  cpSync(join(__dirname, '../../npm/lib'), join(root, 'lib'), { recursive: true });
  writeFileSync(join(root, 'package.json'), JSON.stringify({ version: '9.8.7' }));
  const native = join(bin, resolve(process.platform, process.arch).binaryName);
  writeFileSync(native, nativeSource, { mode: 0o755 });
  chmodSync(native, 0o755);
  const helper = join(bin, 'agent-desktop-macos-helper');
  writeFileSync(helper, '', { mode: 0o755 });
  return { root, bin, helper };
}

const RECORDING_NATIVE = [
  '#!/usr/bin/env node',
  'const fs = require("node:fs");',
  'const log = process.env.LOG_PATH;',
  'const stopAfter = Number(process.env.STOP_AFTER || 1);',
  'const delay = Number(process.env.DELAY_MS || 0);',
  'let seen = 0;',
  'for (const name of ["SIGHUP", "SIGINT", "SIGQUIT", "SIGTERM"]) {',
  '  process.on(name, () => {',
  '    fs.appendFileSync(log, name + "\\n");',
  '    seen += 1;',
  '    if (seen >= stopAfter) setTimeout(() => process.exit(Number(process.env.EXIT_CODE || 0)), delay);',
  '  });',
  '}',
  'fs.writeFileSync(process.env.READY_PATH + ".tmp", String(process.pid));',
  'fs.renameSync(process.env.READY_PATH + ".tmp", process.env.READY_PATH);',
  'setInterval(() => {}, 1000);',
  '',
].join('\n');

async function startLauncher(setup, extraEnv = {}) {
  const ready = join(setup.root, 'ready');
  const log = join(setup.root, 'signals.log');
  const launcher = spawn(process.execPath, [join(setup.bin, 'agent-desktop')], {
    stdio: 'ignore',
    env: {
      ...process.env,
      PATH: `${dirname(process.execPath)}${delimiter}${process.env.PATH || ''}`,
      READY_PATH: ready,
      LOG_PATH: log,
      AGENT_DESKTOP_MACOS_HELPER_PATH: setup.helper,
      ...extraEnv,
    },
  });
  for (let attempts = 0; !existsSync(ready) && attempts < 400; attempts++) {
    await new Promise((settle) => setTimeout(settle, 10));
  }
  assert.ok(existsSync(ready), 'native fixture started');
  const nativePid = Number(readFileSync(ready, 'utf8'));
  return { launcher, nativePid, log };
}

function isGone(pid) {
  try { process.kill(pid, 0); return false; } catch (error) { return error.code === 'ESRCH'; }
}

function cleanup(setup, started) {
  if (started) {
    started.launcher.kill('SIGKILL');
    try { process.kill(started.nativePid, 'SIGKILL'); } catch {}
  }
  rmSync(setup.root, { recursive: true, force: true });
}

for (const signal of ['SIGHUP', 'SIGINT', 'SIGQUIT', 'SIGTERM']) {
  test(`${signal} to the launcher reaches the native child, mirrors its exit code and leaves no orphan`, {
    skip: process.platform === 'win32',
    timeout: PROCESS_TIMEOUT_MS,
  }, async () => {
    const setup = install(RECORDING_NATIVE);
    let started;
    try {
      started = await startLauncher(setup, { EXIT_CODE: '5' });
      const exited = once(started.launcher, 'exit');
      started.launcher.kill(signal);
      const [code, killedBy] = await exited;
      assert.equal(readFileSync(started.log, 'utf8'), `${signal}\n`);
      assert.equal(code, 5);
      assert.equal(killedBy, null);
      assert.ok(isGone(started.nativePid), 'native child is gone');
    } finally {
      cleanup(setup, started);
    }
  });
}

test('SIGHUP to the launcher reaches the child and leaves no orphan behind', {
  skip: process.platform === 'win32',
  timeout: PROCESS_TIMEOUT_MS,
}, async () => {
  const setup = install(RECORDING_NATIVE);
  let started;
  try {
    started = await startLauncher(setup, { EXIT_CODE: '7', DELAY_MS: '400' });
    const exited = once(started.launcher, 'exit');
    started.launcher.kill('SIGHUP');
    const [code, killedBy] = await exited;
    assert.equal(readFileSync(started.log, 'utf8'), 'SIGHUP\n');
    assert.equal(code, 7);
    assert.equal(killedBy, null);
    assert.ok(isGone(started.nativePid), 'the launcher outlived the child instead of orphaning it');
  } finally {
    cleanup(setup, started);
  }
});

test('a second signal is forwarded too and the launcher stays until the child exits', {
  skip: process.platform === 'win32',
  timeout: PROCESS_TIMEOUT_MS,
}, async () => {
  const setup = install(RECORDING_NATIVE);
  let started;
  try {
    started = await startLauncher(setup, { STOP_AFTER: '2', EXIT_CODE: '0' });
    const exited = once(started.launcher, 'exit');
    started.launcher.kill('SIGTERM');
    for (let attempts = 0; !existsSync(started.log) && attempts < 400; attempts++) {
      await new Promise((settle) => setTimeout(settle, 10));
    }
    assert.equal(started.launcher.exitCode, null, 'launcher waits for the child after one signal');
    started.launcher.kill('SIGINT');
    const [code] = await exited;
    assert.equal(readFileSync(started.log, 'utf8'), 'SIGTERM\nSIGINT\n');
    assert.equal(code, 0);
    assert.ok(isGone(started.nativePid));
  } finally {
    cleanup(setup, started);
  }
});

test('a child killed by a signal ends the launcher with the same signal', {
  skip: process.platform === 'win32',
  timeout: PROCESS_TIMEOUT_MS,
}, async () => {
  const setup = install('#!/usr/bin/env node\nprocess.kill(process.pid, "SIGTERM");\nsetInterval(() => {}, 1000);\n');
  try {
    const launcher = spawn(process.execPath, [join(setup.bin, 'agent-desktop')], {
      stdio: 'ignore',
      env: { ...process.env, AGENT_DESKTOP_MACOS_HELPER_PATH: setup.helper },
    });
    const [code, killedBy] = await once(launcher, 'exit');
    assert.equal(killedBy, 'SIGTERM');
    assert.equal(code, null);
  } finally {
    cleanup(setup);
  }
});

test('a child that cannot start ends the launcher with exit 1 and a message', {
  skip: process.platform === 'win32',
  timeout: PROCESS_TIMEOUT_MS,
}, async () => {
  const setup = install('#!/nonexistent/interpreter\n');
  try {
    const launcher = spawn(process.execPath, [join(setup.bin, 'agent-desktop')], {
      stdio: ['ignore', 'ignore', 'pipe'],
      env: { ...process.env, AGENT_DESKTOP_MACOS_HELPER_PATH: setup.helper },
    });
    let stderr = '';
    launcher.stderr.on('data', (chunk) => { stderr += chunk; });
    const [code] = await once(launcher, 'exit');
    assert.equal(code, 1);
    assert.match(stderr, /Error executing binary/);
  } finally {
    cleanup(setup);
  }
});
