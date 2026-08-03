# Keyboard interaction plan

> Viewer-specific sections below are retained only as historical design context.
> Recall has no internal media viewer: selection opens the side inspector,
> double-click and `Enter` open the original in the OS default application,
> `Shift+Enter` reveals it, and `Escape` clears selection.

## Product decisions

- Shortcuts are active only while the Recall window is focused. A system-wide shortcut for showing Recall is a separate feature.
- `Mod` means `Ctrl` on Windows and `Command` on macOS.
- Recall uses one selected media item in the first version. Multi-selection is deliberately deferred.
- Unmodified printable characters normally belong to search. A printable key that is also a bare shortcut uses a 150 ms cadence window: a second printable key converts both characters into search text, while silence executes the shortcut.
- Cadence never delays keys that have an unambiguous command meaning. Arrows, `Enter`, `Escape`, `Home`, `End`, `PageUp`, `PageDown`, function keys, and modified shortcuts respond immediately.
- A search is submitted explicitly with `Enter`. Typing only edits the draft because every submitted semantic query can involve a remote embedding request.
- `Mod+C` copies the selected original as a native file clipboard item, not merely as path text. It should be possible to paste the result into Explorer, Finder, an upload field, or another application that accepts files.
- Result cards use file-browser interaction: single click selects and shows the side inspector, while double-click and `Enter` open the original in the OS default application.
- Core shortcuts are fixed initially, but commands and bindings are stored separately so user customization can be added later.

## Target keyboard flow

The primary flow is:

1. Start typing while the workspace or a result card has focus. Recall focuses the search field and inserts the typed characters. If the first character is also a bare shortcut, Recall waits up to 150 ms for the second printable character before choosing search.
2. Press `Enter` to submit the semantic search.
3. Press `ArrowDown` to enter the results. The first result is selected when results arrive, and this first press transfers focus to it rather than skipping it.
4. Use the arrow keys to change the selected result.
5. Press `Mod+C` to copy the selected original file.
6. Paste into the destination application.

No mouse interaction is required. `Enter`, `Mod+Enter`, and `Shift+Enter` provide preview, open-original, and reveal-in-folder variants from the same selected result.

## Default shortcuts

### Search and workspace

| Shortcut | Command | Behavior |
| --- | --- | --- |
| Printable key without a bare binding | Type to search | Focus the search field and insert the character immediately. Does not run a search. |
| Printable key with a bare binding | Cadence shortcut | Wait 150 ms. Execute the shortcut after silence, or send it and a second printable key to search if that key arrives before the deadline. |
| `Mod+K` | Focus search | Focus the search field and select the complete draft so the next input replaces it. |
| `/` | Focus search | Same as `Mod+K` when focus is outside an editor. A slash can be typed normally once the search field is focused. |
| `Enter` in search | Submit search | Trim and submit the draft. Do nothing for an empty draft. |
| `ArrowDown` in search | Enter results | Focus the current logical selection, or the first result. If the draft has not been submitted, submit it first and enter the results when they arrive. |
| `ArrowUp` in search | Enter results from end | Focus the last result. If the draft has not been submitted, submit it first. |
| `Escape` in search | Revert, clear, or leave search | If the draft differs from the submitted query, restore the submitted query. Otherwise clear a non-empty query and its results. If search is already empty, return focus to the selected result when one exists. |
| `Mod+1` | All media | Select the All filter. |
| `Mod+2` | Images | Select the Image filter. |
| `Mod+3` | Videos | Select the Video filter. |
| `Mod+4` | Audio | Select the Audio filter. |
| `Mod+O` | Add folder | Open the existing native folder picker when setup is complete. |
| `Mod+,` | Settings | Open Settings. |
| `Mod+/` | Keyboard shortcuts | Open a shortcut reference dialog. |

The normal `Tab` and `Shift+Tab` order must remain intact. Recall must not turn `Tab` into grid navigation or search completion.

### Result selection and actions

