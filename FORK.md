# This fork

`betoxf/universal-computer-use` is agent-desktop from [Vercel Labs](https://github.com/vercel-labs/agent-desktop), plus
UCU: everything that lets agents work on a Mac without getting in the user's way. Its history includes agent-desktop's,
so upstream merges in as usual.

| Where | What it holds |
| --- | --- |
| `betoxf/universal-computer-use`, branch `main` | Our product: upstream, our contributions, and `ucu/`. Installs clone and update from here. |
| `betoxf/agent-desktop`, branch `main` | An exact copy of upstream. Nothing is committed here. |
| `betoxf/agent-desktop`, branches `contrib/<topic>` | One improvement for upstream, cut from upstream's `main`, following upstream's `AGENTS.md`. |

`betoxf/agent-desktop` stays a GitHub fork of upstream so that `contrib/<topic>` branches can open PRs there. Its `ucu`
branch held UCU until it moved here and is no longer updated.

## Adding an improvement

Anything upstream might want starts on a `contrib/<topic>` branch and merges into `main` here. Open the upstream PR from
that branch, pushed to `betoxf/agent-desktop`, whenever it's ready: `main` doesn't wait for it. Work that only makes
sense for UCU goes straight to `ucu/`.

## Staying up to date

```bash
git remote add upstream https://github.com/vercel-labs/agent-desktop.git   # once
git fetch upstream
git checkout main && git merge upstream/main
```

`ucu/` keeps UCU's own README, tests and license notice. It runs on this repo's engine. The repository's front page on
GitHub is the root `README.md`, which is UCU's: when a merge from upstream changes that file, keep this repository's.

## What our engine adds

Keep these through a merge, on whatever upstream has rebuilt under them:

- **Chats on different apps don't wait for each other.** This is upstream's open PR #436, until upstream merges it.
  Two parts of it are newer than that PR: a gate, so that a step that needs the whole Mac gets its turn while other chats
  are busy, and the machine-wide lock for clicks in a build without the `ucu` feature, whose front guard can't tell two
  chats apart.
- **`mouse-click --app APP --xy X,Y`** clicks an app behind the user's windows. Upstream's
  `mouse-click --window-id ID --window-xy X,Y` refuses a point that another window covers, which is where an agent's
  app usually is.
- **The `ucu` feature** (`cargo build -p agent-desktop --features ucu`), which `ucu install` and `ucu update` build
  with. `crates/macos/src/system/caller.rs` says what it covers:
  - On its own, the engine refuses a headless action that would show a menu or a dialog, watches the user's front window
    beside every action, and refuses a shortcut sent to a background app. UCU does that work itself, so its build leaves
    it to the caller. Without the feature, an agent can't open a pop-up or a context menu in the background, and every
    click waits another quarter of a second.
  - On its own, the engine lists only the rows of a table or an outline that are on screen. UCU looks for a name in what
    a snapshot holds, so its build reads a list whole while that fits in one snapshot. Of a longer list it reads the
    rows on screen, and `look` says how many there are.
- **A scroll is checked by the first row of a list**, not by the list's own frame, which some apps keep in place
  (`content_origin` in `crates/macos/src/actions/scroll_read.rs`). Without it, scrolling such a list works and reports
  a failure.
