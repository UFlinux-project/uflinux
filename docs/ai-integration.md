# UFlinux AI integration

The Rust workspace under `settings` separates preferences and wire types in
`uflinux-ai-client` from the worker implementation in `uflinux-ai`. Rig, Turso,
Vulkan and MCP are linked only into the worker. The desktop and Files use the
session bus. No AI daemon is registered for automatic activation.

## Lifecycle

AI defaults to disabled when no preferences exist. Setup is available in
Settings only. The graphical and terminal installers and first boot skip
the controls and review row. Existing preferences still take precedence.

* `org.uflinux.Settings1` exposes `GetAIState() → (sb)`. Values are
  `disabled`, `unconfigured` and `ready`. The boolean reports whether the
  user has also enabled search on selected folders. Settings calls
  `ReloadAI()` after updating preferences and subscribers receive
  `AIChanged(sb)`.
* A user request starts `/usr/libexec/uflinux-ai-service` only for a valid
  enabled profile. The worker takes a session lock, checks the screen lock,
  and exits on a profile change or screen lock. An interactive worker exits after 60 seconds of inactivity. A standalone refresh exits after five idle seconds.
  The Vulkan child uses a Unix socket under the session runtime directory.
  It is unloaded on model switch, memory pressure or 30 seconds idle.
* Settings writes a private `$XDG_CONFIG_HOME/uflinux/ai.json`. Credentials
  live in Secret Service under a random identifier. The installer seals the
  provider key using age and the account password. The target runs the import
  as the owner in a private bus session and writes the credential to the login
  keyring. Local installs download and test on the target.
* Turso stores vectors in `$XDG_DATA_HOME/uflinux/ai/library.db`. Files are
  checked against the approved paths and file stamp again before display.
  New profiles and missing history preferences save completed turns by default.
  Explicit opt-outs stay off. Conversation UUIDs isolate history. A matching
  legacy transcript migrates into one conversation. Only the current thread
  supplies context, bounded to six recent pairs and a byte budget. The sidebar
  searches titles and messages locally, fetches 30 conversations at a time
  and renders pages of 20 exchanges. Browsing does not load a model or unlock
  the keyring. Replaying a reply never recreates approval controls.
  Image inputs are decoded and re-encoded as thumbnails. The Files extractor
  reads a single inherited file descriptor for PDF, ODT and DOCX.

## Session protocol

`org.uflinux.AI1` at `/org/uflinux/AI` accepts `Request(s) → s`. Both
strings contain JSON. Calls require an installed client. Desktop and Files
may only search. Settings owns chat, confirmations and management.

| Method field | Request fields | Result |
| --- | --- | --- |
| search | text, optional absolute scope, page, page_size | Files search reply |
| refresh | none | Number of changed files |
| chat | id, conversation, text, search_files, temporary history | Answer and source references |
| list-chats, search-chats | optional query and before sequence | Summaries and matching excerpts |
| get-chat | conversation, optional before message ID | Completed exchanges |
| rename-chat | conversation, title | Acknowledgement |
| delete-chat | conversation | Acknowledgement |
| check-source | source | Current file and permission check |
| resolve | id, sequence, approved | Acknowledgement |
| cancel | id | Acknowledgement |
| history | none | Saved pairs when enabled |
| clear-history, shutdown | none | Acknowledgement |

The unicast signal `Event(ss)` carries the request ID and a JSON object with
`text`, `activity` or `confirm` and `sequence`. Only the initiating connection
can approve the pending sequence. Approval expires after 90 seconds.
The coordinator delegates to specialist Rig agents. When a request already
specifies an operation, the coordinator can call the same MCP server
directly. Both paths use the same permission checks. The coordinator advertises the operations from each MCP server's schema.
The **Tools** dialog and worker share the static registry in
`settings/ai-client/src/tools.rs`. Opening it does not start inference.

### File retrieval

The agent can request `files semantic-search`. The composer can force a
lookup for one message before chat inference. Both routes use the approved
index and reuse one result per turn. They verify the profile, file stamp,
type permissions and approved path before quoting a matching chunk.
Saved references omit document excerpts. Answers may still quote the source.
A local query switches the Vulkan process to Qwen, then restores Spark.
History and indexed files use separate tables. Changing the embedding space
invalidates vectors independently of chat history.

### Agent loop

