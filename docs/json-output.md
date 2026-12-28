# JSON output contract

Every command returns structured JSON:

```json
{
  "version": "2.7",
  "ok": true,
  "command": "click",
  "data": {
    "action": "click",
    "disposition": { "delivery": "delivered_unverified", "retry": "unsafe" }
  }
}
```

Errors include machine-readable codes and recovery hints:

```json
{
  "version": "2.7",
  "ok": false,
  "command": "click",
  "error": {
    "code": "STALE_REF",
    "message": "@s8f3k2p9:e7 not found in current RefMap",
    "suggestion": "Re-run a snapshot to obtain fresh refs, then retry with the new ref (CLI: snapshot [--skeleton]; FFI: ad_snapshot then pass the printed qualified ref to ad_execute_by_ref)",
    "recovery": {
      "strategy": "refresh_snapshot_then_retry_original",
      "retryable": true,
      "requires_fresh_snapshot": true
    },
    "disposition": {
      "delivery": "not_delivered",
      "retry": "safe"
    }
  }
}
```

`error.code`, `error.message` and `error.disposition` are always present. `suggestion`, `recovery`, `platform_detail` and `details` are omitted when empty. `recovery` appears only when `disposition.retry` is `safe`, and its `retry_after_ms` is set only for `TIMEOUT` and `APP_UNRESPONSIVE`.

Version 2.2 replaces the 2.1 `TIMEOUT` error for a budget-exhausted snapshot
with a successful, explicitly partial response, and adds `data.complete`.
Snapshot data always carries `complete`. A snapshot that runs out of budget now
returns `ok: true` with `"complete": false`, the tree it did observe,
`"truncated": true`, and `nodes_observed`, instead of a `TIMEOUT` error and no
tree. Every node whose descendants were cut short carries
`"subtree_truncated": true`, so a reader can walk from the root to each
boundary. Consumers must read `data.complete` to decide whether a tree is whole;
a `TIMEOUT` error no longer signals an oversized tree. A `--root` drill-down is
unaffected: it replaces refs inside an existing snapshot, so an incomplete
observation still returns `TIMEOUT` rather than a partial tree.

On macOS a snapshot of an `AXTable` or `AXOutline` reads only the rows on screen. The container carries
`"subtree_truncated": true` and `children_count` set to its total row count, and `data.complete` is `false`. Scroll the
container and snapshot again to see other rows, or run `snapshot --root <table ref>`: a drill reads every row and is
never partial. `find` also searches every row.

Version 2.1 replaces the 2.0 `error.retry_command` string with the structured
`error.recovery` object and adds `error.disposition`. Consumers must select a
recovery strategy from `recovery.strategy` only when `disposition.retry` is
`safe`; command strings from older envelopes must not be executed blindly.
The removed `retry_command` field has no compatibility alias.

## Sandbox results

`sandbox install` returns `data: {"providers": [...]}` and `sandbox list` returns `data: {"sandboxes": [...]}`. An entry has `name`, `state`, and `message`, with `next` when a further action is available; a sandbox entry, and the `data` of a single sandbox command, also carry `provider`. Provider-specific fields may appear beside these. `sandbox install <provider>` returns that entry as `data`. A build that includes no providers returns an empty `providers` array, and a command that names a provider fails with `INVALID_ARGS`. States are `unavailable`, `missing`, `ready`, `working`, `needs_setup`, `running`, `stopped`, and `broken`.

A sandbox whose record is missing, malformed or unreadable, or names a provider this build does not include, is listed as `broken`, and every command on it returns `INVALID_ARGS`. agent-desktop has no provider to ask, so `next` and the error's `suggestion` name the sandbox directory to delete once nothing in it is still running. When the provider's own status check fails or times out, the entry is also `broken` and `next` carries that error's suggestion.

A `sandbox create` that times out, or whose provider ends without a readable reply, keeps its record, because the provider may have made something. The sandbox stays in `sandbox list`; run `sandbox status <name>` to see what exists and `sandbox rm <name>` before creating that name again. A create the provider refuses leaves no record unless the provider left files in the sandbox directory. `create` never takes over a directory that already holds files.

`create`, `start`, `stop` and `rm` on one sandbox run one at a time. A second one fails at once with `ACTION_FAILED` and `not_delivered`.

`sandbox exec` passes the guest command's stdout and exit status through unchanged instead of adding an envelope; the guest's stderr is not passed through and the guest receives no stdin, so a guest command that reads `--stdin` gets empty input. A provider failure returns a host error envelope instead. agent-desktop reads at most 8 MiB from each of the guest's output streams; a command that prints more fails with `ACTION_FAILED`, so write large output to a file in the guest. A guest command that runs longer than 300 seconds fails with `TIMEOUT`. The host's session and agent id never reach the guest: the flags are refused before `sandbox exec`, and `AGENT_DESKTOP_SESSION` and `AGENT_DESKTOP_AGENT_ID` are not passed on. Give the guest command its own `--session` after `--`.

## Window bounds

`list-windows` `bounds`, the rectangle `move-window` and `resize-window` read back, and the window rectangle used to place nodes all name one rectangle: the area the application draws. On Linux that is the window's X client rectangle in screen pixels, less any client-side shadow the toolkit publishes in `_GTK_FRAME_EXTENTS`. It never includes the window manager's title bar or border, and it is in device pixels, not the toolkit's logical units. A window with no single X client falls back to the toolkit's own extents, less the shadow that every candidate client agrees on. A native Wayland window whose toolkit reports only window-local extents (such as GTK4) has no `bounds`; toolkits that report global positions still report their own extents.

A window screenshot (`screenshot --window-id` or `--app`) on Linux captures the same rectangle. The image is `bounds.width` by `bounds.height` pixels, and image pixel (px, py) is screen point (`bounds.x + px`, `bounds.y + py`), the space that element `bounds` and `mouse-click --xy` use. The window manager's frame is captured only when the reported `bounds` are the frame's size. A window with no `bounds` is captured as its client area less the shadow.

## Disposition values

Every error carries `disposition`, and commands that act on a target may also
carry it on their result. `delivery` is one of `unknown`, `not_delivered`,
`delivery_uncertain`, `delivered_unverified` or `delivered_verified`. `retry`
is one of `unknown`, `safe` or `unsafe`, and it follows from `delivery`:
`not_delivered` is `safe`, and every other non-`unknown` value is `unsafe`.
No result pairs `delivered_verified` with `retry: "safe"`: even a batch whose
verified work sits beside never-dispatched failures re-reads a fresh listing
on a re-run, so its retry stays `unsafe`.

