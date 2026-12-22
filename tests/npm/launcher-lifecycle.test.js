const assert = require('node:assert/strict');
const { EventEmitter } = require('node:events');
const { test } = require('node:test');
const { FORWARDED_SIGNALS, STATE, supervise, transition } = require('../../npm/bin/agent-desktop');

const EVENTS = [
  { type: 'spawn' },
  { type: 'error', message: 'boom' },
  { type: 'signal', signal: 'SIGINT' },
  { type: 'signal', signal: 'SIGTERM' },
  { type: 'exit', code: 0, signal: null },
  { type: 'exit', code: 7, signal: null },
  { type: 'exit', code: null, signal: 'SIGTERM' },
];
const DEPTH = 6;

function* sequences(depth, prefix = []) {
  yield prefix;
  if (depth === 0) return;
  for (const event of EVENTS) yield* sequences(depth - 1, [...prefix, event]);
}

function fakeProcess() {
  const proc = new EventEmitter();
  proc.platform = 'linux';
  return proc;
}

function drive(sequence) {
  const child = new EventEmitter();
  const proc = fakeProcess();
  const log = [];
  child.kill = (signal) => log.push({ kind: 'forward', signal });
  supervise(child, proc, {
    forward: (target, signal) => target.kill(signal),
    finish: (code, signal) => log.push({ kind: 'finish', code, signal }),
    fail: (message) => log.push({ kind: 'fail', message }),
    report: (message) => log.push({ kind: 'report', message }),
  });
  for (const event of sequence) {
    if (event.type === 'signal') proc.emit(event.signal);
    else if (event.type === 'spawn') child.emit('spawn');
    else if (event.type === 'error') child.emit('error', new Error(event.message));
    else child.emit('exit', event.code, event.signal);
  }
  return log;
}

function expectedLog(sequence) {
  const log = [];
  let alive = true;
  let spawned = false;
  for (const event of sequence) {
    if (!alive) break;
    if (event.type === 'spawn') spawned = true;
    else if (event.type === 'signal') log.push({ kind: 'forward', signal: event.signal });
    else if (event.type === 'exit') {
      log.push({ kind: 'finish', code: event.code, signal: event.signal });
      alive = false;
    } else if (!spawned) {
      log.push({ kind: 'fail', message: event.message });
      alive = false;
    } else log.push({ kind: 'report', message: event.message });
  }
  return log;
}

test('every event sequence up to depth 6 ends the launcher exactly as the contract says', () => {
  let count = 0;
  for (const sequence of sequences(DEPTH)) {
    count += 1;
    const log = drive(sequence);
    const label = JSON.stringify(sequence);
    assert.deepEqual(log, expectedLog(sequence), label);
    const endings = log.filter((entry) => entry.kind === 'finish' || entry.kind === 'fail');
    assert.ok(endings.length <= 1, `ends at most once: ${label}`);
    if (endings.length === 1) {
      assert.equal(log.at(-1), endings[0], `nothing follows the end: ${label}`);
    }
  }
  assert.equal(count, (EVENTS.length ** (DEPTH + 1) - 1) / (EVENTS.length - 1));
});

test('the transition table is total and done is absorbing', () => {
  for (const state of Object.values(STATE)) {
    for (const event of EVENTS) {
      const next = transition(state, event);
      assert.ok(Object.values(STATE).includes(next.state), `${state} on ${event.type}`);
      if (state === STATE.DONE) assert.deepEqual(next, { state: STATE.DONE, action: null });
      if (event.type === 'exit' && state !== STATE.DONE) assert.equal(next.state, STATE.DONE);
      if (event.type === 'signal' && state !== STATE.DONE) {
        assert.deepEqual(next.action, { type: 'forward', signal: event.signal });
      }
    }
  }
});

test('the states follow the lifecycle: spawned, running, signal forwarded, exited', () => {
  const signal = { type: 'signal', signal: 'SIGTERM' };
  const spawn = { type: 'spawn' };
  assert.equal(transition(STATE.STARTING, spawn).state, STATE.RUNNING);
  assert.equal(transition(STATE.STARTING, signal).state, STATE.STARTING_SIGNALED);
  assert.equal(transition(STATE.STARTING_SIGNALED, spawn).state, STATE.STOPPING);
  assert.equal(transition(STATE.RUNNING, signal).state, STATE.STOPPING);
  assert.equal(transition(STATE.STOPPING, signal).state, STATE.STOPPING);
  assert.equal(transition(STATE.STOPPING, { type: 'exit', code: 0, signal: null }).state, STATE.DONE);
});

test('the launcher forwards every catchable terminating POSIX signal', () => {
  assert.deepEqual(FORWARDED_SIGNALS, ['SIGHUP', 'SIGINT', 'SIGQUIT', 'SIGTERM']);
});