Each chat request owns a bounded loop. A coordinator pass executes one model
decision with Rig, including any tool batch, then resumes from Rig's committed
history with the final tool-result message as the next input. The assistant
can finish immediately, inspect another result, correct invalid arguments or
ask the user for missing information. A prepared CPU or display report does
not terminate the loop before other tasks can run. In Local mode, earlier
tool payloads are shortened first to fit a 4,608-byte observation allowance.
Tool-call IDs and results stay paired. This working state expires with the request.

The coordinator and specialists share a ten-operation limit. The coordinator
also limits itself to ten tool-enabled decisions. Two consecutive decisions
without a successful operation or exhausting the budget trigger a final
summary with tools disabled. Identical read requests are blocked until a
change is accepted. A repeated change with the same arguments is blocked
throughout the turn, including after an ambiguous failure. A denial ends the
turn. Cancellation takes priority over further inference. Neither rolls back
previously accepted requests.

The unicast events `activity`, `confirm` and `outcome` share a one-based
`step` number. The approval still requires the request ID, owning connection
and one-time sequence. A `phase` event resets streamed text between decisions.
Only tool names, operations and outcomes appear in the activity list. The
worker checks supported audio, appearance, capture, brightness, Bluetooth and
power settings against fresh cached state after an accepted write. It reports
`verified` or `unverified` without sharing a new snapshot. Other operations
report `read`, `proposed`, `accepted`, `failed` or `denied` as applicable.
A failed check stops the run before the next operation and returns a fixed
warning. Display proposals hand control back to the user and end the turn.
Display changes still require the native preview and Keep workflow.

### Tool coverage

Only selected fields from Settings reach the model. The worker refreshes
printing and Remote Desktop status before reading those lazy pages.

| MCP domain | Examples and boundaries |
| --- | --- |
| files | Find, read, reveal, create, copy, rename, move and trash within approved roots. Creation never replaces an existing file. |
| settings | Open any of the 21 Settings pages or four quick panels, inspect selected state, propose display modes, adjust brightness, text size, idle timers and power profile. |
| audio | Inspect devices, select defaults, adjust output and microphone levels, mute and balance. |
| appearance | Choose desktop layout, color scheme, approved wallpaper, previews and tiling preferences. |
| pointing | Inspect and edit supported mouse, touchpad, trackpoint and trackball preferences. |
| network | Inspect connections, scan, connect saved networks, paired Bluetooth devices and configured VPN tunnels. Pairing and secrets stay in Settings. |
| capture | Open Screen Capture, take a screenshot, control recording and update preferences. No captured content is returned. |
| printing | Check queues and service state, select the default printer, send a test page, open the scanner and request service changes. |
| remote-desktop | Check service status and request start, stop, enable or disable. Certificates and credentials stay in Settings. |
| desktop | Search system launchers, launch an app, create a shortcut, inspect windows without their titles, manage windows and workspaces, open shell surfaces. |
| software | Inspect package state, request refresh and single APK or system Flatpak transactions through Software. Install requests use official sources. |
| diagnostics | Inspect CPU, GPU, memory, uptime, filesystem usage, battery and temperatures. Open System Information, Mission Center or Disks. |
| docs | Search and read docs.uflinux.org. |
| browser | Open the browser and request a per-tab grant for reading or navigating a regular tab. Requires the UFlinux browser bridge. |

The catalog lists supported operations. Their availability depends on the
installed packages, hardware, current session and normal system authorization.
There is no general GUI automation or privileged command interface.


The read-only Settings operation `display-modes` uses the session display
snapshot. It groups refresh rates by resolution for each output, omits serial
numbers and scale lists, and distinguishes disabled outputs. For standalone
lookups the chat renders the tool's Markdown directly. The optional `value`
can be `current` for the active modes or `analyze` when the model needs
the data for a more complex answer. External providers still require
confirmation before receiving Settings data.

The Settings operation `propose-resolution` supplies an optional mode and
connector to chat. It does not read the display configuration or apply changes.
After a proposal or a display lookup, **Change resolution…** opens the native
mode picker. The picker reads the current Settings snapshot locally and lists
advertised modes for enabled displays. It checks the snapshot again before
**Preview** and uses the ordinary Settings display transaction. **Keep settings**
saves the change. **Revert** or a 15-second timeout restores the old layout.
The agent has no tool for confirming a display preview.

MCP servers use
private in-process streams. There is no shell tool. The browser checks the
worker and chat bus owners and obtains a separate grant from its own tab
chooser. Each change still requires confirmation in chat.

## Reply presentation

