<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="ucu/assets/brand/ucu-logo-dark.svg">
    <img src="ucu/assets/brand/ucu-logo-light.svg" alt="UCU: Universal Computer Use" width="260">
  </picture>

  <h3>Universal Computer Use</h3>
  <p><strong>Your agents work in your Mac's apps, and you don't get interrupted.</strong></p>
  <p>An MCP server that lets Claude Code, Codex, opencode and other agents click, type and read in the background: your pointer doesn't move and your window keeps the focus. Built on <a href="https://github.com/vercel-labs/agent-desktop">agent-desktop</a> from Vercel Labs.</p>

  <p>
    <a href="ucu/LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-2563EB" alt="Apache-2.0 license"></a>
    <img src="https://img.shields.io/badge/macOS-only-111827" alt="macOS only">
    <img src="https://img.shields.io/badge/MCP-server-111827" alt="MCP server">
    <img src="https://img.shields.io/badge/engine-Rust-B7410E" alt="Rust engine">
    <img src="https://img.shields.io/badge/server-Python%203.9%2B-3776AB" alt="Python 3.9 or newer">
  </p>

  <p>
    <a href="#install">Install</a> ·
    <a href="#quick-start">Quick start</a> ·
    <a href="#see-it-work">See it work</a> ·
    <a href="#tools">Tools</a> ·
    <a href="#how-it-works">How it works</a> ·
    <a href="#sign-in-with-a-touch">Sign in</a> ·
    <a href="#at-the-notch">At the notch</a> ·
    <a href="#how-fast-it-is">Speed</a> ·
    <a href="#faq">FAQ</a> ·
    <a href="ucu/README.md">Full reference</a> ·
    <a href="FORK.md">Fork notes</a>
  </p>
</div>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="ucu/assets/readme/hero-dark.png">
    <img src="ucu/assets/readme/hero-light.png" alt="Illustration: on your screen you type in your own window while an agent's blue cursor works in a window behind it. On the agent's private desktop, out of your sight, the same chat works in Calculator and in a browser." width="880">
  </picture>
</p>

## Why UCU

