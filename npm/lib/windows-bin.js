const { existsSync, realpathSync, readFileSync, writeFileSync } = require('fs');
const { dirname, isAbsolute, join, relative, resolve } = require('path');

const UNSAFE_TARGET = /[^\x20-\x7e]|["%!^&|<>'$`]/;
const SKIPPED_READ_CODES = new Set(['ENOENT', 'EISDIR']);

/**
 * One contract for every shim npm writes beside a global or local install.
 * Each shim finds the native binary from its own location at run time: `%~dp0`
 * in .cmd, `$basedir` in .ps1 and in the sh shim that Git Bash, MSYS2 and
 * Cygwin run. No shim holds an absolute install path, so a moved install, a
 * Volta staging directory or a non-ASCII profile path cannot break it, and
 * every shim stays plain ASCII for cmd.exe's OEM code page and Windows
 * PowerShell 5.1's ANSI reader.
 *
 * Each shim also keeps the call shape npm's `read-cmd-shim` recognises, because
 * `bin-links` reads every existing shim before relinking and turns a shim it
 * cannot parse into `ENOTASHIM`, which the installer reports as `EEXIST` and
 * never repairs: `"%~dp0\<target>" %*`, `"$basedir/<target>" $args` and
 * `"$basedir/<target>" "$@"`. `%~dp0` already ends in a separator, so the
 * literal `\` read-cmd-shim requires yields a doubled separator that Windows
 * collapses, the same shape npm's own cmd-shim writes.
 */
const SHIMS = [
  {
    name: 'agent-desktop.cmd',
    render: (target) => [
      '@echo off',
      `"%~dp0\\${target.replace(/\//g, '\\')}" %*`,
      'exit /b %errorlevel%',
      '',
    ].join('\r\n'),
  },
  {
    name: 'agent-desktop.ps1',
    render: (target) => [
      '#!/usr/bin/env pwsh',
      '$basedir=$PSScriptRoot',
      `& "$basedir/${target}" $args`,
      'exit $LASTEXITCODE',
      '',
    ].join('\r\n'),
  },
  {
    name: 'agent-desktop',
    startsWith: '#!/bin/sh',
    render: (target) => `#!/bin/sh\nbasedir=$(dirname "$(echo "$0" | sed -e 's,\\\\,/,g')")\nexec "$basedir/${target}" "$@"\n`,
  },
];

function readShim(path) {
  try {
    return readFileSync(path, 'utf8');
  } catch (error) {
    if (SKIPPED_READ_CODES.has(error.code)) return null;
    throw error;
  }
}

module.exports = function linkWindowsBin(directory, binaryName) {
  const binary = resolve(directory, binaryName);
  if (!existsSync(binary)) return false;
  const entry = join(directory, 'agent-desktop');
  let ancestor = directory;
  let linked = false;
  for (;;) {
    for (const destination of [ancestor, join(ancestor, '.bin')]) {
      const target = relative(destination, binary).replace(/\\/g, '/');
      if (isAbsolute(target) || UNSAFE_TARGET.test(target)) continue;
      const targets = [relative(destination, entry).replace(/\\/g, '/')];
      const alias = join(ancestor, 'agent-desktop', 'bin', 'agent-desktop');
      try {
        if (existsSync(alias) && realpathSync(alias) === realpathSync(entry)) {
          targets.push(relative(destination, alias).replace(/\\/g, '/'));
        }
      } catch {}
      const matches = (contents) => targets.some((candidate) =>
        contents.includes(`${candidate}"`) || contents.includes(`${candidate}'`));
      for (const shim of SHIMS) {
        const path = join(destination, shim.name);
        if (path === entry) continue;
        try {
          const contents = readShim(path);
          if (contents === null) continue;
          if (shim.startsWith && !contents.startsWith(shim.startsWith)) continue;
          if (!matches(contents.replace(/\\/g, '/'))) continue;
          writeFileSync(path, shim.render(target));
          linked = true;
        } catch (error) {
          process.stderr.write(`agent-desktop: Native command optimization skipped: ${error.message}\n`);
        }
      }
    }
    const parent = dirname(ancestor);
    if (parent === ancestor) return linked;
    ancestor = parent;
  }
};