`unknown` means the command established nothing about delivery. A failure of a
mutating command that carries no delivery evidence, such as a `TIMEOUT` on an
operation that may already have landed, keeps it. An element action that
fails with no disposition and a code other than `ACTION_NOT_SUPPORTED` or
`INVALID_ARGS` is reported as `delivery_uncertain` and `unsafe`, because the
adapter call may already have written. A read-only command sends
nothing and invalid arguments never reach the application, so their errors, and
a lookup failure such as `APP_NOT_FOUND`, carry `not_delivered`. Treat `unknown`
as not safe to retry automatically: read `error.code` and the message, and
choose a recovery strategy only when `disposition.retry` is `safe`.

## Version 2.4 migration

Stateful ref actions (`set-value`, `type`, `clear`, `check`, `uncheck`, `toggle`, `expand`, and `collapse`) now reject observed postcondition contradictions after one delivery attempt. Readback failures preserve the adapter's error code and carry `details.kind: "post_action_verification"`. Missing evidence alone remains a successful `delivered_unverified` result with `details.verification_scope: "unavailable"`; neither that result nor verified element state proves application-level persistence.

macOS mutation errors that do not prove non-delivery stop fallback chains with an unsafe retry disposition. This affects activation, selection, disclosure, scrolling, and window operations; an unchanged or unreadable state is not proof that a mutation was never delivered. Value-writing chains also stop after unverified delivery instead of applying a second mechanism. Failures after preparatory scrolling carry `details.preparatory_scroll`, which records that the view may have changed. A scroll changes the view, so an error after it is never `not_delivered`: a failure with no send evidence is `delivery_uncertain` and unsafe to retry, and a disposition that reports a send keeps its own value. An adapter that can refuse an action by reading alone does so before the scroll, so a refused action leaves the view where it was.

Inspect `disposition.retry` before retrying or choosing an alternative action, regardless of `error.code`. An error may include `post_state` and `postcondition_satisfied` without erasing the original execution failure. The same verification rules apply to FFI ref actions; the C ABI is unchanged. The Rust `ActionResult::from_execution` constructor now takes only action and steps and returns an infallible result; live verification belongs to `execute_verified_action`.

## Version 2.5 migration

Version 2.5 is a breaking payload change for the commands that dispatch pointer, drag, clipboard, app-close and window operations: `mouse-click`, `mouse-move`, `mouse-wheel`, `hover`, `drag`, `clipboard-set`, `clipboard-clear`, `close-app`, `move-window`, `resize-window`, `minimize`, `maximize` and `restore`.

The unconditional success flags are removed with no compatibility alias: `clicked`, `moved`, `scrolled`, `hovered`, `dragged`, `resized`, `minimized`, `maximized`, `restored`, `closed`, `cleared`, the `requested` field of `close-app`, and the inner `ok` of `clipboard-set`. A flag that every successful call carried proved nothing about the operation.

A verified window report names the exact readback in `details.verification_scope` (`window_size`, `window_position`, `window_minimized_state` or `window_maximized_state`). Geometry scopes also state `details.tolerance` and `details.units`: 2 points on macOS, 8 px on Windows, 2 pixels on Linux. A window failure after the write keeps its code, details and disposition and gains `details.target` and the completed `details.steps`. On macOS a move or resize that the system holds short of the request is `delivered_unverified` with `details.position_held: true` and `details.observed_position` (`x`, `y`), or `details.size_held: true` and `details.observed_size` (`width`, `height`).

Each of these commands now returns the adapter's own report inside `data`:

```json
{
  "action": "drag",
  "disposition": { "delivery": "delivered_unverified", "retry": "unsafe" },
  "steps": [ { "label": "pointer_drag", "outcome": "succeeded", "mechanism": "physical_synthetic" } ],
  "target": { "kind": "drag", "from": { "x": 10, "y": 20 }, "to": { "x": 80, "y": 20 } },
  "from": { "x": 10, "y": 20 },
  "to": { "x": 80, "y": 20 }
}
```

- `disposition.delivery` is `delivered_verified` only after the adapter read back the postcondition it names, `delivered_unverified` after a completed dispatch without that proof, and `not_delivered` only when the adapter observed that the operation was already satisfied (for example `close-app` on an application that had already exited). `ok: true` means the command returned a delivered or already-satisfied result, not that the application effect was verified.
- On Linux, an AT-SPI write that was sent and then read back unchanged returns `ACTION_FAILED` with `details.cause` `write_ignored`, the disposition `delivered_unverified` and `retry: unsafe`. A setter that normalizes its input runs its handler and restores the old value, so the write is not proved absent. A write refused before the call, such as a `READ_ONLY` field, stays `not_delivered`. A deadline spent after the write was sent is `delivery_uncertain`.
- On Linux, a headless semantic action reads the front window before and after it and reports `details.foreground`: `no_explicit_activation` (the front and the window set are unchanged), `observed_front_preserved` (a window appeared and the front is unchanged), `intrusion_observed` (the front changed and stayed changed), `restored` (the front changed, the adapter gave it back and a later read shows the original front, so an intrusion was compensated; a front that came back by itself stays `intrusion_observed`), or `unobservable` (a front read failed). A policy that allows focus steal reads nothing and adds no key.
- A graceful `close-app` on Windows that is still waiting at its deadline returns `TIMEOUT` with `delivered_unverified` and never reports an exit. When the application shows a `sheet` surface, such as a save prompt, `details.cause` is `dialog_pending` and `details.sheets` lists each sheet's `id` and `title`; answer the sheet with `snapshot` or `list-surfaces`, or retry with `--force`. A forced close does not look for sheets.
- `target.kind` is `window` (`id`, `title`, `process`), `app` (`name`, `process`), `pointer` (`point`), `drag` (`from`, `to`) or `clipboard`. The adapter supplies the identity it validated and used. A pointer target is the dispatch coordinate and does not prove which application received the input.
- Request context (`x`, `y`, `count`, `dx`, `dy`, `width`, `height`, drag endpoints, `drop_delay_ms`, `type`, `app`, `method`, and a confirmed `focused`) keeps its earlier meaning. These fields echo the request and are not observed post-state.
- Errors keep `error.disposition`. A failed `--wait-for` after a delivered operation keeps the operation's own delivery (verified, unverified, or not delivered) in `error.disposition` and carries the report under `details.after_action`.
- The Rust `ActionResult` and `OperationReport` readers reject a payload without an explicit `disposition`; a missing disposition no longer reads back as delivered-unverified.
- The C ABI is unchanged. Status-only functions such as `ad_close_app` and `ad_drag` still cannot expose the disposition, steps or target of a successful call.

## Version 2.6 migration

Version 2.6 changes which refs resolve on Windows and Linux, and on macOS for an element that yields no address. Such a ref resolves only when one complete read of its window proved it unique when it was captured and exactly one live element matches its role and stable fields now. The only new payload fields are `data.identity_unproven` and, on a ref action whose budget ran out after a refusal, `error.details.refusal`.