| Shortcut | Command | Behavior |
| --- | --- | --- |
| `ArrowLeft` / `ArrowRight` | Previous/next column | Move within the current visual row without wrapping. |
| `ArrowUp` / `ArrowDown` | Previous/next row | Move to the nearest item in the adjacent visual row. `ArrowUp` from the first row returns focus to search. |
| `Home` / `End` | Row start/end | Select the first or last item in the current visual row. |
| `Mod+Home` / `Mod+End` | First/last result | Select the first or last visible item. |
| `PageUp` / `PageDown` | Previous/next page | Move approximately one viewport while preserving the current column when possible. |
| `Enter` | Open | Open the selected original in the OS default application. |
| `Space` | Inspect | Show the selected item in the side inspector. |
| `Mod+C` | Copy original file | Put the selected original on the native file clipboard. Editors retain their normal copy behavior. |
| `Mod+Shift+C` | Copy path | Put the selected original's absolute path on the text clipboard. |
| `Mod+Enter` | Open original | Open the selected original in its operating-system default application. |
| `Shift+Enter` | Reveal original | Select the original in Explorer or Finder. |
| `Escape` | Return to search | Focus search without changing the draft or submitted results. |

Selection does not wrap at grid edges. A move always scrolls the selected card fully into view with `scrollIntoView({ block: "nearest", inline: "nearest" })`.

Items whose originals are missing or unreadable can still be selected and previewed when a preview is available, but copy, open, reveal, and copy-path commands are disabled. The app reports the reason instead of silently doing nothing.

### Viewer

| Shortcut | Command | Behavior |
| --- | --- | --- |
| `Escape` | Close viewer | Return focus to the result that opened the viewer. |
| `ArrowLeft` / `ArrowRight` | Previous/next media | Navigate through the current visible item list. |
| `Mod+C` | Copy original file | Copy the item currently shown. |
| `Mod+Shift+C` | Copy path | Copy the current item's absolute path as text. |
| `Mod+Enter` | Open original | Open the current original in the default application. |
| `Shift+Enter` | Reveal original | Reveal the current original in Explorer or Finder. |
| `Space` | Play/pause | Toggle video or audio only when focus is on the viewer surface, not when a native media control or button has focus. |

Native video and audio controls own their keystrokes while focused. In particular, Recall must not turn their arrow keys into previous/next media commands.

### Dialogs

- `Escape` closes only the topmost dismissible dialog.
- `Tab` and `Shift+Tab` remain trapped within a modal.
- `Enter` activates the focused control or submits the focused form; there is no global dialog default that could accidentally remove a source.
- Mandatory initial setup cannot be dismissed with `Escape`.
- Workspace, search, result, and viewer commands are suspended while a settings or confirmation dialog is open.

Recall does not intercept operating-system lifecycle shortcuts such as `Alt+F4`, `Mod+Q`, or `Mod+W`.

## Input routing model

### Cadence-gated bare shortcuts

Cadence resolves only the narrow ambiguity between a bare printable shortcut and the first character of a search. The default decision window is 150 ms.

Suppose lowercase `l` is a bare shortcut in the current scope:

```text
t=0 ms    l pressed      hold l as a pending shortcut
t=91 ms   a pressed      cancel the shortcut, focus search, insert "la"
```

If no second printable key arrives:

```text
t=0 ms    l pressed      hold l as a pending shortcut
t=150 ms  deadline       execute the l shortcut
```

Once Recall sends the pending pair to the real search input, that input owns all subsequent typing normally. The cadence window is not restarted for every character in the query.

Classification is based on both key type and the active binding registry:

| Input | Classification | Delay |
| --- | --- | --- |
| Unmodified printable key with no bare binding | Search text | None |
| Unmodified printable key with a bare binding | Pending shortcut or search prefix | 150 ms maximum |
| Arrow, `Home`, `End`, `PageUp`, or `PageDown` | Navigation | None |
| `Enter`, `Escape`, `Space`, or a function key with a scoped command | Command | None |
| Exact modified binding such as `Mod+C` | Command | None |
| `Tab` / `Shift+Tab` | Native focus navigation | None |
| Native editor or media-control key | Owned by the focused control | None |