**The main difference: agents don't interrupt you.** Computer use usually takes over the pointer and the screen, so
you wait while the agent works. UCU's agents work in the background, in apps you aren't looking at or on a private
desktop you never see, while you keep typing in your own window. When an agent needs you, for an approval or a touch,
it asks at the notch and your window keeps the focus. The few steps that can still reach you are listed under
[Will an agent ever interrupt me?](#faq)

| Capability | What it gives you |
| --- | --- |
| Works in the background | Agents click, type and read other apps without moving your pointer or taking focus. |
| Stays out of your way | A closed app opens on a private desktop you never see, and apps agents drive can't take your focus. |
| Has its own desktop | Apps that need clicks by position run on a private desktop you never see. |
| Clicks anything | A click by position presses the element at that point, or sends raw input to the window, even a canvas with no accessibility tree. It goes to the window the agent read, also under another window of the same app. |
| Shares your browsers | The `safari` and `chrome` tools work in the agent's own window, so you keep your tabs and your keyboard. |
| Runs side by side | Each chat has its own engine, and is told when another is using the same app. |
| Has its own cursors | Each chat gets a cursor color of its own, so you can tell at a glance who is doing what. |
| Sees every window | Agents are told when an app opens a new window, a sheet or a system dialog, with its text and buttons. |
| Hears errors | When an app plays the macOS alert sound, the agent is told. |
| Light on tokens and round trips | The model reads short numbered text and only what changed, acts by name, and does many steps in one call. |
| You choose the apps | Every app is approved except the ones you deny, with one command. |
| Shows who did what | Every app a chat uses is logged with the agent and folder that used it. |

## Install

You need:

- macOS, with the Xcode Command Line Tools (`xcode-select --install`)
- Rust, through [rustup](https://rustup.rs)
- Python 3.9 or newer
- The `codex` or `claude` CLI on your `PATH`, or an existing opencode configuration

```bash
git clone https://github.com/betoxf/universal-computer-use.git
cd universal-computer-use/ucu
./ucu install
./ucu doctor
```

UCU runs from the `ucu/` folder, so keep that clone. The `./ucu` commands in this README are run from `ucu/`. If
`doctor` reports a problem, it says what to do next.

For Codex alone, use `./ucu install --client codex` and `./ucu doctor --client codex`. In Codex, review UCU's
`Stop`, `SubagentStop` and `Interrupt` hooks with `/hooks`. Until you trust them, UCU uses idle cleanup.
See [Codex setup and diagnostics](ucu/README.md#codex-setup-and-diagnostics).

By default, installation selects Claude Code if available, otherwise Codex, plus opencode if configured.
Use `./ucu install --all` to point every detected client at this checkout.

<details>
<summary><strong>What <code>./ucu install</code> changes</strong></summary>

It backs up what it changes to `~/Library/Application Support/ucu/backups/<time>/`, then:

- builds the engine to `~/.local/bin/ucu-engine` and the helper to `~/.local/bin/ucu-window`
- writes the approval policy, unless you already have one
- registers the server for the clients you select
- for Codex, updates the UCU entry in `$CODEX_HOME/config.toml` and adds turn hooks to `$CODEX_HOME/hooks.json`
- for Claude Code, registers UCU in `~/.claude.json` and adds a `Stop` hook to `~/.claude/settings.json`
- for opencode, updates `~/.config/opencode/opencode.json`
- lets UCU's Chrome extension start its host, if Chrome is set up

</details>

## Quick start

1. **Install it** with the commands above, and check it with `./ucu doctor`.
2. **Grant access to the app that runs your agent**, such as Terminal: Accessibility, and Screen Recording for
   screenshots, in **System Settings > Privacy & Security**. `./ucu permissions` lists what is granted and what each
   permission is for, and it asks macOS for nothing. When a chat starts and something is missing, the notch shows the
   same list.
3. **Start a new session.** Open sessions need a restart to pick UCU up.
4. **Ask for something in an app**, for example:

   ```text
   Open Calculator and work out 12 + 34.
   ```

   The agent reads Calculator, presses the keys and reads the answer. If Calculator was closed, it opens on the
   agent's private desktop, so nothing moves on your screen.

To make UCU the default for Mac apps, add this instruction to `~/.codex/AGENTS.md` or `~/.claude/CLAUDE.md`.

```markdown
For native Mac apps, use the `ucu` MCP server. Start with `look`, then use `act`. Respect denied apps.
```

## See it work

<p align="center">
  <img src="ucu/assets/demo.gif" alt="A terminal: an MCP client calls ucu's look on Calculator and gets its window as numbered text, then act clicks All Clear, 1, 2, Add, 3, 4 and Equals by name and gets back only what changed, 12 + 34 and 46, then look with find reads the answer, 46" width="600">
</p>

A real session, recorded as it ran in November 2026: an MCP client reads Calculator, works out 12 + 34 in one call,
and reads the answer. Calculator is on the agent's private desktop, out of sight, and a session before the recording
left it showing 7 × 6. To run it yourself: `python3 -I ucu/scripts/demo.py`.

## Choosing which apps agents can use

Agents can use every app except the ones you deny. A new install denies password managers, Keychain Access
and System Settings.

```bash
./ucu deny "Mail"      # block an app
./ucu allow "Mail"     # unblock it
./ucu denied           # list the blocked apps
```

Changes apply at the next call, with no restart. Names match regardless of case, and a bundle id such as
`com.apple.mail` works too. The list is in `~/Library/Application Support/ucu/policy.json`. If that file is missing or
broken, no app is used, so a denied app can't slip through.

The first use of each app by a chat, and every refusal, goes to `~/Library/Logs/ucu/approve.log`:

```
2026-10-31 14:02:11 claude-code:my-project allowed Google Chrome
2026-10-31 14:02:40 opencode:website denied Mail
```

## Tools

| Tool | What it does |
| --- | --- |
| `look` | Reads an app's window as short numbered text, then only what changed. `find` returns only the lines with a text, and `screenshot` adds a picture. |
| `act` | Runs steps in order and returns what changed. Target an element by number, name or position. Use [`open-file`](ucu/README.md#open-a-local-document) alone to send a document to a private app. |
| `list_windows` | Lists the windows of one app or of every app, and says where each is: on your screen, on an agent's desktop or on another Space. |
| `focus_window` | Makes a window its app's main window. Bringing it forward requires an explicit request from you (`user_requested`) or a step you need to take (`ask`). |
| `move_to_desktop` | Moves an app's windows to the agent's private desktop. The system file browser stays on yours. |
| `safari`, `chrome` | Work in the agent's own tabs: open, read, click, type, wait, upload and take a screenshot. |
| `ask_user` | Asks you at the notch before a sensitive step, without taking focus or stopping the agent's turn. |
| `vault` | Fills saved logins and captures or pastes API keys. The secret never enters the chat. |

A step is `{do, on, ...}`, where `on` is a number from `look`, or `{do, name, ...}` with the element's name, which
needs no `look` first:

```json
{"app": "Calculator", "steps": [{"do": "click", "on": 15}, {"do": "click", "name": "Equals"}]}
```

A model's round trip costs far more than the action it asks for, so the tools are made to save round trips: many steps
go in one call, a named element is found in the window as it is now, and each answer carries only what changed. Every
argument and rule is in the [full reference](ucu/README.md#tools).

## How it works

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="ucu/assets/readme/how-it-works-dark.png">
    <img src="ucu/assets/readme/how-it-works-light.png" alt="Diagram: Claude Code, opencode or any MCP client calls look and act on the UCU server and gets back short text and what changed. The server drives four parts: ucu-engine, ucu-window, browser.js and ucu-island. They read and press apps on the agent's private desktop, and ask you at the notch of your own screen." width="880">
  </picture>
</p>

Each chat starts its own UCU server, which speaks MCP over stdio. The server turns a window into short numbered text,
sends each step to the engine, and answers with what changed. The engine reads apps and presses in them through the
macOS accessibility tree, so an app doesn't have to be in front. A helper holds the private desktop, a virtual display
where closed apps open out of your sight, and the notch app asks you when a step needs your say.

- **[Staying out of your way](ucu/README.md#staying-out-of-your-way):** every action works in the background, and an app that comes forward by itself is put
  back. Steps that need the real pointer wait until your hands are still, and give it back afterwards.
- **[The private desktop](ucu/README.md#the-private-desktop):** a virtual display of 1920 by 1200 that appears in System Settings > Displays while an agent
  needs it. Click an app's Dock icon and its windows come back to your screen.
- **[Safari and Chrome](ucu/README.md#safari-and-chrome):** agents work in tabs of their own while you keep yours. Changing one of your tabs needs you to
  ask for it.
- **[What an agent is told about you](ucu/README.md#what-an-agent-is-told-about-you):** which app you are in and whether you are typing, so it can choose when to work.
  UCU keeps no history of what you did.
- **[Several agents](ucu/README.md#several-agents):** each chat has its own engine and its own cursor color, and is told when another chat used the
  same app in the last 3 minutes. Hover over a Codex cursor to see its chat title when available.
- Run [`./ucu stats --client codex`](ucu/README.md#local-statistics) to see today's call counts, success rates,
  mean times and retries. Omit `--client codex` for all clients.

| Path | What it does |
| --- | --- |
| `ucu/ucu` | The `install`, `uninstall`, `update`, `doctor`, `stats`, `permissions`, `deny`, `allow`, `denied`, `vault` and `island` commands. |
| `ucu/scripts/ucu-proxy.py` | The MCP server. It runs the engine, keeps the deny list, renders windows as short text, scrubs secrets and adds notes. |
| `ucu/native/ucu-window.swift` | `ucu-window list/focus` and `ucu-window watch`, which opens apps hidden, reports new windows and auth prompts, holds the private desktop and draws each chat's cursor. |
| `ucu/native/ucu-island.swift` | Shared per-user daemon (`~/.local/bin/ucu-island`) over `island.sock` that renders the MacBook Notch Dynamic Island and owns the Keychain-backed AES-GCM secret vault. |
| `ucu/native/browser.js` | The browser side of the `safari` and `chrome` tools, run with `osascript`. |
| `ucu/chrome-extension/` | UCU's Chrome extension, which makes the agent's window and loads addresses with Chrome staying behind. |
| `ucu/scripts/ucu-chrome-host.py` | The extension's native messaging host. It relays between the extension and each chat's server over `~/Library/Application Support/ucu/chrome.sock`. |
| [FORK.md](FORK.md) and the rest of this repository | [agent-desktop](https://github.com/vercel-labs/agent-desktop), the Rust engine UCU drives, with UCU's changes to it. |

## Sign in with a touch

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="ucu/assets/readme/sign-in-dark.png">
    <img src="ucu/assets/readme/sign-in-light.png" alt="Three steps beside pictures of the notch. 1, Choose the account: the notch asks Which account? for github.com and lists a passkey and two passwords, each with a Use button. 2, Touch the sensor: the notch shows a Touch ID mark and Sign in to github.com. 3, Signed in: the notch shows Signing in, then a green check and Done." width="880">
  </picture>
</p>

When a site in Safari asks for a sign-in, the agent calls `vault` with `op: "fill"`. Where UCU's own vault holds no
login for the site, UCU uses what Safari has saved in Passwords. The page stays in the agent's hidden tab the whole
time:

1. **Choose the account.** UCU reads the accounts Safari lists for the site. One account saved for that site is used
   without a question. With several, the notch asks `"Which account?"` and you click **Use** on a row.
2. **Touch the sensor.** Safari asks for Touch ID in a sheet of the hidden window, and the notch names the site. macOS
   reads a finger only for the app in front, so UCU waits for a pause in your typing and gives your app back when
   you move again.
3. **Signed in.** Safari fills the form itself, so UCU and the agent never get the password. The notch app remembers
   the account you chose for that site, and the next sign-in there doesn't ask which.

A passkey signs in the same way. This is built for Safari and measured on Safari 27.2. In Chrome, the agent's window
comes to you and you touch there. Timings and limits are in the
[full reference](ucu/README.md#notch-island--encrypted-vault).

## At the notch

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="ucu/assets/readme/notch-dark.png">
    <img src="ucu/assets/readme/notch-light.png" alt="Five pictures of the notch. Three colored agent cursors at the left of the notch. A preview under the notch of the browser window one agent is working in, with its name and what it is doing. An approval with Allow, deny, Always everywhere and View buttons. A login form titled Sign in to github.com, stored encrypted in the UCU vault and hidden from the agent. A list titled ucu access, 2 to grant, with a row for each permission and Open Settings buttons." width="880">
  </picture>
</p>

Sensitive steps don't interrupt your window or put passwords and API keys into the chat:

- **Who is working:** each agent's cursor sits at the notch while it works. Hover one to see what that agent sees,
  and click the preview to bring that app to you.
- **Approvals:** for a step such as clicking `"Continue with Google"`, the notch opens without taking focus, and you
  allow or deny it there, or with `⌃⌥↵` and `⌃⌥⎋`.
- **Encrypted vault:** logins and captured API keys live in an AES-256-GCM vault whose key is in the macOS Keychain.
  A login you type at the notch is kept there. An agent gets an id and a masked preview, never the secret.
- **Permission list:** when a chat starts and something is missing, the notch lists what each permission is for and
  opens the right pane. UCU grants nothing itself. A screenshot that needs Screen Recording waits there for your
  grant and is then taken. If macOS offers to quit the app once you grant it, choose **Later**: quitting it ends the
  chat.

The pictures in these two sections are the notch app's own drawing of each state, with sample names.
`~/.local/bin/ucu-island render-preview notch.png` draws them all into a file and puts nothing on your screen.
`./ucu island demo passkey` previews a prompt at your notch, and `./ucu vault list` shows what the vault holds. The
[full reference](ucu/README.md#notch-island--encrypted-vault) has the rest.

## How fast it is

One M3 Max with macOS 27.2, on apps on the private desktop. Run it yourself with `python3 -I ucu/benchmarks/run.py`.

| Test (median) | UCU |
| --- | ---: |
| Start the server | 45 ms |
| Read a small window (Calculator) | 260 ms |
| Tokens to read a small window | 169 |
| A click, and reading what it changed | 0.5 s |
| A task: `12 + 34 =` and read the answer | 1.5 s |
| The same task by the buttons' names | 1.5 s, in one call instead of a look and an act |
| A step that changes nothing | 0.9 s |
| A look with a screenshot | 0.4 s, a 21 KB picture |
| Read a large window (Font Book) | 1.1 s |
| Tokens to read a large window | 1,403 |
| Tokens to find one thing in it with `find` | 86 |
| Tokens to set up a session | 2,288 |
| Server memory | 23 MB, plus about 20 MB for each chat's engine while it runs |

Tokens are estimated as characters / 4. On a long web page, a Wikipedia article in Chrome, a `look` is 4,150 tokens
where the whole tree is 12,454, a `find` in it 63, and the page's first 300 links and controls are 4,285. A step
that changes nothing on that page takes 1.1 s, and a screenshot of its 1280 x 900 window is 290 KB.

## Before you use it

- **Agents get real access.** Anything an app can do, an agent can do through it. Deny the apps you want to keep them
  out of.
- **The private desktop is a virtual display.** It uses a private macOS feature, and it appears in your display settings
  while an agent needs it.
- **Raw clicks use a macOS function Apple doesn't document.** Without it, a click by position only reaches elements that
  can be pressed.

## Other MCP clients

Any client that speaks MCP over stdio can run the server directly, once `./ucu install` has built the engine:

```json
{
  "command": "python3",
  "args": ["-I", "/path/to/universal-computer-use/ucu/scripts/ucu-proxy.py"]
}
```

Without a turn hook, UCU treats 2 minutes without a tool call as the end of the turn.

## Update and uninstall

### Update

UCU keeps itself up to date. As a chat starts, its server looks for new commits on the branch this clone follows, at most
every 10 minutes and in the background. It fast-forwards the clone and rebuilds the engine or `ucu-window` when their
code changed, and the next chat runs the new version. It leaves a clone with local changes or commits of its own alone,
and undoes an update whose engine doesn't build. What it did is in `~/Library/Logs/ucu/update.log`.

Run `./ucu update` to update now. With `./ucu update --client codex`, UCU first checks that Codex uses this
checkout. All clients that use the checkout share the update.

To turn off automatic updates, run the following command.

```bash
touch ~/Library/Application\ Support/ucu/no-auto-update
```

### Uninstall

```bash
./ucu uninstall
```

This removes UCU from registered clients and removes the shared engine, helpers and Chrome extension host.
Your policy, encrypted vault, logs and backups stay in `~/Library/Application Support/ucu/` and `~/Library/Logs/ucu/`.

Use `./ucu uninstall --client codex` to remove only the Codex registration and UCU hooks. This keeps the shared
components. After removing clients individually, `./ucu uninstall --all` also removes the shared components.

## FAQ

**Will an agent ever interrupt me?**
Rarely, and never in the middle of your typing. Reading, clicking and typing in an app happen in the background. Three
things can reach you. A scroll or a drag at a position needs the real pointer, and a drag the front too, so UCU waits
until you have done nothing for a moment, makes the step, and gives both back. A Touch ID sign-in in Safari needs
Safari to be the app in front while your finger is read, which UCU does in a pause of yours with nothing on your
screen moving. And when you have to act in an app yourself, such as to sign in, the agent brings that window to you
and says what it needs.

**Does it move my mouse or take my keyboard?**
No. Reading, clicking and typing work on apps in the background. The one exception is a scroll or a drag at a
position, described above: the pointer goes back where you had it.

**Which agents does it work with?**
The installer supports Claude Code, Codex and opencode. Any other client that speaks MCP over stdio can
[run the server directly](#other-mcp-clients).

**Can an agent see my passwords?**
No. A saved login is filled by the vault or by Safari itself, a captured API key comes back as an id, and known vault
secrets are scrubbed from what an agent reads.

**How do I keep agents out of an app?**
Run `./ucu deny "Mail"`. A new install already denies password managers, Keychain Access and System Settings.

**What is the extra display in System Settings?**
An agent's private desktop, called UCU Agent Desktop. Each chat that needs one gets its own. UCU makes it on first use and
removes it when the chat no longer needs it.

**How is UCU different from agent-desktop?**
[agent-desktop](https://github.com/vercel-labs/agent-desktop) is the engine: a command-line tool that reads and
presses apps through accessibility. UCU drives it as an MCP server and adds the private desktop, the browser tools,
the notch and the vault. [FORK.md](FORK.md) says how the two stay in sync.

**Does it run on Windows or Linux?**
No. UCU is for macOS.

## Tests

```bash
python3 -m unittest discover -s ucu/tests
```

These run the real server and installer against a fake engine in a temporary `HOME`, with fake `claude`, `swiftc` and
`cargo`.

## Credits

Built on [agent-desktop](https://github.com/vercel-labs/agent-desktop) from Vercel Labs (Apache-2.0). The engine's
license is in [LICENSE](LICENSE) at the repository root.

UCU is an independent project. It is not affiliated with, endorsed by or sponsored by Anthropic, Apple, Google or any
other company whose product it works with. Claude, Safari, Chrome and the other names here are trademarks of their
owners, used only to say what this project works with.

## License

UCU: [Apache-2.0](ucu/LICENSE), Copyright 2026 Humberto Prado.

The agent-desktop engine included in this repository remains [Apache-2.0](LICENSE), Vercel Labs. Required license and attribution files are kept as they were received.