- A ref to one of two identical controls, which earlier resolved by position or geometry, now fails `AMBIGUOUS_TARGET` with `details.kind: "identity_not_unique"` before anything is read. A ref captured from a window that could not be read whole within the snapshot timeout fails the same way with `details.kind: "identity_unproven"`.
- A refmap written before 2.6 records no capture proof, so all of its refs on these platforms fail the same way. Take a new snapshot.
- An identical twin that appears after capture fails `AMBIGUOUS_TARGET` with `details.kind: "saved_ref_ambiguous"`.
- All of these carry `details.retryable: false` and a `not_delivered` disposition. `disposition.retry` stays `safe` because nothing was sent, but repeating the same ref returns the same refusal.
- When a ref action's full resolution under the lease is refused in a way that may clear, the action waits again within its `--timeout-ms`. If that budget then runs out, the error carries the refusal in `details.refusal`: its `code`, `message`, and `details` when the refusal had any.
- A surface kind the OS does not have now returns `INVALID_ARGS` instead of `PLATFORM_NOT_SUPPORTED`, with the disposition `not_delivered` and `retry: "safe"`. FFI callers see the matching `AdResult` code change. An adapter with no surfaces at all still returns `PLATFORM_NOT_SUPPORTED`.
- In 2.6, macOS `open-system-surface --surface dock` and `--surface menu-bar-extras` succeeded headless and their `data` had no `window`. Version 2.7 refuses both with `INVALID_ARGS`; read them with `snapshot --surface`. Windows still returns `window` and needs `--headed`. Linux needs `--headed` and returns no `window` for a shell surface, because no window lookup resolves the shell container; read it with `snapshot --surface <kind> --app <shell app>`.
- On macOS, a snapshot of a background app that lists no window (a menu-bar app, the Dock, Control Center) succeeds and reads the app through its process, and `snapshot --surface dock` or `snapshot --surface menu-bar-extras` does the same. Earlier they failed `WINDOW_NOT_FOUND`. `data.window` is omitted from such a snapshot and `data.app` names the process; check for the field before reading `data.window.id`.

`snapshot --since <snapshot_id>` replaces `data.tree` with `data.unchanged: true`, or with `data.delta: {added, updated, removed}`, and adds `data.since`. `added` and `updated` hold node JSON (no `children`) with the new `ref_id` and a `path` of child indices; `removed` holds `path`, `role` and the baseline `ref_id`. The snapshot is saved as usual, so `snapshot_id` and refs are fresh. Nodes match by path and role. When either read is incomplete, `removed` is empty and `unchanged` is omitted. An unknown, expired or pruned baseline is `SNAPSHOT_NOT_FOUND`; a baseline of another target or flag set, a `--root` or wait snapshot, or an oversized one is `INVALID_ARGS`.

A snapshot that needed one complete read of its window to prove its refs, and could not get it, says so with `"identity_unproven": true` and `"identity_unproven_reason"` in `data`, and `complete` is `false`, because a ref that cannot be acted on is not a complete result. `truncated` stays absent when the presented tree itself was read whole. On Windows and Linux, and on macOS for an element with no address, every ref of that snapshot fails `AMBIGUOUS_TARGET` with `details.kind: "identity_unproven"`; retake the snapshot with a larger `--timeout-ms` and pass the same larger value to the action, which reads the whole window again. The two fields are omitted otherwise.

On Windows, `get --property value` and `get --property text` on a field whose text is longer than the 2048-character read limit fail with `ACTION_FAILED`, `details.kind: "value_exceeds_read_limit"`, `details.value_length`, `details.read_limit` and `details.retryable: false`. The app answered; only the text cannot be carried, and a value is never identity, so `focus`, `click`, `set-value`, `clear` and every other command on that ref still work.

`get --property url` answers the live destination of a link in `value`. An element with no destination answers `null`. A platform that cannot read one fails with the adapter's `PLATFORM_NOT_SUPPORTED` error. It is never an empty string, and there is no saved fallback.

On macOS, application-owned `menu` and `menubar` snapshots omit `data.window`. `data.app` identifies the owner, including for a `--root` drill into a ref from one of these surfaces. Window-owned snapshots retain `data.window`. When `--window-id` is supplied for an application-owned surface, it selects the owning app while the observed surface remains application-owned.

A complete macOS menu lookup with no surface returns `ELEMENT_NOT_FOUND` with `details.kind: "surface_absent"`, `details.surface: "menu"` or `"menubar"`, and `details.complete: true`. That is completed absence evidence. An absent `menubar` can mean the application exposes no menu bar. A `menu` lookup requires an open menu: snapshot `menubar` when it exists, click its owning item without `--headed`, then snapshot `--surface menu`. Missing `complete`, `complete: false`, a timeout, or an incomplete AX read leaves the result unknown, not absent. If a prior action has `delivery_uncertain` and `retry: unsafe`, inspect the current UI before any action; do not repeat the action.

- Focus and preparatory scrolling can change coordinates. Stability is verified against fresh live observations, not by requiring coordinates to remain equal to the original snapshot.
- On macOS, clicking an item in the native menu bar uses `AXPress`. It works headless, and under `--headed` it does not move the pointer.

- Focusing an inactive text field can change its selection. A pre-focus range cannot establish the expected insertion into a nonempty field; such a result is explicitly unverified rather than falsely contradicted.
- A settle-loop pacing budget does not replace the caller's deadline for native reads. Tests assert deadline identity rather than arbitrary remaining-time thresholds.

### Post-action observation

When a ref action returns `delivery_uncertain` with a post-action wait selector, `error.details.post_action_observation` records a read-only observation of the original process. Application-owned refs keep their source surface. Window-owned refs observe their original pinned window, including refs captured from `sheet`, `alert`, `popover`, `focused`, or a window-owned `menu` such as a Linux menu. This lets a closed overlay be observed without treating the parent window as absent. The action is never repeated, and its original error and unsafe retry disposition stay unchanged. Even `expected_state_observed` does not prove that the action caused the state. Observation uses `--wait-timeout` separately from the action timeout.

| Field | Meaning |
| --- | --- |
| `kind` | Always `post_action_observation`. |
| `selector, expected` | Requested selector and `present` or `absent`. |
| `surface` | The observed scope: the application-owned source surface, or `window` for a window-owned ref. |
| `process_identity` | Original `pid` and `process_instance`; the instance can be null for `identity_unavailable`. |
| `elapsed_ms` | Time spent observing after the action returned. |
| `source_window_id` | Original window ID, when the ref has one. |
| `selector_matches` | Observed selector result, when available; absence requires a complete read. |
| `process_state` | Last observed `unresponsive`, `exited`, or `crashed` state. `running` is never emitted. |
| `last_observation_error` | Last observation error's `code` and `message`, when available. |
| `outcome` | One of the outcomes below. |