Only a second eligible unmodified printable key is evidence of search typing. Arrow keys and other commands must never wait for the cadence timer. If an immediate command arrives while a bare shortcut is pending, cancel the pending shortcut and execute the immediate command in the same event turn. `Escape` and `Backspace` cancel the pending shortcut without executing it.

The cadence setting is enabled by default at 150 ms. Settings may expose a toggle and a configurable window; disabling it makes all unmodified printable keys go directly to search and disables their bare bindings. `/` and `Mod+K` always focus search explicitly, which also supports a literal one-character query or a query whose first two characters are typed more slowly than the configured window.

This pattern has established precedents, although Recall combines them differently:

- [Vim and Neovim mappings](https://neovim.io/doc/user/map/#map-typing) hold an ambiguous mapping prefix until another key or `timeoutlen`; [the timeout is configurable](https://neovim.io/doc/user/options/#'timeoutlen').
- [Qt item-view keyboard search](https://doc.qt.io/qt-6/qabstractitemview.html#keyboardSearch) resets its accumulated search using `QApplication::keyboardInputInterval()`.
- [VS Code list type navigation](https://github.com/microsoft/vscode/blob/main/src/vs/base/browser/ui/list/listWidget.ts) accumulates printable input with an 800 ms clear timer and supports automatic or explicitly triggered modes.
- [Angular CDK `ListKeyManager`](https://github.com/angular/components/blob/main/src/cdk/a11y/key-manager/list-key-manager.ts) provides configurable type-ahead with a 200 ms default debounce.
- Windows File Explorer provides an [Automatically type into the Search Box](https://learn.microsoft.com/en-us/answers/questions/3232172/windows-explorer-search-options) option for typing that begins in a file view.

### State

The keyboard layer needs these explicit pieces of state:

```ts
type KeyboardScope =
  | "mandatory-setup"
  | "settings"
  | "confirmation"
  | "viewer"
  | "workspace";

type FocusZone = "editor" | "results" | "other";

interface KeyboardState {
  scope: KeyboardScope;
  focusZone: FocusZone;
  draftQuery: string;
  submittedQuery: string;
  selectedItemId: string | null;
  pendingResultFocus: "first" | "last" | null;
  pendingBareShortcut: {
    commandId: CommandId;
    key: string;
    scope: KeyboardScope;
    startedAt: number;
  } | null;
}
```

`draftQuery` is what the input displays. `submittedQuery` is the query currently represented by the results and is the only value that enables the search request. Keeping them separate prevents type-to-search from issuing an embedding request for every character.

`selectedItemId` is application state, not an inference from `document.activeElement`. This lets mouse selection, keyboard selection, viewer navigation, result refreshes, and copy actions agree about the current item.

Keep the timer handle in a ref rather than render state. A pending command records the scope in which it was created; the timeout revalidates that scope, current binding, focus ownership, and window activity before executing anything.

### Routing precedence

Install one window-level `keydown` listener in the capture phase and route every event in this order:

1. Return if another handler already called `preventDefault`.
2. Give the topmost modal scope first refusal. A confirmation dialog cannot leak a keypress into the workspace behind it.
3. If the event target is an input, textarea, select, content-editable element, or native media control, preserve native editing and playback. Only explicitly allowed app commands such as `Mod+K`, `Mod+,`, and scope-level `Escape` may run. Clipboard shortcuts always remain native in an editor.
4. If `Escape` or `Backspace` arrives while a bare shortcut is pending, cancel the pending shortcut, consume the event, and stop. The same key can perform its normal command on a subsequent press.
5. Match immediate commands in the active scope. This includes navigation, activation, cancellation, function-key, and modified shortcuts. Normalize `Mod` by platform and compare semantic keys through `event.key`, not physical key positions through `event.code`.
6. If an immediate command arrives while a bare shortcut is pending, cancel the pending shortcut and execute the immediate command without delay.
7. If a non-repeated second eligible printable key arrives within 150 ms of a pending bare shortcut, cancel the timer, focus search, and insert the pending and current characters in order.
8. If the current printable key has a bare binding, prevent its default behavior and create a pending shortcut.
9. Route any other eligible printable input to search immediately.
10. Otherwise leave the event untouched.

Only call `preventDefault` when Recall executes a command, creates a pending bare shortcut, or inserts text. Arrow keys may repeat for fast navigation; pending bare shortcuts, copy, open, reveal, dialog, and settings commands ignore `event.repeat`.

An eligible type-to-search event has all of these properties:

- The workspace is the active scope.
- The target is not editable and is not a native media control.
- The key represents printable input and is not `Dead`, `Process`, or `Unidentified`.
- `Meta`, `Ctrl`, and ordinary `Alt` are not held.
- `event.isComposing` is false.
- The event is not an app or operating-system shortcut.

Windows `AltGraph` must be treated as text input even though browsers may expose it as `Ctrl+Alt`. Use `event.getModifierState("AltGraph")` before shortcut matching so characters on international layouts are not mistaken for commands.

A printable `AltGraph` result goes directly to search and cannot start or resolve a cadence shortcut. While a bare shortcut is pending, a repeat of the same physical key is ignored rather than treated as a second typed character. Arrow-key repeats remain enabled and immediate.

### Type-to-search insertion

When an eligible printable key without a bare binding is pressed outside search:

1. Focus the search input.
2. Insert the exact `event.key` value at the end of `draftQuery`.
3. Update the controlled input state in the same event turn.
4. Place the caret after the inserted text in a layout effect.
5. Do not update `submittedQuery` until submission.

When a second printable character resolves a pending shortcut as search, perform the same steps but insert `pending.key + event.key` atomically. Clear the pending state before focusing search so the newly focused input cannot observe or replay either keyboard event.

The pending first character is intentionally not displayed during the 150 ms decision window. If the deadline wins, the shortcut executes and no query character is inserted. If a second printable key wins, both characters appear together. Use `performance.now()` or consistent event timestamps for deadline comparisons, and use fake timers to define boundary behavior deterministically in tests.

`Mod+K` and `/` select the whole draft; ordinary type-to-search appends. Users can therefore refine the current search by typing from the results, or replace it explicitly with the focus-search shortcut.

Do not synthesize characters for dead-key or IME composition. On those layouts, `Mod+K` or `/` focuses the real input and the browser owns `compositionstart`, `compositionupdate`, `beforeinput`, and `compositionend`. This is the reliable fallback and should be included in keyboard-help copy. Paste, cut, undo, selection, word movement, and screen-reader editing commands also remain native once the search input has focus.

### Search and focus transitions

- Submitting a new query clears the prior selection while loading.
- When results arrive, select the first result logically but keep focus in search. This provides a visible default without stealing focus while the user may still be typing.
- `ArrowDown` transfers focus to that logical selection. It does not move to the second result on the first press.
- If the user presses an arrow to enter results while `draftQuery !== submittedQuery`, submit first, set `pendingResultFocus`, and fulfill that focus request only if the same search completes successfully.
- If a selected ID still exists after a filter, catalog event, or refetch, retain it. Otherwise select the nearest surviving index, then fall back to the first item.
- Closing the viewer or a dialog restores focus to the element that opened it when that element still exists.
- Empty, loading, and error states never leave focus pointed at an unmounted card. Focus returns to search or the workspace heading.

## Responsive grid navigation

The current media grid uses CSS `auto-fill`, so the number of columns changes with window width. Do not hard-code a column count.

Use a `ResizeObserver` on the grid and derive the resolved column count from `getComputedStyle(grid).gridTemplateColumns`. Navigation then works with stable item indexes:

- Left and right move by one only when the destination is in the same row.
- Up and down move by the current column count.
- If the final row is incomplete, down chooses the nearest available card in that row.
- Page movement uses the grid's visible row height and viewport height, then chooses the nearest valid index in the same column.

Keep DOM order equal to visual order. Do not use CSS reordering because screen-reader, tab, and arrow order must agree.

Each card remains a native button inside a semantic list item. Use a roving `tabIndex`: the selected card is `0` and all other cards are `-1`. Apply a persistent selected style separately from `:focus-visible`, because the logical selection can remain visible while the search input has focus. A polite live region can announce `Selected {filename}, {position} of {count}` for keyboard-initiated moves, but should not repeat announcements during ordinary mouse movement or data refresh.

## Clipboard behavior

### File copy

The frontend must send only a catalog media ID to a new Rust command such as `copy_original_file`. Rust resolves and validates the absolute path through the catalog, checks that the original is available, and then writes the platform's native file-list clipboard representation:

- Windows: an `CF_HDROP` file list with copy semantics.
- macOS: file URL objects on `NSPasteboard`.

Do not implement the primary command as `navigator.clipboard.writeText(path)`. A text path cannot be pasted into destinations that expect an actual file. Do not accept an arbitrary frontend-supplied path in the Rust command.

The command should return the copied filename or a structured error. The UI shows a short `aria-live` status such as `Copied river.jpg` and a matching non-blocking toast. Clipboard data remains available after the viewer closes and after Recall loses focus.

### Path copy

`Mod+Shift+C` is a separate, explicit command that resolves the ID in Rust and writes the absolute path as plain text. Keeping this separate avoids unexpectedly exposing a personal filesystem path when the user asked to copy the file object.

### Failure cases

- Missing or unreadable originals: keep the selection and show `Original file is unavailable`.
- Clipboard busy or denied: show a retryable error and leave the previous clipboard contents unchanged when possible.
- Item disappears during the async command: reject by ID and do not copy a stale path.
- Repeated keydown: issue only one clipboard write per physical keypress.

The existing `open_original` and `reveal_original` commands already follow the desired ID-to-path boundary and can be reused by keyboard actions. The current `get_media_asset_path` command should not be used for file-copy clipboard behavior because it would move path resolution and native clipboard work into the WebView.

## Command architecture

Represent actions as semantic command IDs rather than scattering key comparisons across components:

```ts
type CommandId =
  | "search.focus"
  | "search.submit"
  | "search.clear"
  | "results.moveLeft"
  | "results.moveRight"
  | "results.moveUp"
  | "results.moveDown"
  | "item.preview"
  | "item.copyFile"
  | "item.copyPath"
  | "item.openOriginal"
  | "item.revealOriginal"
  | "viewer.close"
  | "settings.open"
  | "shortcuts.open";
```

A binding registry maps platform-specific key gestures to these IDs. A scope predicate determines whether each command is available, and command handlers receive the current selected media ID. The help dialog reads from the same registry so displayed bindings cannot drift from implemented bindings.

Every bare printable binding must opt into cadence explicitly, for example with `cadenceGated: true`. The registry must reject a bare printable binding that is neither cadence-gated nor confined to an editable control. Navigation and modified bindings never set this flag.

Suggested frontend modules:

```text
src/features/keyboard-shortcuts/
  bindings.ts
  command-types.ts
  keyboard-shortcuts-dialog.tsx
  use-keyboard-router.ts
  use-result-navigation.ts
```

Keep the router at the `HomePage` workspace boundary, where query, items, selection, viewer, settings, and confirmation state are all known. Components expose semantic callbacks and do not install competing global listeners.

## Implementation plan

### Phase 1: Selection and focus

1. Add `selectedItemId` and selection reconciliation to `HomePage`.
2. Change cards to single-click selection and double-click preview.
3. Add selected and `focus-visible` styles with sufficient contrast.
4. Implement roving `tabIndex`, focus restoration, scrolling, and responsive arrow navigation.
5. Keep viewer previous/next navigation based on the same visible `items` array and selected ID.

### Phase 2: Search routing

1. Split the existing `queryText` and `activeQuery` behavior into explicit draft and submitted-query semantics without changing the backend search API.
2. Add the scoped window keyboard router.
3. Implement `Mod+K`, `/`, printable-key forwarding, search submission, result-entry arrows, and layered `Escape` behavior.
4. Add the cadence state machine with a 150 ms default, scope revalidation, timer cleanup, and immediate-command bypass.
5. Add composition, AltGraph, editable-target, key-repeat, and stale async-result guards.

### Phase 3: Item commands

1. Wire preview, open, and reveal command IDs to the selected media ID.
2. Add Rust commands for native file copy and path-text copy, retaining the existing ID-to-catalog security boundary.
3. Add success and error toasts with an `aria-live` announcement.
4. Reuse the same handlers in the viewer and in any visible item action menu.

### Phase 4: Discovery and secondary commands

1. Add the `Mod+/` shortcut dialog generated from the binding registry.
2. Add the cadence-shortcuts toggle and decision-window setting, defaulting to 150 ms.
3. Add Settings, filter, and Add folder bindings.
4. Show the primary shortcut next to visible Copy, Open original, and Reveal actions where space permits.
5. Mirror essential shortcuts into a native application menu on macOS if the app gains one, while keeping the WebView router authoritative for context-sensitive result commands.

## Verification plan

### Automated frontend tests

- Typing from the workspace or a card focuses search and preserves the first character.
- Typing from an input, textarea, select, content-editable element, or media control remains native.
- `Mod+C` in search does not copy a media file; `Mod+C` on a selected card invokes the copy command once.
- Modifier shortcuts never leak their printable key into the query.
- `Enter` submits in search and previews in results.
- The first `ArrowDown` from search focuses the first selected result rather than skipping it.
- Directional movement respects visual rows at several mocked grid widths and does not wrap.
- Selection survives a refetch by ID and falls back predictably when an item disappears.
- Pending result focus is canceled when a newer query supersedes the request.
- Modal, viewer, media-control, and mandatory-setup scopes have the documented precedence.
- Escape closes only the topmost dismissible layer and restores focus.
- Dead, composing, AltGraph, repeated, and already-prevented events follow the routing rules.
- An unbound printable key enters search immediately.
- A bare shortcut executes once after 150 ms when no second printable key arrives.
- A second printable key before the deadline cancels the shortcut and inserts both characters into search in order.
- Arrow, activation, cancellation, function, and modified keys remain immediate even while a bare shortcut is pending.
- `Escape`, `Backspace`, scope changes, window blur, and unmount cancel pending shortcuts without stale execution.
- Disabling cadence routing sends every unmodified printable key directly to search.
- Copy, open, and reveal are disabled with a clear message for unavailable originals.

### Rust tests

- Clipboard commands reject unknown IDs and unavailable originals.
- Path resolution cannot escape the catalog entry selected by the ID.
- The Windows file-list encoder produces correctly terminated UTF-16 `CF_HDROP` data.
- Path-text copy preserves Unicode filenames.
- Clipboard failures return structured, non-secret errors and do not log personal paths.

### Manual platform checks

- Windows: copy from Recall and paste into Explorer, an email attachment target, and a browser upload target.
- macOS: copy from Recall and paste into Finder, an email attachment target, and a browser upload target.
- Verify filenames containing spaces, emoji, combining marks, and non-Latin characters.
- Verify keyboard-only use at narrow and wide window sizes and with 1, 2, and more than one full row of results.
- Verify an IME search after focusing with `Mod+K`.
- Verify screen-reader announcements and visible focus at 200% zoom.

## Acceptance criteria

- A user can type a query, submit it, navigate results, copy a file, preview it, open it, or reveal it without touching the mouse.
- Unambiguous search text and all navigation commands respond immediately. Only a printable key with a bare shortcut binding may wait, for at most 150 ms.
- When a second printable key resolves an ambiguous shortcut as typing, both characters reach search without being dropped or reordered.
- No app shortcut overrides native text editing, clipboard, media-control, dialog, or operating-system lifecycle behavior.
- The selected item is always visible, survives safe data refreshes, and is the same item used by every command.
- `Mod+C` produces a pasteable native file object on Windows and macOS.
- The keyboard-help UI and actual shortcuts come from one binding registry.

## Deferred work

- User-remappable bindings and conflict resolution.
- Multi-select, range select, and copying multiple files.
- A system-wide show/hide Recall shortcut.
- Multi-key command chords beyond the single cadence-gated prefix.
- A command palette.
- Linux-specific file clipboard formats.