The chat stores provider output as plain Markdown. Settings uses pulldown-cmark
events and native GTK widgets for completed and restored replies. Streaming
updates are coalesced at 100 ms. GtkSourceView highlights fenced code on
completion. The UI escapes model HTML, ignores remote images and only makes
HTTP and HTTPS links actionable. Approval dialogs always use literal text.

### Visual answers

Ordinary chat can combine tools and visual answers. A prompt starting with
`/visual ` uses a separate Rig agent without delegation or chat history. The
example prompts in **Tools → Visual answers** use this mode. The reply
still follows the current provider and history retention preferences.

The coordinator can request a native card with a Markdown fence. Use
`uf-bars` for amounts, `uf-share` for parts of one total, `uf-trend` for an
ordered series, `uf-facts` for label and value pairs and `uf-steps` for a
guide with expandable descriptions. A bar chart might look like this in
the stored Markdown.

````markdown
```uf-bars
Travel time (minutes)
Walking | 30
Cycling | 12
Driving | 18
```
````

The parser in `settings/ai-client/src/visual.rs` accepts a plain title
and up to 12 rows, or six slices for a donut. Charts require numeric
values with a common unit. A trend uses evenly spaced points and scales
from its minimum to its maximum. Percent bars use 100 as their upper
bound when all values are between 0 and 100. Other bars scale from zero
to the largest value.

The GTK renderer accepts up to four complete cards per reply and uses
the same parser for restored history. Incomplete, invalid or excess blocks
remain readable as code. The widgets have no tool access, network fetches
or refresh timers. Copying, inspecting values and expanding instructions
are local UI operations. Only the worker can initiate an approval request.

## Provider and build checks

Cloud chat uses Rig provider configurations. A harmless tool call tests
tool support at setup. A model that only passes the streamed text test uses
plain chat. An independent embedding connection gets its own credential.
The credential bundle is held in Secret Service or sealed for owner import.
The [ChatGPT sign-in flow](https://developers.openai.com/siwc/token-sharing-open-source/sign-in)
uses a loopback callback, PKCE and verified identity tokens. It lists account
models and streams [public Responses requests](https://developers.openai.com/siwc/token-sharing-open-source/models-and-inference)
with storage disabled. **OpenAI** uses an API key. [Voyage AI](https://docs.voyageai.com/reference/multimodal-embeddings-api)
is available as a multimodal search provider.

The Gemini defaults follow [Google’s model replacement guide](https://aistudio.google.com/docs/deprecations) and [multimodal embeddings API](https://ai.google.dev/gemini-api/docs/embeddings).
The OpenRouter adapter uses its [embedding content format](https://openrouter.ai/docs/api_reference/embeddings).
The model names are editable so that accounts with a different catalog can test their own deployments.

Remote uses `POST /chat/completions` and `POST /embeddings` under the selected
bases. Text uses `input`. Image requests use a user message with an
`image_url` content part and a JPEG data URL. Both return
`data[0].embedding`. Setup checks a completion, matching dimensions and
relative text/image similarity for two color samples on Remote and Local.

The optional `uflinux-ai-local` APK builds pinned llama.cpp with a guard
rejecting non-Vulkan inference graph nodes. The probe checks for a Vulkan
1.2 loader, a GPU compute queue, 16-bit storage buffer access and 4 GiB
of device-local memory. Integrated GPUs also need 4 GiB of unused budget.
llama.cpp selects the shader path, including cooperative matrices when
supported. The wizard tests both models before saving a local profile.

The wizard obtains the model
files separately using immutable revisions, byte counts and SHA-256 values
in `settings/ai/models.json`. Interrupted downloads can resume. These files
stay out of the installation image. The model loader uses the normal
filesystem page cache.

Run the following checks on Alpine with the workspace build dependencies.

```sh
python3 scripts/check.py
cd settings
cargo test --locked -p uflinux-ai-client -p uflinux-ai
cargo check --locked --workspace --all-targets
```

With the local package and models installed on a supported GPU, run
`cargo test --locked -p uflinux-ai --lib local_models -- --ignored`. This
loads Spark, switches to Qwen, and matches text against two generated images.
In a running UFlinux desktop with Local configured, run
`cargo test --locked -p uflinux-ai --test monitor -- --ignored`
to exercise English and Czech monitor queries against the session bus.

For an integration check, select a temporary folder with two unrelated text
files and one hidden file. Check ranking, remove a file, and repeat the query.
Ask chat to copy a file, deny it and verify that no copy was created. Repeat
with approval. Check that sharing a browser tab expires on navigation. Disable
AI while a model is loaded and check that both processes exit and the buttons
disappear. Use a disposable user for installation and keyring tests.