| Outcome | Meaning |
| --- | --- |
| `expected_state_observed` | The expected selector state was observed, or the original window or surface was confirmed absent for an absence wait. |
| `process_exited` | The original process exited; this does not establish the action's effect. |
| `process_crashed` | The platform reported that the original process crashed. |
| `owner_unavailable` | The original surface owner remained unavailable without confirmed process exit. |
| `observation_failed` | A terminal read error stopped observation; inspect `last_observation_error`. |
| `timed_out` | The wait budget expired without observing the expected state, including when transient read errors persisted through the last poll. `last_observation_error` may hold the last error. |
| `identity_unavailable` | The ref has no usable process generation, so observation was skipped. |

## Version 2.7 migration

- Headed-mode refusal suggestions require an explicit user request for headed operation; agents must not add `--headed` to recover from a headless failure.
- A key press no longer grants itself focus permission. `press` without `--app` or `--window-id` takes key focus, so the default headless policy refuses it with `POLICY_DENIED` before anything is sent, and `details.effect` is `focus_steal`. Scope the press with `--app` or `--window-id`, or add `--headed` when the user asked for headed operation. In the C library, `ad_execute_by_ref` and `ad_execute_by_ref_timeout` with `AD_ACTION_KIND_PRESS_KEY` and `AD_POLICY_KIND_HEADLESS` return `AD_RESULT_ERR_POLICY_DENIED` when the element does not advertise a native key press; pass `AD_POLICY_KIND_FOCUS_FALLBACK` or `AD_POLICY_KIND_HEADED` to allow the focus fallback.
- macOS advertises 10 snapshot surfaces, adding `notification-center`. `snapshot --surface notification-center` returns the open panel window; a closed center returns `WINDOW_NOT_FOUND` with an open suggestion. Detection uses the panel's `AXSystemDialog` window and ignores desktop widgets.
- macOS `open-system-surface --surface notification-center` opens the center through the Clock status item. A closed center needs `--headed` and returns `delivered_verified` with `data.window`, the panel's `w-<id>`; an open center returns `not_delivered` with the same window. `--surface dock` and `--surface menu-bar-extras` return `INVALID_ARGS` with `not_delivered`, because both are always visible.
- On macOS, `list-surfaces` reports every surface window the selected application instance presents, including Control Center, Notification Center, status-bar menus under `AXExtrasMenuBar`, and system service panels classified as `alert`. Every `w-<id>` it reports is accepted by `snapshot --surface` and `list-surfaces --window-id`, and by `find --surface` or `wait --surface` scoped to the owning app or window. `list-surfaces`, `wait --surface`, `snapshot --surface`, and saved-ref resolution share one classifier.
- Private-file privacy errors keep their code and add `details.path` and a fix: Unix permissions (`chmod 700` for a directory) or Windows permissions limited to this user, SYSTEM and Administrators, or a new `AGENT_DESKTOP_HOME`.
- On macOS, `status` adds `data.session.state`: `unlocked`, `screen_locked` or `no_console_session`. A command that fails with `APP_UNRESPONSIVE` or `window_without_accessibility_element` while the session is not `unlocked` returns `ACTION_FAILED` with `details.kind` `screen_locked` or `no_console_session` and keeps the operation's original delivery disposition, which can be `unknown`; the original message moves to `platform_detail`. Only a `not_delivered` result tells the caller to run the command again; every other disposition says to read a fresh snapshot first. `permissions --request` refuses with the same error, `not_delivered`, before it shows any prompt.
- On Linux, `status` adds `data.session.display`: `wayland`, `x11` or `none`. It also adds `data.session.routes`, which names `pointer`, `shell_pointer`, `keyboard`, `window_control`, `capture` and `clipboard`. `shell_pointer` is the route the compositor shell controls take: `headed_only` on X11 and on a Wayland desktop whose RemoteDesktop service answers. The input and capture routes are `headed_only` or `unavailable`. `window_control` is `available` or `unavailable`: `available` means resize, move and maximize need no `--headed`, while headless `minimize` of the focused window and headless `restore` of a minimized window still refuse. A route reports the same decision that the command makes before it delivers input. On X11, a route is `headed_only` only after the display server answered a bounded read; a listener that never answers reports `display` `none`. On Wayland `display` `wayland` means a socket listens. Route discovery queries the compositor registry within the command deadline; a route that cannot be confirmed is reported as `unavailable`. On a Wayland desktop, `window_control` reflects the XWayland endpoint only; native Wayland windows refuse with `ACTION_NOT_SUPPORTED`. An X display served only on an abstract socket has no socket file identity in the session epoch key. Linux does not report `data.session.state`. On a Wayland desktop Linux also adds `data.session.shell_extension`: `connected` when the process that serves the desktop owns the agent-desktop GNOME Shell extension's bus name and speaks this build's protocol, `degraded` when another process owns the name or the owner answers another protocol, and `unavailable` when nothing owns it or the owner does not answer in time, which is asked again on the next use. Linux also adds `data.session.shell_surfaces`: `state` is `offered` when `supported_surfaces` holds the shell surfaces, and `absent` or `unreadable` with a `detail` that names why it does not. Both fields are omitted when the platform reports none, and `version` does not change.
- macOS `permissions --request` starts System Events without activating it before it asks for Automation consent, and gives the prompt at most 5 seconds. A prompt still open then returns `PERM_DENIED` with `details.kind` `automation_permission_pending`. System Events that does not start, including a launch that fails or does not complete in time, returns `APP_UNRESPONSIVE` with `details.kind` `automation_target_unavailable` and the launch error in `platform_detail`; a request that runs out of its own deadline before it can launch returns `TIMEOUT`.
- Linux `permissions --request` on a Wayland desktop where a keyboard, pointer, or shell-pointer route needs a portal grant starts one detached helper that holds the desktop portal's RemoteDesktop consent dialog for at most 120 seconds, stores the restore token when the person allows it, and returns at once with `PERM_DENIED` and `details.kind` `automation_permission_pending`, the shape macOS gives for an open prompt. A second `--request` while the helper waits starts no second helper and returns the same result. `permissions` reports `data.automation` as `denied` with the pending suggestion until the grant lands, then `granted`; a refused, unanswered or unstored request leaves `denied` and names the reason (`refused`, `unanswered`, `not_persisted`: the grant was given but no restore token was kept, so keep 'remember' on). Where no input route needs a portal grant, `--request` returns the report and `automation` is `not_required`. A stored grant restores without a dialog for a later command from the same app scope as the `--request` run (measured on KDE); a command from a different app scope is not measured.
- A headless ref action whose target stays disabled for 1 second while its application is not the active application returns `ACTION_FAILED` with `details.kind` `target_disabled_app_inactive` and `not_delivered`, instead of waiting for the whole budget.
- `status` adds `data.state_root_privacy`: `{ "ok": true }` or `{ "ok": false, "error": { ... } }` from the same private-directory check; failed checks leave snapshot rows null.
- A table or grid node carries `row_count` and `column_count` when the platform's table interface reports them. A spreadsheet can report far more rows than it shows. Under `--skeleton`, a table or grid that reports its size is one node below the snapshot root: its cells stay out, it carries `children_count`, and its ref anchors a `--root` drill.
- macOS: a table cell that occupies one row and one column carries its position as `native_id`, `{ "kind": "grid_cell", "value": "B7" }`: the column letters, then the row, counted from the first row and column the table reports. A cell that has an identifier of its own keeps that identifier as `native_id`, and its position still finds it. The position describes the cell and does not identify it: the ref is found again by the element's own token. `find --role cell --native-id B7 --root <table ref>` returns that cell.
- macOS: a table cell that can be pressed lists `SetValue`. `set-value` and `clear` write the cell's value directly when the cell takes one. Any other cell is pressed until its editor opens, its text is replaced with key events sent to the application's process, and Return commits it; the application is not activated. After committing, the cell is read back: the result is `delivered_verified` when the text matches, `delivered_unverified` when it differs or cannot be read, and `ACTION_FAILED` (`delivered_unverified`) when the cell stays empty.
- Linux: a table cell reports its text as `value`. An editable cell that holds a number through the platform's value interface lists `SetValue` and takes a number; text is refused with `INVALID_ARGS` before anything is sent, because it has no background route. A selectable table cell whose table can select it lists `Click` and `Select`. A cell carries no grid position: a position names another cell once rows move, so it is never part of a ref's identity.
- Windows: a grid cell whose role already earns it a ref lists `Click` when a selectable row inside a grid or list holds it; the click selects that row and reads the selection back. The action never creates a ref. A ref action reads only the properties that identify an element, so it costs less than a snapshot of the same window. A cell carries no grid position.
- A click, double click, right click, triple click or select carries `data.effect` when the platform can read an effect witness around it: `observed`, `not_observed` or `indeterminate`, with `details.witness_diff` listing the changes (`target_gone`, `window_closed`, `target_selected`, `surface_opened`, `focus_into_target` are strong; `target_value`, `focus_moved_in_window`, `focused_value`, `window_title`, `window_content`, `window_count` are weak, because the application can change them by itself; a click on a checkbox or radio button changes only its value, so verify a toggle with `check`, `uncheck` or `toggle`, which read the state back). A strong change makes a delivered result `delivered_verified`; weak changes alone change no disposition. After a `delivery_uncertain` error the witness is read once too; a strong change returns success with `delivered_verified`, `data.effect` `observed`, and the platform's error under `details.platform_report`, while any other verdict keeps the error and sets `error.details.effect`. The witness never waits: an effect that lands later is for the caller to wait for. A delivered result never becomes `not_delivered`. `not_observed` beside a delivered disposition is not proof that nothing happened.
- On a Wayland desktop, a headless `press --app` or `press --window-id` is refused with `details.cause` `wayland_session`, `disposition.delivery` `not_delivered`, and `physical_delivery_started` false. A headed scoped press requires compositor proof that the target window is active. Input that cannot be recorded for release (no `XDG_RUNTIME_DIR`) is refused with `details.cause` `held_input_unrecorded`; a headed `type` or `press` on an element checks this, and that the X11 display is a local socket, before the window is activated or the element is asked for the focus, and `press --app` or `--window-id` checks it before the first key. A refusal after a focus write sends no key and carries `details.focus_outcome` `uncertain`: `delivery_uncertain` when the `GrabFocus` reply was lost, `delivered_unverified` after an answered `GrabFocus` or a click into the field; `physical_delivery_started` is true only when that click was sent. A `GrabFocus` the toolkit rejects is no focus write.
- `press escape` with `--app` or `--window-id`, refused because the target does not hold the keyboard (`details.check` `window_active`, `exact_window_focus` or `process_focus`), closes the open menu, drop-down or popup of the target through the platform's own close action when there is one, and returns that result, or that attempt's own error, which says whether it may have landed; the refusal stands only when no such surface is open or the platform has no close route.

