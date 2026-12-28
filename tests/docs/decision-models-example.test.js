const assert = require('node:assert/strict');
const { mkdtempSync, readFileSync, writeFileSync } = require('node:fs');
const { tmpdir } = require('node:os');
const { join } = require('node:path');
const { test } = require('node:test');
const { pathToFileURL } = require('node:url');

const BUTTON = '@s8f3k2p9:e2';
const FIELD = '@s8f3k2p9:e3';
const UNOFFERED = '@s8f3k2p9:e9';
const NON_COERCIBLE = { toString: null, valueOf: null };
const SNAPSHOT_ARGS = ['snapshot', '--app=Document', '-i', '--compact'];

const guidePath = join(__dirname, '..', '..', 'apps/docs/content/docs/guides/decision-models.mdx');
const blocks = [...readFileSync(guidePath, 'utf8').matchAll(/```javascript\n([\s\S]*?)```/g)];
assert.equal(blocks.length, 1, 'the guide must hold exactly one JavaScript example');

const moduleDir = mkdtempSync(join(tmpdir(), 'agent-desktop-example-'));
const modulePath = join(moduleDir, 'example.mjs');
writeFileSync(modulePath, blocks[0][1], 'utf8');
let example;
const load = () => (example ??= import(pathToFileURL(modulePath).href));

const CANDIDATES = [
  { id: BUTTON, role: 'button', name: 'Save', actions: ['Click', 'SetFocus'] },
  { id: FIELD, role: 'textfield', name: 'Note', actions: ['SetValue'] },
];
const OFFERED = new Map(CANDIDATES.map(({ id, role, actions }) => [id, { id, role, states: ['enabled'], actions }]));

const TREE = {
  ref_id: '@s8f3k2p9:e1',
  role: 'window',
  states: ['enabled'],
  children: CANDIDATES.map(({ id, role, name, actions }) => ({ ref_id: id, role, name, states: ['enabled'], available_actions: actions })),
};
const snapshotReply = JSON.stringify(JSON.stringify({ ok: true, data: { tree: TREE } }));
const actionReply = JSON.stringify(JSON.stringify({ ok: true, data: { disposition: { delivery: 'delivered_verified' } } }));
const STUB = `#!/usr/bin/env node
const { appendFileSync } = require('node:fs');
const args = process.argv.slice(2);
appendFileSync(process.env.CALL_LOG, JSON.stringify(args) + String.fromCharCode(10));
process.stdout.write(args[0] === 'snapshot' ? ${snapshotReply} : ${actionReply});
`;

async function runLoop(choice) {
  const dir = mkdtempSync(join(tmpdir(), 'agent-desktop-loop-'));
  writeFileSync(join(dir, 'agent-desktop'), STUB, { encoding: 'utf8', mode: 0o755 });
  const log = join(dir, 'calls.jsonl');
  writeFileSync(log, '', 'utf8');
  const saved = { PATH: process.env.PATH, CALL_LOG: process.env.CALL_LOG, fetch: globalThis.fetch };
  process.env.PATH = `${dir}:${process.env.PATH}`;
  process.env.CALL_LOG = log;
  globalThis.fetch = async () => ({ ok: true, json: async () => choice });
  try {
    const { runDecisionLoop } = await load();
    const options = { app: 'Document', goal: 'save the note', endpointUrl: 'https://decision.invalid/decide', apiKey: 'k', maxSteps: 1 };
    const outcome = await runDecisionLoop(options);
    const calls = readFileSync(log, 'utf8').split('\n').filter(Boolean).map((line) => JSON.parse(line));
    return { outcome, calls };
  } finally {
    if (saved.CALL_LOG === undefined) delete process.env.CALL_LOG;
    else process.env.CALL_LOG = saved.CALL_LOG;
    process.env.PATH = saved.PATH;
    globalThis.fetch = saved.fetch;
  }
}

test('allowlisted actions build exact argv', async () => {
  const { actionArgv } = await load();
  assert.deepEqual(actionArgv({ action: 'click', target: BUTTON }, OFFERED), ['click', '--', BUTTON]);
  assert.deepEqual(actionArgv({ action: 'focus', target: BUTTON }, OFFERED), ['focus', '--', BUTTON]);
  assert.deepEqual(actionArgv({ action: 'set-value', target: FIELD, value: '--help' }, OFFERED), [
    'set-value', '--', FIELD, '--help',
  ]);
});

test('subcommands outside the allowlist are refused', async () => {
  const { actionArgv } = await load();
  for (const action of ['screenshot', 'launch', 'constructor', 'session', 'batch', 'mcp', 'press']) {
    assert.equal(actionArgv({ action, target: BUTTON }, OFFERED), null, action);
  }
});

test('unoffered refs and unadvertised capabilities are refused', async () => {
  const { actionArgv } = await load();
  assert.equal(actionArgv({ action: 'click', target: UNOFFERED }, OFFERED), null);
  assert.equal(actionArgv({ action: 'expand', target: BUTTON }, OFFERED), null);
  assert.equal(actionArgv({ action: 'set-value', target: BUTTON, value: 'x' }, OFFERED), null);
});

test('non-string action, target, and payload are refused', async () => {
  const { actionArgv } = await load();
  assert.equal(actionArgv({ action: ['set-value'], target: FIELD, value: 'hello' }, OFFERED), null);
  assert.equal(actionArgv({ action: NON_COERCIBLE, target: FIELD }, OFFERED), null);
  assert.equal(actionArgv({ action: 'click', target: [BUTTON] }, OFFERED), null);
  assert.equal(actionArgv({ action: 'click', target: NON_COERCIBLE }, OFFERED), null);
  for (const value of [undefined, null, 42]) {
    assert.equal(actionArgv({ action: 'set-value', target: FIELD, value }, OFFERED), null, String(value));
  }
});

test('the loop runs only the allowlisted argv', async () => {
  const { outcome, calls } = await runLoop({
    action: 'set-value', target: FIELD, value: '--app=Other', confidence: 0.99, destructive: false,
  });
  assert.equal(outcome.stopped, 'max_steps');
  assert.deepEqual(calls, [SNAPSHOT_ARGS, ['set-value', '--', FIELD, '--app=Other']]);
});

test('the loop spawns no action for a refused reply', async () => {
  const refused = [
    { action: ['set-value'], target: FIELD, value: 'hello' },
    { action: NON_COERCIBLE, target: FIELD },
    { action: 'click', target: [BUTTON] },
    { action: 'click', target: NON_COERCIBLE },
    { action: 'screenshot', target: BUTTON },
    { action: 'click', target: UNOFFERED },
  ];
  for (const choice of refused) {
    const { outcome, calls } = await runLoop({ ...choice, confidence: 0.99, destructive: false });
    assert.equal(outcome.stopped, 'not_allowed');
    assert.deepEqual(calls, [SNAPSHOT_ARGS]);
  }
});
