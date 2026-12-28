const { execFileSync } = require('node:child_process');
const { readFileSync } = require('node:fs');
const { resolve } = require('node:path');
const { releaseVersion } = require('./release-version');

const DOCS_PATH = 'apps/docs/content/docs/changelog.mdx';

function baseRef(argv) {
  const index = argv.indexOf('--base');
  if (index === -1) return process.env.BASE_REF ?? 'HEAD';
  const value = argv[index + 1];
  if (!value) throw new Error('--base needs a git revision');
  return value;
}

function versionAt(root, ref) {
  const toml = execFileSync('git', ['show', `${ref}:Cargo.toml`], {
    cwd: root,
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'ignore'],
  });
  return releaseVersion(toml);
}

function newestRelease(markdown) {
  const match = markdown
    .replaceAll('\r\n', '\n')
    .match(/^##\s+\[?v?(\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?)\]?/m);
  return match ? match[1] : null;
}

function check(root = process.cwd(), base = 'HEAD') {
  const headVersion = releaseVersion(readFileSync(resolve(root, 'Cargo.toml'), 'utf8'));
  let baseVersion;
  try {
    baseVersion = versionAt(root, base);
  } catch {
    throw new Error(`cannot read the workspace version from Cargo.toml at ${base}`);
  }
  if (baseVersion === headVersion) {
    console.log(`docs changelog: workspace version is unchanged at ${headVersion}, skipping`);
    return;
  }

  const changelogVersion = newestRelease(readFileSync(resolve(root, 'CHANGELOG.md'), 'utf8'));
  if (changelogVersion !== headVersion) {
    throw new Error(
      `CHANGELOG.md starts at ${changelogVersion ?? 'no release'}, but Cargo.toml is ${headVersion}. ` +
        `Add the ${headVersion} section to CHANGELOG.md.`,
    );
  }

  const docsVersion = newestRelease(readFileSync(resolve(root, DOCS_PATH), 'utf8'));
  if (docsVersion !== headVersion) {
    throw new Error(
      `${DOCS_PATH} starts at ${docsVersion ?? 'no release'}, but Cargo.toml is ${headVersion}. ` +
        `Add the ${headVersion} section to the docs changelog.`,
    );
  }

  console.log(`docs changelog: ${DOCS_PATH} covers ${headVersion}`);
}

if (require.main === module) {
  try {
    check(process.cwd(), baseRef(process.argv.slice(2)));
  } catch (error) {
    console.error(`FAIL: ${error.message}`);
    process.exitCode = 1;
  }
}

module.exports = { check, newestRelease };