`launch`, `open-system-surface`, `focus-window`, `dismiss-notification` and `dismiss-all-notifications` now carry `data.disposition` on success, and an incomplete-locator `TIMEOUT` names its cause. Every key is additive; every other key keeps its value. A `launch` payload written before the field existed has no `disposition`; readers must treat its absence as `unknown`, not as a delivery claim.

- `launch` reports `not_delivered` (`retry: "safe"`) when it attached to a running application and dispatched nothing: no `--activate`, or an `--activate` whose target was already active and needed no request. With `--activate` it reports `delivered_verified` only when the platform read back the target as the frontmost application afterwards, and `delivered_unverified` (`retry: "unsafe"`) otherwise. A fresh launch reports `delivered_verified` when the adapter read back the process it started, and `delivered_unverified` when it did not, including a spawned process that never appeared on the platform's accessibility bus.
- A command that can open a window runs under the front guard: `launch` without `--activate`, headless or headed, and a headless `close-app`, `minimize`, `maximize`, `restore`, and a click, toggle, select or key press. `focus_returned: true` means a window that did not exist before the command took the focus or the top of the window order and the guard restored the user's front, read back from the window system. `false` with a `suggestion` means it could not. The key is absent when nothing intruded or the adapter has no way to read the front. A guarded command whose front cannot be read fails with `POLICY_DENIED` and `details.kind: focus_unreadable`, nothing sent. When a click, toggle or similar action makes the application spawn a helper process (an update manager runs its settings dialog as a child) and the watch ends before that helper shows a window, the watch goes on after the interaction lease is released, for 500 ms after the settle or until the command's deadline, whichever is first, and every give-back takes a short lease of its own. A helper that maps its first window later than that is not given back. A `launch` waits for a helper window up to 10 s or the deadline. A launch whose application opens a window before the launch returns, and so before its process is known, is given back once the pid the launch returned is known; the watch also follows the processes that process spawned after the capture, so a launcher stub that exits after starting the real program is covered. The watch also runs beside the reads an action owes after the lease is released (the effect witness, the overlay read), and its settle counts from the moment the application acknowledged the action, so an application that activates itself a few hundred milliseconds after a click is still given back. `details.front_watch: "child_window_pending"` says the watch ran out with the helper still running and no window of it seen. Where the platform cannot list a process's descendants the watch ends at dispatch plus the settle. `launch` reports it in `guidance`; the other commands report it in `details`. macOS, Windows, and Linux on X11.
- `open-system-surface` reports `not_delivered` when the surface was already presented and the adapter raised nothing, and `delivered_verified` when it raised the surface and then observed it presented. On macOS, `notification-center` follows the same rule: an open center is `not_delivered`, and a closed center opened with `--headed` is `delivered_verified`. `dock` and `menu-bar-extras` are always visible and return `INVALID_ARGS` instead.
- `focus-window` reports `not_delivered` (`retry: "safe"`) when two reads show the window already focused, and then sends nothing. Otherwise it reports `delivered_verified`: it returns `Ok` only after the OS reports the window focused on two consecutive reads.
- `dismiss-notification` reports `delivered_verified`: the adapter returns `Ok` only after re-reading that the entry is gone from the surface.
- `dismiss-all-notifications` derives `data.disposition` from each entry's own delivery evidence, not from counts: `not_delivered` (`retry: "safe"`) when nothing was found or every failure happened before anything was sent; `delivered_unverified` (`retry: "unsafe"`) when any entry's dispatch started; and `delivered_verified` (`retry: "unsafe"`) when every captured entry was dismissed or the remaining failures were all never dispatched. The `failures` list then names what a re-run still has to touch, and the retry stays unsafe because a re-run captures a fresh listing. An entry that vanished before its turn counts as dismissed.
- A `TIMEOUT` from `find` and the other locator commands whose search could not prove its result carries `details.cause`: `deadline` (the search ran out of time; `details.retryable` is `true`), `unreadable_elements` (some native reads failed, so part of the tree is unknown; `details.retryable` is `false` for search kinds and `true` for selected-match hydration unless a traversal limit was hit), or `traversal_limit` (a fixed traversal limit was hit; `details.retryable` is `false`). When retrying cannot help, narrow the query with `--role` or `--name`, or run `snapshot`, which returns the readable part of the tree with `complete: false`.

