> The GitHub front page of this repository is the [root README](../README.md). This file is the full UCU reference; install and command examples here assume you are in `ucu/`.

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/ucu-logo-dark.svg">
    <img src="assets/brand/ucu-logo-light.svg" alt="UCU: Universal Computer Use" width="220">
  </picture>

  <h3>Universal Computer Use</h3>
  <p><strong>Let your AI agents use your Mac's apps in the background, without touching your mouse or getting in your way.</strong></p>
  <p>Fast, light on tokens, and ready for Claude Code, Codex, opencode and any MCP client. Built on <a href="https://github.com/vercel-labs/agent-desktop">agent-desktop</a> from Vercel Labs.</p>
</div>

## Why UCU

| Capability | What it gives you |
| --- | --- |
| Works in the background | Agents click, type and read other apps without moving your pointer or taking focus. |
| Stays out of your way | UCU opens apps on a private desktop and tries to restore focus if one comes forward. |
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

## How fast it is

One M3 Max with macOS 27.2, on apps on the private desktop. Run it yourself with `python3 -I benchmarks/run.py`.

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

## Requirements

- macOS, with the Xcode Command Line Tools (`xcode-select --install`)
- Rust, through [rustup](https://rustup.rs)
- Python 3.9 or newer
- The `codex` or `claude` CLI on your `PATH`, or an existing opencode configuration

## Install

```bash
git clone https://github.com/betoxf/universal-computer-use.git
cd universal-computer-use/ucu
./ucu install
./ucu doctor
```

UCU runs from this folder, so keep it, and it updates itself from there (see [Update](#update)). Start a new session
to pick it up. If `doctor` reports a problem, it says what to do next. The app that
runs your agent, such as Terminal, needs Accessibility permission in **System Settings > Privacy & Security >
Accessibility**, and Screen Recording for screenshots.

`./ucu permissions` lists what ucu's tools need from macOS and the browsers, what each is for, and whether it is
granted: Accessibility, Screen Recording, control of Safari and of Chrome, and each browser's **Allow JavaScript from Apple Events**. It names the
app the grants belong to, and it asks for nothing, so no prompt comes up. A `?` marks what ucu can't read, such as
Safari's setting, and control of a browser that macOS hasn't asked about yet: macOS asks at the first step an agent
takes in that browser, and there is nothing to turn on before. `--json` prints the same list for a program, and it
exits with 1 when something is missing. Not in the list yet: Touch ID and Safari's AutoFill settings, which a sign-in
with a saved account needs. ucu asks for no Input Monitoring.

When you turn on Screen Recording, macOS may offer to quit the app that runs your agent. Choose **Later**: quitting
it ends its chats. ucu takes each picture, and reads each grant, with a process that starts then, so it is built to
need no restart. A picture an agent asks for while Screen Recording is missing waits for you: the notch lists the
permission, and the picture is taken once you grant it, within 90 seconds, so the agent's step goes on by itself. It
doesn't wait where you closed the list on Screen Recording before, and the agent is told what to tell you. That a
picture works before the app is quit hasn't been measured on a fresh grant yet: if it still fails after you grant
it, quit the app and open it again.

When a chat starts and something is missing, the notch shows the same list. A row that has a pane in System Settings
gets an **Open Settings** button, and the row turns green once you grant it. The list grants nothing and asks macOS
for nothing. It stays while the chat reads it again, every 3 s for up to 5 minutes, and goes by itself after that or
once everything is granted. **Later** closes it and puts off what is still missing: the next chat lists it again only
when something else is missing, or for another app that runs an agent. What was put off is in
`~/Library/Application Support/ucu/permissions-put-off.json`; delete the file to see the list again.
`./ucu island demo permissions` previews the card for 12 s.

`./ucu install` backs up what it changes to `~/Library/Application Support/ucu/backups/<time>/`, then:

- builds the engine to `~/.local/bin/ucu-engine` and the helper to `~/.local/bin/ucu-window`
- writes the approval policy, unless you already have one
- registers the server for the clients you select
- for Codex, updates the UCU entry in `$CODEX_HOME/config.toml` and adds turn hooks to `$CODEX_HOME/hooks.json`
- for Claude Code, registers UCU in `~/.claude.json` and adds a `Stop` hook to `~/.claude/settings.json`
- for opencode, updates `~/.config/opencode/opencode.json`
- lets UCU's Chrome extension start its host, if Chrome is set up (see [Safari and Chrome](#safari-and-chrome))

By default, `./ucu install` selects Claude Code if available, otherwise Codex, plus opencode if configured.
Choose one client with `--client codex`, `--client claude` or `--client opencode`. To use this checkout for every
detected client, run `./ucu install --all`. Moving an existing registration keeps its environment and timeouts.
If a selected client has disabled UCU or uses the name `ucu` for another server, installation stops before the
build. Run `./ucu doctor` to find clients that still point to another copy. Restart open sessions to use the new path.

### Codex setup and diagnostics

Run these commands from `ucu/`. Codex setup works without Claude Code.

```bash
./ucu install --client codex
./ucu doctor --client codex
```

The installer uses the Codex CLI to edit a private copy of the UCU server entry. It verifies the entry before
applying it and keeps existing timeout settings. New entries allow 300 seconds per call. `CODEX_HOME` defaults to
`~/.codex`. Other client registrations stay in place.

In Codex, use `/hooks` to review UCU's [MCP tool hooks](https://learn.chatgpt.com/docs/hooks#mcp-tool-hooks).
`Stop`, `SubagentStop` and `Interrupt` call `end_turn` on the current connection with only the session and turn IDs.
UCU checks both IDs and waits for any running action to finish before hiding the cursor and returning browser tabs.
The installer leaves hook trust to you. Missing metadata or untrusted hooks leave the 2-minute idle fallback active.

Run `./ucu doctor` to check all registered clients. It reports a client using a different checkout, missing tools or
hooks, and hooks awaiting review. For Codex, use a CLI version with MCP tool hooks and the app server configuration
API. These commands were tested with Codex CLI 0.172.0.

To make UCU the default for Mac apps, add this instruction to `~/.codex/AGENTS.md` or `~/.claude/CLAUDE.md`.

```markdown
For native Mac apps, use the `ucu` MCP server. Start with `look`, then use `act`. Respect denied apps.
```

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

UCU's own notch app, `ucu-island`, is never one of them, whatever the list says: its prompts are yours to answer.

The first use of each app by a chat, and every refusal, goes to `~/Library/Logs/ucu/approve.log`:

```
2026-10-31 14:02:11 claude-code:my-project allowed Google Chrome
2026-10-31 14:02:40 opencode:website denied Mail
```

## Tools

- `look {app, window?, find?, full?, screenshot?}`: an app's window as numbered text, then only what changed, up to 300
  lines. `find` shows only the lines with a text, under what they are inside of, and `full` the whole tree.
- `act {app, window?, steps, front?, user_requested?}` runs steps in order and stops at the first failure. Use
  [`open-file`](#open-a-local-document) alone to send a document directly to its app.
- For a full-screen window on another Space, use `look` with its title. If UCU can verify the window and the
  Space, it exits full screen there and moves just that window to the private desktop. UCU checks the new
  window before sending input. It leaves the active app and any full-screen Space in view alone. If you take
  the window back, it can return to full screen. If the chat ends first, it returns as a regular window.
- `list_windows {app?}`: the windows of an app, or of every app, and which is the main window. It begins with a line
  about you (see "What an agent is told about you"), and says of each window whether it is on your screen
  (`user-screen`), on an agent's desktop (`private-desktop`) or on no screen (`off-screen`). Windows on a Space you
  aren't looking at, such as an app in full screen, follow the list as `other-space`: the app's own list leaves those
  out.
- `focus_window {app, title, unfullscreen?, activate?, user_requested?, ask?}` can make a private window main.
  Without activation, `unfullscreen: true` uses the same private route as `look`.
  To bring it forward, pair `activate: true` with `user_requested: true` when you explicitly ask to see it, or
  with `ask` describing a step you need to take. The instructions appear on the window.
- `move_to_desktop {app, window?}` moves an inactive app to the agent's desktop. To isolate one window, pass
  a unique part of its title as `window`. UCU leaves its siblings in place. Keep using that title with `look`
  and `act`. Use numbered controls when app-wide shortcuts could affect another window.
- `safari {op, ...}` and `chrome {op, ...}`: work in Safari and Google Chrome in the agent's own tabs.
- `ask_user {title, detail?, kind?, browser?, app?, window?, domain?, touch_id?, remember_key?}`: drops a non-activating
  black pill out of the MacBook notch so you can approve sensitive clicks (like "Continue with Google" or creating an API
  key) without switching apps or stopping the agent's turn. Allow is for this once; with `remember_key` the prompt also
  offers to always allow what the agent asks under that key. With `kind: "passkey"` and `browser`, it signs in with your
  passkey the way `vault` `fill` does: see "Passkey sign-in without the page" below.
- `vault {op, ...}`: encrypted Keychain-backed credential and secret vault whose raw values never enter chat or process
  arguments. `list` returns metadata only; `fill` autofills saved logins autonomously on matching domains, in Safari
  has Safari fill an account it has saved in Passwords at your touch (see "Accounts Safari has saved, without the
  page" below), or drops a compact notch form where you can enter a login and remember it for future times;
  `capture` blindly captures a newly
  created API key from a page element (or intercepts a Copy button's clipboard write without touching your clipboard) or a
  native app and returns only its id and masked preview; `paste` injects a vault id into a browser field, native app field
  (via `--stdin`), or local `.env` file, once you have allowed that destination for it. Known vault secrets are also
  scrubbed from `look` and browser `read` output.

### Open a local document

Use filesystem tools to inspect folders and share a link when the user wants a path. To open a document in a
native app, pass its absolute path as the only step in `act`. Omit `window` and `front`.

```json
{"app": "Blender", "steps": [{"do": "open-file", "text": "/Users/me/Projects/Scene.blend"}]}
```

The app must handle that file type on this Mac. UCU accepts local, regular documents and rejects executables,
aliases and symbolic links. It starts a closed app hidden on a private desktop or sends the document to an app
this chat opened and still controls there. Moving an existing window doesn't grant that access. Use `look`
to check that the document loaded.

If the app was already open, UCU leaves it alone. Use a headless tool or share a file
link. Never retry through a file picker, Go to Folder or a foreground shortcut. Use `act` on the system file
browser with `user_requested: true` only when the user explicitly asks to work in that interface.

### Act on a window

A step is `{do, on, ...}`, where `on` is a number from `look`, or `{do, name, ...}` with the element's name, which needs
no `look` first:

```json
{"app": "Calculator", "steps": [{"do": "click", "on": 15}, {"do": "click", "name": "Equals"}]}
```

`do` is `click`, `double-click`, `right-click`, `triple-click`, `focus`, `toggle`, `check`, `uncheck`, `expand`,
`collapse`, `clear`, `scroll-to`, `type` or `set-value` (with `text`), `select` (with `text`), `scroll` (with `direction`
and `amount`), `press` (with `keys`), `menu` (with `text` such as `File > New Window`) or `wait` (until `text` shows in
the window, for up to `amount` seconds; without `text` it pauses for `amount` seconds). For a click where there is
neither number nor name, pass `xy` with pixels from a `look` screenshot: `click` and its kin, `scroll`, or `drag` with
`to`, the place it ends.

UCU sends scrolls and drags by `xy` to the window in the last reading. Both ends of a drag must fit in that
window. The real pointer stays where it is. Some controls ignore a mouse-down in an inactive window, so check
the result with `look`. If the gesture fails, try a numbered control. UCU never retries in the foreground.

UCU pauses native actions when it detects you working in the same app. If an app unexpectedly takes focus,
UCU also holds off on further background actions in that app while you work during the next 10 seconds.

For an app that requires focus, use `front: true` with `user_requested: true` only if the user explicitly
asks to lend the foreground and pointer. UCU checks the window number before it brings anything forward.

- UCU waits up to 8 seconds for a pause of 4 seconds after a key and 1.5 seconds after pointer activity.
  Holding a mouse button or a shortcut modifier also counts as activity.
- Only one chat can borrow the foreground at a time. UCU checks the focused window between steps.
- UCU uses the real pointer at a place only if a click there would reach the window the step is for. Any other
  window that would take the click stops the step, whatever app it belongs to and at any level, such as a floating
  panel, the menu bar or the Dock. If UCU can't tell which window is on top there, it doesn't make the step.
- If you resume typing, moving the pointer, clicking or scrolling, UCU gives up the foreground and stops
  before the next step. An event already sent can still take effect. If you switch apps, UCU leaves you there.
- UCU returns control before a `wait` and at the end of the call. If the server stops responding, the window
  helper returns control after 20 seconds without a check.

A model's round trip costs far more than the action it asks for, so these are made to save them. A named element is
looked up in the window as it is now, waited for briefly if a step before brings it, and found again if the window
changed under it. A name that fits several elements fails with their numbers. `menu` works on an app in the background,
even a hidden one, and a wrong path answers with what that menu holds. An `act` on a window the model hasn't read
returns the window, not a diff. A text that only repeats the element it is in, as a link's does, is left out.

A number means the element the model saw under it. If the window was rebuilt since, UCU finds that element in the window
as it is now and tries the step once more. A step that still fails says which element and why, in terms of these tools
and not the engine's. When steps before it ran, or its number is out of date, the window as it is now comes with the
error, so the model goes on without a `look`. `double-click`, `triple-click` and `right-click` go to where an element is
when it takes no such action of its own, still in the background. A step that closes its window answers that it
closed. A window named by its title is found once per call, so a step that changes the title, as a page that loads
does, doesn't lose it.

A screenshot is the window without its shadow, as a JPEG of one pixel per point. A window larger than models read as it
is (1568 pixels on the long side, 1.15 megapixels) gets fewer. So a client doesn't shrink the picture, and `xy` is the
place the model sees.

When an app rejects an input it plays the macOS alert sound, which a person hears but an agent can't. UCU watches the
system sound server's log and adds a note to the result. It needs no permission and hears no audio. New windows work the
same way, and system dialogs such as password prompts too:

```
[ucu: Safari opened a dialog titled "Sign in". Its text: "Enter your password". Buttons: "Cancel", "OK". To act on it, pass its title as `window`.]
```

A dialog that macOS itself puts up, such as a password or permission prompt, belongs to a system process, and UCU
presses nothing in one: what it asks is yours to decide. The agent is told what it says, and asks you at the notch
with `ask_user` and `kind: "dialog"`. The notch then shows "macOS asks: Needs your answer" until you have answered or
closed the dialog itself, and the agent's call returns at that moment. If the dialog is still up when the call's time
runs out, the notice goes and the agent is told later when the dialog does. A dialog that came up on the agent's
private desktop can't be answered by anyone, and the agent is told to say so in its reply instead of asking.

The server sends the usage rules in its MCP `instructions`, so clients get them without their own config.

### Staying out of your way

When an agent uses a closed app, UCU makes the agent's private desktop, a screen you never see, and opens the app
hidden. Its windows go to that desktop, and its Dock icon shows it is running. Most apps show nothing on your screens
meanwhile. Some show a window in spite of being opened hidden, where they last had one: on the private desktop if an
agent used the app there last, and otherwise on your screen for a moment. A hidden app shows itself wherever its
windows are as soon as it comes forward, so UCU's apps live where showing shows you nothing, and a new window such an
app opens joins it there at once. Agents read it, take screenshots and act on it as usual, clicks by position too.
If UCU can't create a private desktop, it stops before launching or reopening the app. If placement fails after
launch, UCU keeps the app hidden. A denied app stays closed.

UCU runs shortcuts such as Command-N through the app's menu, even on a hidden app. Opening a document with
`open-file` uses macOS to send it directly to the app, without borrowing your keyboard, pointer or clipboard.
If the window helper is missing or outdated, `look` can still read an existing window. Update UCU and restart
the session before using `act` or `move_to_desktop`.

Some apps bring themselves forward. UCU watches native actions and the following 10 seconds. It continues
to guard private apps between turns while the chat keeps them open. A click on the app's Dock icon or its
preview at the notch brings it to you. A click elsewhere or a modifier key alone doesn't release a private app.

If an agent's action brings an app forward, UCU asks macOS to restore focus. When your previous window briefly
disappears, UCU checks again before looking for another visible window on your desktop. It stops if you choose
a window yourself. If no suitable window is visible, UCU can hide a private app. macOS may decline a focus
request. UCU pauses further input to an app that just interrupted you while you work.

Safari and Chrome are yours while an agent works in them, because it works in tabs or a window of its own. When no step of the
agent's is bringing the browser forward, you are the one coming to it, so UCU leaves you there however you came: by a
link you clicked a few seconds ago, the Dock, a launcher or a script.

While you are in an app a chat drives, one of the agent's windows out of sight can get the keyboard, such as its Chrome
window when it is made or shown. Your window gets it back at once, so your typing lands where you can see it.

When you ask to see the agent's work, the agent sets `user_requested: true` on `focus_window` with `activate: true`
or on the browser's `show` step. Both wait for a pause in your typing and pointer activity. If UCU can't
confirm a pause, it leaves your window in front.

When the agent needs you to do something in a window, such as to sign in or type a password, it brings the window to
you with `focus_window` and both `activate: true` and `ask`, or the browser tools' `show` with `text`. The window
then carries a label in the chat's color, "Waiting for you: Sign in", with a Done button:

- The label shows while you are in that window, also after the agent's turn has ended to wait for you. With a sheet
  or a dialog of the app's over the window, such as a prompt to answer, it sits above the window instead of on it.
- Done tells the agent you are finished. The call that asked waits for it, for 120 seconds unless the agent passes
  another `timeout_seconds` (up to 600, and 0 to not wait), so the agent's turn stays open and it goes on the moment
  you click. If the wait runs out, the label stays, and the agent asks again in the same words to keep waiting:
  nothing comes forward a second time. UCU can't start a turn that has ended. If the agent has stopped, it hears your
  Done with its next step, so say so in the chat too.
- With your Done the agent is told what changed in the window while you were at it. UCU reads the window as the label
  goes up and again when you click. For an app that is the lines of its window that are new or gone. For a page it
  is the address and title if they changed, and the text, fields, buttons and links that are new or gone. A page
  that went to another address is told by address and title alone. A field for a password, a one-time code or a
  card is named, with "(filled)" once it holds something, and what you typed in it is never read. Your keys and
  clicks are not recorded: the agent learns the result, not how you got there.
- The label goes when you click Done, when the agent goes on working in that app, when the window closes, or when the
  chat ends.
- While the label is there, a step of the agent's in that app waits while you type, click or scroll in it, and is
  refused if you don't pause within 8 seconds.

Reading or watching without touching the keyboard or pointer counts as idle.

Every time an app comes forward during agent work, `~/Library/Logs/ucu/focus.log` says what UCU did, naming the apps but
no window titles, and `ucu doctor` sums up the last day.

### What an agent is told about you

So that an agent can choose when and where to work, UCU tells it where you are:

- `list_windows` begins with a line such as `User: in Mail, window "Inbox", typing. Spaces: 2 desktops, full screen:
  Safari; showing a desktop.` It names the app and the window you are in, says whether you are typing, active, or how
  long you have been idle, and describes your Spaces: how many desktops, which apps are in full screen, and which you
  are looking at.
- When you move to another app, or into or out of full screen, the agent's next result ends with a note such as
  `[ucu: The user is in Safari in full screen, idle 12 s.]` That note names the app only.

It is a picture of this moment: UCU keeps no history of what you did. A window's title is left out for an app on the
deny list, and what is in your windows is never read for this. These lines are part of the tool results, so they go to
whichever model drives UCU. Spaces come from the window server through calls macOS doesn't document. Where those are
missing, nothing is said of Spaces. The title of a window on another Space needs Screen Recording permission.

### The private desktop

Each chat that needs one gets a virtual display, called UCU Agent Desktop, 1920 by 1200. macOS treats its windows as on
screen, so they keep rendering and take clicks, but nobody sees them. It touches your screens at one corner at most, so
your pointer won't wander onto it, and it appears in System Settings > Displays while it exists.

UCU creates it on first use and removes it 2 minutes after a turn ends, or when the chat closes. macOS moves the
other chats' desktops when one goes, with their windows, and each chat follows its own. A chat whose apps UCU
opened are still running keeps it between turns instead, with the guard that puts your app back, so none of them can
come forward over you while the agent is away. When that chat closes, UCU quits the apps it opened and you never took
over; one asking about unsaved changes stays open, hidden, until you look at it. If you click such an app in the Dock,
its windows come back to your screen, where you can watch the agent work in it, and the app is yours from then on. UCU
goes by the icon you clicked and not by how long ago you clicked: a busy app comes forward more than a second after the
click, and an agent's step in between changes nothing. The agent is told the app is on your screen and to leave it
there. The same click brings the windows back when the app is in front already with its windows out of your sight,
where nothing comes forward for it, and so does a click on the agent's preview of the app at the notch.
If a crash leaves an agent's browser window on a disappearing desktop, UCU sends that window to the Dock.

Your windows come first. An app you had open that an agent moves to its desktop is back where it was when the chat's
turn ends, as it is when you click it in the Dock. macOS moves windows about when a display comes or goes, so a window
of yours can land on an agent's desktop without anyone putting it there: UCU sends it back to your screen when it makes
the desktop, when the displays change, and before the desktop goes, and never sends a window to the Dock that isn't the
agent's own. A window that an earlier version left in the Dock with its place on a desktop that is gone gets a place on
your screen again, so it comes out of the Dock where you can see it.

### Safari and Chrome

Agents use the `safari` and `chrome` tools, and UCU tells them to if they name the browser while you are in it. Several
agents can work at once, and you keep browsing:

- `list` shows every window and tab, yours too, and which are the agent's.
- `open` loads a page in a new tab of the agent's own.
- `navigate`, `read`, `click`, `type`, `wait` and `eval` work in the agent's tabs, in the background. `type` puts text
  in through the browser's own text insertion, so the page gets input events the browser vouches for.
  An `eval` script is the body of a function and may `await`. A tab that lands on a page with a password field says so,
  and so does a `wait` that came to nothing there, so that the agent shows the tab to the user before asking them to
  sign in.
- `steps` runs several of these in one call, such as open, type, click, wait and read, and stops at the first that
  fails. `read` with `what: "interactive"` lists a page's links and controls as one short line each.
- `upload` gives a page local files without its file picker, which would need the browser in front: they go into a file
  input as if chosen there, or are dropped on a drop zone. Agents confirm with you first.
- `shot` takes a screenshot.
- `close` closes one of the agent's tabs, or all of them. They also close when the chat ends.
- Changing one of your tabs needs `allow_user_tab`, and the tab you are viewing also needs `allow_current_tab`. Agents are
  told to use those only if you asked.

**In Safari the agent's tabs are in your own window**, at its end and behind the tab you are on. Nothing marks them:
they look like any tab. Safari has no hidden window of an agent's to stumble over: its Dock icon and the links you click
in other apps do what they always do, and to see what the agent is doing, or to sign in for it, you click its tab.
`show` brings that tab to the front when you ask. If you have no Safari window, the agent's first page opens one, behind
what you are using.

Safari has no ids for tabs, and you open, close and move tabs around the agent's. So each of its tabs carries a mark in
its page's storage, which you don't see, and UCU finds the tab by it before every step. A page that goes to another
site loses the mark, since Safari keeps such storage per site. UCU then takes the tab in the same place only if every
other tab of the window is as it was and the page came there from the agent's page; without that proof the step fails,
and the agent has to say which tab is its own, or open the page again. A step never runs in a tab that may be yours.

A screenshot needs a tab that its window shows. While the agent's tab is behind yours, `shot` loads the same address
in a window on the private desktop, takes the picture and closes that window again, so the picture is of a fresh copy:
what the agent typed or opened in the page isn't in it. Safari's new window shows for an instant where yours are when
it is made.

Safari gives a page that isn't in sight, in a tab behind another or a window behind others, no animation frames and one
timer tick a second, so an app that draws in them, such as Google's admin console, stands still. Some pages also act
only on input the browser vouches for, which a click made by script isn't. For those the agent takes its tab `away`:
the page loads in a window on the private desktop, where it is in sight and runs at full speed, and where `click` with
`real` presses an element as you would: UCU finds where it is on that screen and clicks there. When a step waits in
vain on a page that is paused, UCU tells the agent so, since from the page it only looks slow. When the turn ends the
page is a tab in your window again. While it
is away Safari has a window you don't see, so a link you click in another app can open there: UCU moves such a tab to
your window at the agent's next step.

A tab you may be looking at is never closed under you. When the agent takes away the tab your window shows, in a
window with tabs of yours or after it showed you that tab, the tab stays open, and the agent goes on in a copy of its
page. When the agent's page comes back, at `show` or when the turn ends, it comes into the tab that stayed open for you
if that is still at its address. It comes into a new tab if you went on in yours, or if you are looking at yours and the
agent's page has moved on, so that nothing changes under your eyes unless the agent shows it to you.

**A page's dialogs don't stop the agent.** An agent's tab is behind yours, where a page's alert, confirm or prompt
opens out of everyone's sight and holds the page until someone goes to that tab. Safari's "Are you sure you want to
leave this page?" comes up over the window when the agent goes on to another page. In its own tab the agent gets
neither. An alert returns at once. A confirm or a prompt is cancelled, unless the agent said for that step to accept
it, with `dialogs: "accept"`. The agent is told what the page asked and what it got, as the page's text and not as an
instruction. The page's warning about leaving is switched off, so the agent can go to another page or close the tab.
An "accept" holds for its step alone. Wherever you can see the page, its dialogs are yours as ever: in the tab your
window shows, in a page the agent showed you, and in every tab that stays with you once the agent's turn ends. This
covers what a page raises once the agent has taken a step in it, in Safari and Chrome.

A dialog that a page raises as it loads still comes up, and so does a prompt of the browser itself, such as one for
the camera. Over a window the agent has on its private desktop, its step ends within about two seconds with what the
dialog says and its buttons, where it used to wait 45 seconds and learn nothing. The agent then presses the button it
names, with `dialog`, after asking you at the notch where the answer is yours to give. In Safari the same holds for a
dialog in a tab in front of you, such as the agent's page while it waits for your Done: the wait ends as the dialog
comes up, the agent is told what it says, and `dialog` presses its button by accessibility, without taking your
screen or pointer. ucu presses there only once Safari's list of tabs shows that the window shows the agent's tab with
every other tab where the agent's last step left them, as no script of a page answers while it holds a dialog. In a
tab behind yours nothing reaches such a dialog, so there the agent still has to ask you to go to that tab.

**A tab or window a page opens is told to the agent.** A link with a target, or a page's `window.open`, puts the page
the agent asked for in a tab beside its own or in a new window, and the step that caused it returns as if nothing had
happened. A step in a page now says what opened while it ran, with each tab's title and address, and the next step
reports a tab that came a moment after the one before returned. In the agent's own Chrome window the new tab is its
page's, and the agent goes on in it by its `tab_index`. Where you have tabs too, in Safari or in a Chrome window that
is on your screen, the note says a tab opened and that it may be yours, and the agent opens the address in a tab of
its own instead of working in that one. A tab that lands beside a Safari page on the agent's desktop still goes to
your window, as before, and the agent is told so. A new window is reported by the step it opened during. Among your
tabs, and for every new window, only a step that acts in the page counts as a cause: a click, typing, a script or an
upload. What opens while the agent reads or waits is taken for yours, and it hears nothing of it. One new window that
comes during such a step in the agent's own page is that page's popup, such as a "Sign in with Google" window, and the
agent works in it by its `window_id`, without being told it may change your tabs: a sign-in popup hands its result
back only to the page that opened it, so a copy of its address in another tab would sign nothing in. Two or more at
once can't be told from yours, and stay yours.

**Coming to Safari always gets you a window.** While a page is away, Safari has a window you can't see, so it opens
none when you click its Dock icon or switch to it. With no window of your own on screen that would get you nothing.
UCU answers the click at once, also in the middle of a long step of the agent's:

- With a window of yours on screen, that window comes forward as always, and nothing of the agent's moves.
- With a window of yours in the Dock or in another Space, that window comes back to you.
- With no window of yours at all, the agent's window comes to your screen, in front, with its page as it is. It is
  yours from then on: the agent keeps working in its tab there, and the tabs you open beside it are left alone.

A click on the agent's preview at the notch asks for its page itself. With a window of yours on screen the page opens
in a tab of that window, in front, and the agent moves into that tab at its next step, where the page loads again. With
none, the agent's window comes as above. A page that is in a tab of your window already comes to the front there.

You can put your own Safari window in the Dock while a page is away. It stays there, and the keyboard goes to the app
whose window you see, not to the agent's page.

**In Chrome each chat works in a window of its own**, on the private desktop whenever the agent works in it, where pages
behave as on a screen and `look` and `act` reach it by its title, which is how an agent handles Chrome's own controls.
It is hidden when the turn ends, stays for the next page when its tabs close, and closes when the chat ends. When you
click Chrome's Dock icon, or switch to Chrome, with no window of your own on screen, a window of yours in the Dock comes
back. If you have none, the chat's window comes to your screen, in front, as `show` does, and you use it there while
the agent keeps working in it. A click on the agent's preview at the notch brings that window too.

- `show` brings that window to your screen, in front, when you ask to see it or have to do something in it, such as
  sign in. It is a normal window that you use, and the agent keeps working in the same one, so there is one page and no
  copy. `hide` takes the window back out of sight; until then it stays with you, also after the chat ends.
- While you have that window, you can open tabs in it. The agent finds its own tab again before each step, is told
  which tabs are there and which one you are on, closes only its own tab there, and takes no screenshot that would
  switch the tab you are on.

Chrome comes forward for an instant when it makes the agent's window, once a chat, and UCU puts your app back at once.
Tabs open blank and go to their page through the page itself, which keeps Chrome behind, when Chrome allows JavaScript
from Apple Events. A page that runs none, such as one of Chrome's own, brings Chrome forward for an instant as well. An
extension's popup closes once Chrome loses focus, so agents open its page in their tab instead, at
`chrome-extension://<id>/<page>`.

With UCU's own extension, Chrome doesn't come forward for either. AppleScript, which UCU drives Chrome with, can't make
a window or set a tab's address without that, and an extension can: it makes the agent's window unfocused, already on
the private desktop, in your own Chrome and profile, so the agent has your logins as before. Set it up once:

1. Run `./ucu install`, which lets Chrome start the extension's host, `scripts/ucu-chrome-host.py`.
2. In Chrome, open `chrome://extensions`, turn on **Developer mode**, click **Load unpacked** and choose this folder's
   `chrome-extension`.

The extension asks only for native messaging: it can't read your pages or history. It takes two requests from UCU, to
make a window and to load an address in a tab; reading, clicking, typing and screenshots stay as they are. It connects
when Chrome starts, or when you load it, so load it after `./ucu install`, or press its **Reload** afterwards. Whenever
it doesn't answer, UCU does those two steps through AppleScript as before, with nothing to configure. To be rid of
it, remove it at `chrome://extensions`.

Safari needs **Safari > Settings > Advanced > Show features for web developers**, then **Develop > Allow JavaScript from
Apple Events**. Chrome needs **View > Developer > Allow JavaScript from Apple Events** for everything that runs in a page.
Both need permission for the app running your agent to control the browser, which macOS asks for the first time, and
`shot` needs Screen Recording for that app. Clicks and typing are synthetic, so some logins ignore them.

A native Open dialog, such as Chrome's Load unpacked, opens in the background and its sidebar works, but choosing a file
in it needs the keyboard, so agents ask you to pick it. An unpacked extension loaded once can be reloaded in the background
from the Reload button on `chrome://extensions`.

### Notch Island & encrypted vault

Sensitive actions don't need to interrupt your window or put passwords and API keys into chat:

- **Active-agent cursor pile & hover preview:** whenever agents are driving the Mac, their exact colored UCU cursors
  pile tightly onto the left side of the notch (right side untouched). The pile stays still while agents work, and a
  cursor stirs once in a while: a slow tilt or a small step, a few times a minute at most. Hover any cursor in the pile to peek at a compact
  live mini-preview of what that agent is currently seeing, where its cursor is, and what it's doing; click the preview
  to bring what the agent has of that app to you, or move away to collapse back into the notch. The picture is of the
  agent's own window. For a browser that is the window its page is in on the agent's desktop. A Safari page in a tab
  behind yours is in no window that shows it, so the preview gives the page's name and "In a tab of your Safari
  window" in place of a picture, and never your own tab as the agent's.
- **Passkey sign-in without the page:** when a page offers a passkey, `vault` `fill` moves the agent's Safari tab to
  its private desktop and presses the page's passkey button there, as a user would, so the Touch ID sheet opens where
  you don't see it. The notch then shows the Touch ID icon and the site, such as `"Sign in to example.com"`, and you
  touch the sensor. macOS reads a finger only for the app in front, and tells no other app that a finger is on the
  sensor. So ucu makes Safari the app in front, with nothing on your screen moving, whenever your hands have been
  still for a moment (0.8 s after a key, 0.5 s after the mouse), and gives your app back when you type, click or move
  the pointer, and when the sheet has your touch. Reaching for the sensor is pause enough. While your hands are busy
  the notch says `"Pause, then touch"`, and before the sheet is open it waits for your first pause to open it. The
  Touch ID mark shows what the sheet is doing: it is dim while it waits for you, sends out a ring while your finger
  is read, turns an arc while the sheet signs in, and becomes a check before the island closes. A key
  you press while Safari has the front goes to the sheet, which ignores it, and is lost to your app: ucu can't pass it
  on without a permission to read the keyboard. Each time Safari got the front in a pause that wasn't one, ended
  by a key, the mouse or another app of yours coming forward, ucu waits for a pause twice as long, up to 4 seconds. If
  nobody touches for 90 seconds the agent is told, and the sheet goes with its tab. In Chrome, where this isn't
  measured, the agent's window comes to you and you touch there. A system Touch ID or password dialog (`coreautha`,
  `AuthenticationServicesAgent`, `SecurityAgent`) that opens during agent work lights the notch too, with
  `"Please touch the key"`.
- **Accounts Safari has saved, without the page:** when ucu's own vault has no login for a site, `vault` `fill` in
  Safari uses the accounts Safari has saved in Passwords. The agent's tab goes to its private desktop, ucu presses
  the login field there as a user would, and reads the list Safari puts up under it: each account's name and the
  site it was saved for. One account saved for the page's own address is filled without asking which. Of several,
  the notch asks you `"Which account?"` with one row for each, and your click on a row is the answer. Safari's list
  is taken down while you read, so your app has the front back, and opened again for the account you chose. The
  notch app keeps the account that signed in as that site's (in `auth-prefs.json`, beside the vault), and the next
  sign-in there in Safari takes it without asking, before a login in ucu's own vault, the page's passkey button and
  a provider you allowed everywhere. Where Safari's list can't be read, in a tab of yours for one, and in Chrome,
  the site signs in as it did before. Only your own choice at the notch replaces another way the site signs in,
  such as a remembered "Continue with Google". An account the agent names with `account` is filled without a
  question and replaces nothing the site has. An account saved for another site is never kept, so you are asked
  about it each time. When you close the
  question, nothing is filled and the agent is told so. When nobody answers in 90 seconds, when Safari lists more
  than six accounts, or when the notch app is from before it could ask, the agent gets the names as `accounts`
  and calls `fill` again with `account`. A name the page already holds, in
  its field or kept from the page before, chooses the account too. Safari then asks for Touch ID in a sheet of that
  hidden window, the notch says `"Sign in to example.com"`, and you touch the sensor, as for a passkey. Safari fills
  the form itself. ucu never gets the password. It reads whether the password field carries Safari's own mark of
  having filled it, checks that the user name is the one whose row it pressed, and only then sends the form. Safari
  types a password a character at a time, and a key of yours can land in the field too, so a password without that
  mark is taken out again and nothing is sent. For a while after a touch, Safari fills that same account again
  without asking for another: on a page that asks for the name first it filled the name at a touch and the password
  on the next step with none, and it filled the account once more half a minute after a touch with none. A
  different account got the sheet again half a minute after a touch. The result says `touched: false` for a fill
  Safari asked no touch for, and the notch names the account that was filled either way.

  Safari lists its accounts only while it is the app in front, so ucu waits for a pause of yours, a longer one than
  for a touch (1.5 s after a key, 0.8 s after the mouse). If you were at work in the last 5 seconds, the notch says
  `"Pause to sign in"` first, and no pause counts until it has said so for 1.2 s. That banner stays up and
  changes to the sheet's `"Sign in to …"` once the touch is asked for. While Safari has the front your
  app's window looks inactive, and a key you press then goes to Safari and is lost to your app: your next key or
  move gives your app the front back. Under an empty field Safari lists what it
  suggests, with a row that shows the rest of the site's accounts, which ucu presses to read them all. The row that
  opens every password you have looks the same and is never pressed: ucu tells the two apart by Safari's own words
  for them, read from its localization tables in every language. Return in the page while the list is up sends the
  form as it stands, with no password, so the page holds Return until the sign-in is over. If Return reaches Safari
  while the sheet is up, the sheet asks for your Mac's password instead of your touch. ucu cancels such a sheet,
  and one that names another account, and presses the row again. A sheet nobody touches is cancelled when its time
  is up. Where Safari lists no
  account, for a site it has nothing saved for or a password page that shows it no user name, `fill` asks at the
  notch as before. This is built for Safari only, and measured on Safari 27.2.

  A sign-in form in a frame of another site, as on a page that embeds its identity provider's form, has no field
  the page's script can reach. ucu finds the field in Safari's own accessibility tree instead and presses it the
  same way. It types nothing into such a form and reads nothing from it. Where the page takes a passkey too,
  Safari says under each name `"Passkey for this website"` or `"Password for this website"`, which ucu reads in
  every language, and the one account Safari suggests under those words is filled without asking which. An account
  saved for the site the frame's host is part of (`example.com` for a frame from `id.example.com`) counts as this
  site's. Whether the sign-in went through is read from the page: `signed_in: true` when it left its form, which
  is how a passkey ends, or `filled` with `submitted: false` when the fields hold something new. ucu doesn't send a
  form in a frame, and the page's hold on Return doesn't reach into one, so the agent presses the form's own
  button next. A page that still shows its form after 10 seconds is reported as such, and nothing is pressed a
  second time. A passkey in a frame was measured once with a real touch. On a local page that frames a form
  from another host, Safari filled the name and the password into the frame at a real touch, once for the
  account picked at the notch and once for one the agent named, which the site then kept. Both runs reported
  only the name as filled: an empty password field gives its placeholder as its value, which read as filled
  already. With that reading corrected, a third touch reported the name and the password as filled.
- **Quick notch approvals:** for actions such as clicking `"Continue with Google"` or pasting a secret to a new target,
  the notch expands quietly without stealing focus (`Allow` / `View` / `Deny`, or `⌃⌥↵` / `⌃⌥⎋`). **Allow** is for
  this once. To stop being asked, open the prompt's options (`⌄`) and switch **Allow once** to **Always**: for a
  sign-in that is on every site, for a secret it is that secret at that destination.
- **Remembered logins & blind API keys:** logins and captured secrets live in an AES-256-GCM encrypted vault
  (`~/Library/Application Support/ucu/vault.enc`) whose master key is kept in macOS Keychain. Saved logins fill
  autonomously on their matching domain (strictly refusing mismatched domains) with a brief notch toast; missing logins
  can be typed right in the notch with **Remember for future times** checked. Manage entries from the terminal too:

```bash
./ucu vault list
./ucu vault add github --kind login --domain github.com --username you@example.com
./ucu vault remove github
./ucu island demo passkey   # preview passkey, approve, login, or toast live
~/.local/bin/ucu-island self-test   # checks how the island answers a run of agent steps, with nothing on screen
```

#### What the vault protects, and what it doesn't

While an agent works through UCU's tools, the vault holds to these:

- The tools return an id and a masked preview. The server types the secret into the page, the app or the file, and
  removes it from what `look` and the browser tools return, wherever it appears as it is.
- A saved login is typed unasked only on the site, or in the app, it was saved for, and never on another site. One
  that was saved for neither is asked about every time.
- A secret that isn't a login goes unasked to the one site or app it is bound to: where a key was captured, or the
  place named on the form you typed it into. An agent can't add another. Every other destination is asked about at the
  notch, a `.env` file included. That prompt is made from the vault itself: its second line begins with the secret's
  name and ends with where it goes. Where the two don't fit, a long name is cut at its end and a long path at its
  start, so that the folder and file name stay. A destination is remembered for one secret, and only when you answer
  **Always**. It goes with that secret: another one saved under the same id is asked about anew.
- A browser named as an app isn't a place, because it shows any site: in Safari and Chrome the vault goes by the page.
  It turns down other browsers that UCU knows by name.
- A new password for the same login takes the place of the old one. Nothing else does: a second account on the site, a
  key an agent captures and a code for one use each get an id of their own, which the tool returns.
- The title of an `ask_user` prompt is the agent's wording, and a key the agent passes with it is kept apart from
  what the vault and sign-in remember, so such a prompt never stands for one of those. Among approval prompts,
  **Always** for a sign-in is offered only by one whose title is that sign-in, such as `"Continue with Google"`. The
  login form remembers a site's way to sign in too: one pick there, such as Google or a passkey, is used on that site
  without asking from then on, unless you clear the form's **Remember** box first.
- A prompt says what it asks. A provider's logo takes the place of the title only where the title is a sign-in with
  that provider and nothing else, and a prompt that deletes a secret names it.
- An agent can't answer its own prompt through UCU's tools. None reads or acts in `ucu-island`, presses the keys
  that answer a prompt, or uses the real pointer while a prompt is waiting for you.
- The vault, what UCU remembers and the daemon's socket are files of yours alone (mode `600`), and the daemon serves
  only your user.
- A vault file that can't be read is left as it is. `ucu-island` makes no new key for it and saves nothing over it,
  and a call that reads or changes the vault says so. `vault.enc.bak` is the vault as it was before a secret was last
  removed or replaced, so a secret you remove stays in that file until the next one is.

It doesn't protect a secret from an agent that sets out to get it:

- Through UCU's tools, a secret is as safe as the place it was typed into. A `.env` file holds it as plain text, and
  a page can read its own fields: a script that returns a filled field in another form, such as reversed, gets it
  past the removal.
- With a shell, an agent is a program that runs as you. Such a program can read the vault's key with
  `/usr/bin/security`, as `ucu-island` does, and open `vault.enc` with it.
- Such a program can also ask the daemon the way UCU's server does. The daemon knows which user is asking, not which
  program, so it gives any of them what it gives without asking: a saved login for the site that is named, a secret
  at a site or app it is bound to, and a secret at a destination you answered **Always** for. It can save or replace
  a secret and set a site's way to sign in as well, which nothing asks you about.

`approvals.json` holds the prompts of agents and the sign-ins you answered **Always** for, and `auth-prefs.json` holds
each site's way to sign in. Both are beside the vault. To make UCU forget them, quit the daemon with
`pkill -x ucu-island` and delete the files: the next call starts the daemon again. A destination remembered for a
secret is inside it, shows as `allowed_destinations` in `./ucu vault list`, and goes when you remove the secret.

Before `ucu-island 4`, **Always** was on in every prompt unless you turned it off. What was remembered that way isn't
followed any more, so UCU asks you about it once more. An agent could also add places to a key it captured, so a key
from then is asked about once at each place. Saved secrets stay, and so do the sites and apps your logins are for.

### Several agents

Each chat has its own engine, so chats on different apps work at the same time. Each also keeps a small file in
`~/Library/Application Support/ucu/sessions/`, and when an agent gets an app another agent used in the last 3 minutes, it
gets a note saying who. Two agents on the same window still undo each other's work, so the note asks it to wait or ask you.
Each chat's browser window is its own, on its own desktop, and a chat that ends leaves the others' windows alone.

Hover over a Codex cursor to see the chat title above the current action. UCU looks up the thread ID in the
last 512 KiB of `$CODEX_HOME/session_index.jsonl` without opening transcripts. Only the active preview receives
the title. When the title is unavailable, the short thread code and project folder still distinguish chats.
Set `UCU_AGENT` in the server environment to show your own label and skip the title lookup.

### Local statistics

Run `./ucu stats` for today's call counts, success rates, mean elapsed milliseconds and retries per tool.
Use `./ucu stats --client codex` to see just Codex calls. The other filters are `claude` and `opencode`.
Success means the tool returned without an MCP error. Retries count automatic attempts to find a changed element
again or click it by position. Timing includes waits for the user. When the focus log is available, the report
also summarizes the last 24 hours across all clients. It reports how often and for how long UCU borrowed the
foreground, requests to show a window, and other apps coming forward. Restore requests count attempts, since
macOS can refuse to switch back.

`~/Library/Logs/ucu/stats.json` holds one local day's totals. The first call on a new day replaces them.
The counters omit app names, arguments, results, chat titles and IDs. Concurrent calls share a lock. UCU skips
a sample if the lock stays busy for 150 ms.

### Cursors

Each chat has a cursor with a soft shadow, in a color no other chat is using. A chat in the same folder gets the same
color when it is free. The cursor takes a curved path to each action, leans into the move, stays just above the window it
is working on, and fades out when the turn ends. It takes no clicks and never moves your pointer. An agent working on a
hidden app or on the private desktop shows no cursor, because nobody could see it. In Safari and Chrome a click or
typing in a page shows the cursor where it lands while that page is in sight, such as the agent's tab when you are
looking at it. In a tab behind another there is nothing to point at. The cursor belongs to the tab it was shown on: it
goes as soon as you switch to another tab of that window, and is back when you return to the agent's.

## Other MCP clients

Any client that speaks MCP over stdio can run the server directly, once `./ucu install` has built the engine:

```json
{
  "command": "python3",
  "args": ["-I", "/path/to/universal-computer-use/ucu/scripts/ucu-proxy.py"]
}
```

Without a turn hook, UCU treats 2 minutes without a tool call as the end of the turn.

## Update

UCU keeps itself up to date. As a chat starts, its server looks for new commits on the branch this clone follows, at most
every 10 minutes and in the background. It fast-forwards the clone and rebuilds the engine, `ucu-window` or
`ucu-island` when their code changed, and the next chat runs the new version. It leaves a clone with local changes or
commits of its own alone, and undoes an update whose engine doesn't build. What it did is in
`~/Library/Logs/ucu/update.log`.

Once it has built a new `ucu-island`, UCU quits the one that is running, and the next call starts the new one. While
the notch asks you something it waits for your answer, for up to a minute. It leaves the old one running if you are
still not done, if it got a secret in the last hour which you chose not to save, or if it doesn't say what it holds.
That one keeps its old build until every chat that uses UCU has ended and it has been idle for five minutes, or until
you quit it with `pkill -x ucu-island`. Where that build is from before `ucu-island 4`, which asks about every new
place for a secret, new chats do nothing with the vault until then.

Run `./ucu update` to update now. With `./ucu update --client codex`, UCU first checks that Codex uses this
checkout. All clients that use the checkout share the update.

To turn off automatic updates, run the following command.

```bash
touch ~/Library/Application\ Support/ucu/no-auto-update
```

## Uninstall

```bash
./ucu uninstall
```

This removes UCU from registered clients and removes the shared engine, helpers and Chrome extension host.
Your policy, encrypted vault, logs and backups stay in `~/Library/Application Support/ucu/` and `~/Library/Logs/ucu/`.

Use `./ucu uninstall --client codex` to remove only the Codex registration and UCU hooks. This keeps the shared
components. After removing clients individually, `./ucu uninstall --all` also removes the shared components.

## How it works

| Path | What it does |
| --- | --- |
| `ucu` | The `install`, `uninstall`, `update`, `doctor`, `stats`, `permissions`, `deny`, `allow`, `denied`, `vault` and `island` commands. |
| `scripts/ucu-proxy.py` | The MCP server. It runs the engine, keeps the deny list, renders windows as short text, scrubs secrets and adds notes. |
| `native/ucu-window.swift` | `ucu-window list/focus` and `ucu-window watch`, which opens apps hidden, reports new windows and auth prompts, holds the private desktop and draws each chat's cursor. |
| `native/ucu-island.swift` | Shared per-user daemon (`~/.local/bin/ucu-island`) over `island.sock` that renders the MacBook Notch Dynamic Island and owns the Keychain-backed AES-GCM secret vault. |
| `native/browser.js` | The browser side of the `safari` and `chrome` tools, run with `osascript`. |
| `chrome-extension/` | UCU's Chrome extension, which makes the agent's window and loads addresses with Chrome staying behind. |
| `scripts/ucu-chrome-host.py` | The extension's native messaging host. It relays between the extension and each chat's server over `~/Library/Application Support/ucu/chrome.sock`. |
| `..` | agent-desktop, the engine. See `../FORK.md`. |

## Tests

```bash
python3 -m unittest discover -s tests
```

These run the real server and installer against a fake engine in a temporary `HOME`, with fake `claude`, `swiftc` and
`cargo`. `tests/test_island_daemon.py` runs the real `ucu-island`: it builds `native/ucu-island.swift` with
`swiftc -D UCU_TESTING`, which makes a daemon that draws nothing, never becomes an app and takes your answers at the
notch from a file, and gives it a vault, a key and a socket of its own. Without `swiftc` those tests are skipped.

## Credits

Built on [agent-desktop](https://github.com/vercel-labs/agent-desktop) from Vercel Labs (Apache-2.0). Claude is a trademark
of Anthropic, named here only to say what this project works with.

## License

[Apache-2.0](LICENSE). Copyright 2026 Humberto Prado.