## Menu item shortcuts

On macOS, a `menuitem` node in a snapshot carries `shortcut` when the item binds
a key chord, such as `cmd+n`, `alt+shift+cmd+s`, or `cmd+delete`. The value uses
the names `press` accepts: modifiers in the order `ctrl`, `alt`, `shift`, `cmd`,
then the key. The field is absent, never null or empty, when the item binds
nothing or binds a key `press` cannot send, and on every node that is not a menu
item. It is a presentation field only and plays no part in ref identity.

## Find result shape

`find` match objects report the element's actual accessibility `name`. Elements
without an accessible name omit `name` entirely; their content stays in `value`.
Earlier output synthesized a display name, falling back to `value` or
`description`, then a `(unnamed <role>)` placeholder, so consumers that treated
`name` as always present must tolerate its absence and apply their own fallback
to `role` or `value`.

A bounded `find` (`--first`, `--nth N`, or an explicit `--limit N` above 0) on
macOS stops reading the window once every node before the selected matches is
read, provided the query does not use `--text`, `--native-id`, or containment
predicates and every matched node carries an element token. Queries with
`--text`, `--native-id`, containment predicates, a tokenless match, or no
`--limit` read the whole window and report the true `total_matches`. When the
read stops early, the matches are the same ones a whole-window read selects;
with `--limit N`, `total_matches` counts only the matches read and `truncated`
is `true`. Refs from an early-stopped find are not proven unique over the whole
window; each carries its element token, which re-identifies the element.
Windows and Linux read the whole window.

## Typing details

`type` echo-paces by default: it sends the text in chunks and reads the field back after each one, then reports what it observed under `details.typing`.

| Field | Meaning |
| --- | --- |
| `chunks` | Initial chunks sent (excluding tail retries). |
| `confirmed_units` | How much of the text the field confirmed, in UTF-16 code units. |
| `echo` | The echo status: `confirmed`, `contradicted`, `dropped`, or `unavailable`. |
| `p50_echo_ms` | The median echo latency in milliseconds across initial-send confirmations; omitted when no chunk confirmed on its initial send. |

`confirmed` means the field echoed the text as sent. `contradicted` means it holds different text, as autocorrect, autocomplete, or an input-method rewrite produces; the command does not retype, because the application changed the text on purpose, and the result stays `delivered_unverified`. When a chunk leaves an observed prefix with a collapsed caret at its end, the command retypes the unmatched tail once. `dropped` means text was still missing after that retype: the command fails with `TEXT_DROPPED` (`delivered_unverified`), and its `details` carry `typing`, `confirmed_units` (the confirmed UTF-16 length) and `requested_units`; read the field first (late queued input can still land) and retype only what is still missing instead of repeating from the start. `unavailable` means echo readback was not used or the field could not be read back, as for a password, canvas, terminal, or one-shot semantic write; unreadable fields stay `delivered_unverified`, while one-shot semantic writes still run standard postcondition readback and can return `delivered_verified`. `--interval-ms` skips echo pacing and omits `details.typing`.

## Ref re-identification details

Every ref is re-identified from its stored entry or refused, and `details.kind` names which. The core resolver refuses a saved ref with one of these five kinds:

| `details.kind` | Code | Meaning |
|------|------|---------|
| `retained_object_stale` | `STALE_REF` | The element's recorded address is dead or no longer names it. macOS: its process, role or recorded identifier no longer matches; `details.reason` is `dead`, `pid`, `role`, `native_identifier`, or `legacy` for a ref saved by an earlier release whose address can no longer be checked. Linux (GTK3 and GTK4 apps): `details.reason` is `bus` (the accessibility bus restarted), `window` (the ref's window is another one now), `dead` (Linux: a parent no longer lists its recorded child and one `Accessible.GetRole` on the child fails as a destroyed object does, or GTK3 reports an empty name with zero states while `GetRole` still answers; core then re-identifies the ref by its capture proof unless the proof is role-only, and an action that lands that way reports `details.ref_resolution` with `landed_on` `replacement`, `proof` `capture`), `content` (the fingerprint rested on the text a nameless node shows, so the capture proof cannot reconstruct it and no fallback runs), `chain` (a parent no longer lists its recorded child; `details.depth` is the link, 0 for the application root, which drops a closed window) or `identity` (the element's role, stable name, description or native id changed). No search runs, so the ref cannot land on a look-alike. Take a fresh snapshot. |
| `saved_ref_absent` | `STALE_REF` | No live element matches the stored role and stable fields over complete evidence, so the element is gone. Take a fresh snapshot. |
| `surface_closed` | `STALE_REF` | The adapter reports that the surface the ref was taken in, such as a menu, is no longer open (Linux: a menu snapshot answers `ELEMENT_NOT_FOUND` with `details.kind` `surface_absent`), so no live element can match it. `details.surface` names the surface. Open it again through its opener, take a fresh snapshot of it, and use the new ref. |
| `saved_ref_ambiguous` | `AMBIGUOUS_TARGET` | An element identical to the captured one appeared, so two or more live elements match the stored role and stable fields. A fresh snapshot refuses both as twins; act on a control that is unique in the window. |
| `identity_not_unique` | `AMBIGUOUS_TARGET` | A complete read found the ref's element twinned with another of the same role and stable fields when it was captured, so nothing is searched. It is reached on Windows, on Linux for Qt and other toolkits, and on macOS when the element yields no address. A twin is refused by every snapshot; only an explicit coordinate click can pick one: `--headed mouse-click --xy` (on Linux Wayland it requires an available pointer route and does not request window activation before the click) or the headless `mouse-click --window-id --window-xy`. |
| `identity_unproven` | `AMBIGUOUS_TARGET` | The snapshot did not prove the ref unique, because it ran out of budget before it read the whole window, so nothing is searched. The snapshot carries `data.identity_unproven`. Retake it with a larger `--timeout-ms` and pass the same value to the action, which reads the whole window again. |
| `element_token_required` | `STALE_REF` | The platform re-identifies this ref only through the element token captured with it, and the ref carries none it can read. Nothing is searched, so this does not say the element is gone. Take a fresh snapshot and use the new ref |

The sixth outcome is `resolution_identity_unknown`, which carries `TIMEOUT`: a live field could not be read, so the identity count stayed unproven. It is retryable. A large window can need more time than the budget allows, so retry the same command with a larger `--timeout-ms`. Linux menu and tray refs report the same kind as `STALE_REF`.

After the core resolver chooses the element, the platform adapter lands it, and a landing failure keeps the adapter's own `details.kind` (for example `resolve_no_candidate` on Linux and Windows, or `resolution_complete_absence` on macOS). The platform skills list those kinds. `saved_ref_absent`, `surface_closed`, `saved_ref_ambiguous`, `identity_not_unique`, `retained_object_stale` and `element_token_required` carry `details.retryable: false`, because waiting cannot change the answer. Every one of these is `not_delivered`.

## Error codes

| Code | Meaning |
|------|---------|
| `PERM_DENIED` | Accessibility permission not granted |
| `ELEMENT_NOT_FOUND` | No element matched the ref or query |
| `APP_NOT_FOUND` | No matching application process; the lookup failed before anything was sent, so the disposition is `not_delivered` |
| `STALE_REF` | Ref could not be re-identified in the live UI |
| `AMBIGUOUS_TARGET` | Ref recovery matched multiple plausible targets |
| `SNAPSHOT_NOT_FOUND` | Snapshot ID is missing or expired; `details.reason` is `expired` only when `AGENT_DESKTOP_SNAPSHOT_TTL_SECS` expired the snapshot |
| `SANDBOX_NOT_FOUND` | No sandbox has that name; run `agent-desktop sandbox list` to see the sandboxes that exist |
| `POLICY_DENIED` | The interaction policy does not permit an effect of the operation; nothing was sent. `details.effect` names it when one effect decided: `focus_steal`, `cursor_move` or `clipboard_write`. A refusal of an effect on the user's foreground also carries `details.check: "foreground"` and `details.foreground_effect: true`. Before dispatch, `details.mechanisms` is the action name and `details.kind` is the reason: `shows_menu`, `opens_dialog`, `opens_popup`, `popover_command` (macOS: a button inside a popover, whose command can start a service that takes the front), `activates_item` (macOS: the press a collection selection falls back to, which activates the item instead of selecting it, reported when the candidate declares no more specific effect), `pointer_required` (Linux: a dropdown choice that only pointer input commits, such as a Qt combo option) or `focus`. When a delivery route is held back, `details.mechanisms` names the withheld route labels. A ref action whose remaining routes all deliver nothing, while one was held back, is `POLICY_DENIED`, not `ACTION_FAILED`, on every platform. Rerun with `--headed` to permit them. A key combo the platform blocks for safety is also `POLICY_DENIED`: headed mode does not lift the block, and `--force` overrides it only when the user authorized the combo's effect |
| `ACTION_FAILED` | Action rejected, or its observed result contradicted the request |
| `TEXT_DROPPED` | Typed text stopped short after a chunk lost characters that one tail retype could not recover. `details.typing` carries the chunk count, confirmed UTF-16 units, `echo: "dropped"` and `p50_echo_ms`; partial text may have landed, so the disposition is `delivered_unverified` and a retry is unsafe |
| `ACTION_NOT_SUPPORTED` | The target does not expose the requested action |
| `APP_UNRESPONSIVE` | The matching application stopped responding |
| `TREE_TOO_LARGE` | The ref map of one snapshot serialized above its 1 MB cap. The observation finished and nothing reached the application, so `disposition` is `not_delivered` and `retry` is `safe`. `details` carries `serialized_bytes`, `limit_bytes`, `ref_count` and `observed_depth`, the deepest recorded ref path, which is not the requested `--max-depth` and does not shrink a wide, flat tree; the suggestion names the narrowing to retry. It never carries `recovery` |
| `PLATFORM_NOT_SUPPORTED` | Adapter method not implemented on this platform |
| `TIMEOUT` | Wait condition expired, or a live identity read stayed incomplete until the deadline. Incomplete locator errors carry a `details.cause`; see below |
| `INVALID_ARGS` | Invalid argument values |
| `WINDOW_NOT_FOUND` | The requested window does not exist, including a `screenshot --window-id` that matches no window; the disposition is `not_delivered` |
| `NOTIFICATION_NOT_FOUND` | The notification ID was not found |
| `INTERNAL` | Unexpected error or caught panic |

### Locator incomplete

`find` and the other locator commands return `TIMEOUT` when the search could not prove its result. These `details.kind` values carry `details.cause`: `locator_incomplete`, `locator_budget_limit`, `locator_transient_incomplete`, `locator_selected_query_incomplete`, `locator_selected_query_budget_limit`, and `locator_selected_evidence_incomplete`. `details.cause` says why:

| `details.cause` | Meaning | `details.retryable` |
|------|---------|------|
| `deadline` | The search ran out of time. Retry with a larger `--timeout-ms`. | `true` |
| `unreadable_elements` | The search finished in time, but some native reads failed, so part of the tree is unknown. | `false` for search kinds (`locator_incomplete`, `locator_budget_limit`); `true` for selected-match hydration (`locator_selected_query_incomplete`, `locator_selected_evidence_incomplete`) unless a traversal limit was hit |
| `traversal_limit` | A fixed traversal limit (node, edge, child, text or depth) was hit. More time does not help. | `false` |

When `details.retryable` is `false`, narrow the query with `--role` or `--name`, or run `snapshot`, which returns the readable part of the tree with `complete: false`. When `details.cause` is `unreadable_elements` on selected-match hydration without a traversal limit, run the command again. An exhausted operation deadline takes precedence over read failures, which take precedence over traversal limits. An incomplete result with no recorded cause is `unreadable_elements`. `details.query_stats` and the kind's additional fields carry the evidence. The disposition is `not_delivered`. A selector wait that expires preserves the locator's `kind` and `cause` in `details.last_error` under its `wait_timeout` error.

### Linux display mapping refusal

On Linux, a pointer aimed at a window whose scale or place on the display is not proven returns `ACTION_NOT_SUPPORTED` with `details.reason` `display_mapping`, `details.physical_delivery_started` `false` and disposition `not_delivered`. `details.cause` is one of `ratio_unmatched`, `no_window_origin`, `no_unique_client`, `no_native_evidence`, `origin_disagrees` or `popup_unmeasured`. A screenshot whose image fits no layout uses the same `reason` with `PLATFORM_NOT_SUPPORTED`.

## Exit codes

`0` success, `1` structured error (JSON on stdout), `2` command-line parse error (the envelope is still printed, with `INVALID_ARGS`). A parse error's `error.suggestion` carries clap's `tip:` lines and the command's `Usage:` line when clap printed them, then, when the command is known, a pointer to `agent-desktop <command> --help`.

## Planned 2.0 vocabulary

The 2.7 envelope keeps every current name. 2.0 is a future breaking release that will use one name per concept.

| concept | names in 2.7 (per command) | one name in 2.0 |
| --- | --- | --- |
| Application name | `name` in list-apps and close-app `target`; `app_name` in window and notification records; `app` in launch, snapshot, wait events and details, and the close-app request echo | `app` on app-owned records; `name` on the app record itself |
| Application metadata | `bundle_id`, `presentation` in list-apps; absent from launch, windows, notifications, and events | No rename specified |
| Process identity | Flat `pid`, `process_instance` in list-apps, list-windows, and launch; `pid` alone in wait events and list-surfaces; `target.process.{pid,instance}` in close-app and window operations; `process_identity.{pid,process_instance}` in post-action observation; neither in snapshot data | Flat `pid`, `process_instance`; omit an unknown instance |
| Window identity | `id`, `title` in window records, operation targets, and snapshot; `window_id`, `title` in wait events; `source_window_id` in post-action observation; snapshot includes only `id`, `title` | Record `id`, `title`; reference `window_id`; full window record in snapshot |
| Window container | `window` in launch, snapshot, wait --window, and open-system-surface; `focused` object in focus-window | `window` |
| Open surface | `surface` in wait --surface: the `id`, `type` and `title` of the first open surface of the asked kind; its timeout carries `last_observed` | `surface` |
| Focus state | `is_focused` in window records; `focused` element token; `result` in is focused; `focused` boolean in hover and drag | Window `focused`; element token `focused`; hover and drag `window_focused` |
| Element state | `states` tokens in snapshot and find; get --property states returns tokens in `value`; ref-action `post_state` has `states` plus `enabled`, `hidden`, `offscreen` booleans | `states` tokens, including `enabled` when evidenced |
| Predicate answer | `property`, `result`, `applicable` in is; wait --element `observed` uses `exists`, `enabled`, `visible`, `actionable`, or `matched` with value evidence | No common name specified |
| Element ref | `ref_id` in snapshot and find; `ref` in get, is, wait, and trace events | `ref_id`, qualified |
| Element name | `name` in snapshot and find; get --property title reads the element name | `name`; keep `title` as an alias for one minor release |
| Absent value | Find emits null `ref_id`, null `value`, and empty `states`; status emits null `snapshot_id`, `ref_count`, `session_id` (a latest snapshot that was pruned or deleted reports null `snapshot_id` and `ref_count`; one that exists but cannot be read fails the command); wait --text emits null `ref`, `role`; snapshot omits absent node fields and empty arrays | Omit absent fields and empty arrays |
| List wrapper | `{apps}` in list-apps; bare arrays in list-windows and list-displays; `{pid,surfaces}` in list-surfaces; `{count,notifications}` in list-notifications; `{sessions}` in session list | Named arrays: `apps`, `windows`, `displays`, `surfaces`, `notifications`, `sessions`; each wrapper has `complete`; surfaces also has `pid`, `process_instance` |
| Counts | `count` in list-notifications, find --count, wait --text, and mouse-click; `total_matches` in find; `ref_count` in snapshot and status; `dismissed_count`, `failed_count` in dismiss-all-notifications; `event_count`, `total_events`, `returned_events` in trace export | `count` for a sibling array's length; find --count `total_matches`; wait --text `match_count`; mouse-click `click_count`; drop `event_count` |
| Partial results | Conditional `complete:false`, `skipped` in list-apps; `complete`, conditional `truncated`, `nodes_observed` in snapshot; `truncated` in find and trace; no flag in list-windows | Always `complete`; `truncated` when cut |
| Timing | `elapsed_ms` in conditional waits, snapshot --wait-for, and batch; requested `waited_ms` in wait MS; `lease_hold_ms` in ref-action details; `created_at`, `ended_at` in session output | Measured `elapsed_ms` for every wait; session output `created_at_ms`, `ended_at_ms`; stored timestamps keep their names |
| Wait success | `found` in menu, window, text, element, and event waits; `matched`, `condition` in notification waits; `matched_selector`, `gone`, `target_absent` for selector absence; snapshot fields for selector presence and --wait-for | `found` plus `condition`; keep `matched_selector` |
| Event spelling | Input focus-changed emits `focus_changed_window`; other wait event kinds use underscores; event surfaces use `action_center`, while open-system-surface uses `action-center` | `focus_changed`; kebab-case surface names |
| Kind key | `type` in list-surfaces, ref-action surface records, and clipboard-get; `kind` in operation targets, events, and details; `surface` in surface events and open-system-surface | `kind` for records and clipboard; `surface` for surface identity |
| Delivery disposition | `data.disposition` in ref actions, press, pointer, drag, clipboard writes, app and window mutations, and notification mutations, including launch, focus-window, open-system-surface, and both dismiss commands; under `data.after_action` after --wait-for | `disposition` with `delivery`, `retry`; no rename |
| Display and image scale | `scale` in list-displays; `scale_factor`, `format` in screenshot; clipboard-get image has neither | `scale_factor`; clipboard image also has `format` |
| OS, version, architecture | `os` in version; `platform` in status; crate `data.version` in both versus envelope `version: "2.7"`; architecture `target` in version versus operation-report `target` object | `os`; architecture `arch`; version and operation-target names stay distinct by scope |
| Tracing state | `tracing` boolean in status; `trace` as `on` or `off` in session start and list | No rename: writer attachment and session setting are different concepts |
