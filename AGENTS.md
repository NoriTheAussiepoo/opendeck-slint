# OpenDeck Development Guide

## Token Efficiency

Respond like smart caveman. Cut all filler, keep technical substance.

- Drop articles (a, an, the), filler (just, really, basically, actually).
- Drop pleasantries (sure, certainly, happy to).
- No hedging. Fragments fine. Short synonyms.
- Technical terms stay exact. Code blocks unchanged.
- Pattern: [thing] [action] [reason]. [next step].

## Architecture Overview

OpenDeck is a Rust desktop application for controlling Elgato Stream Deck devices. It's built with:

- **Backend**: Rust - device communication, plugin management, WebSocket/HTTP servers
- **UI**: Slint (`src-tauri/ui/*.slint`, fluent-dark style, software renderer with FemtoVG fallback). Tray-resident: closing the window destroys it; the process lives on in the tray.
- **Webview helper**: `opendeck-webview` (wry + tao) hosts HTML plugins and property inspectors in separate processes
- **Build Tool**: Cargo only (workspace in `src-tauri`)

### Core Architecture Pattern

OpenDeck acts as a **host application** that communicates with **plugins** (separate processes):

1. Plugins connect via WebSocket (port dynamically allocated, starting from 57116)
2. Static assets served via `tiny_http` webserver (port = WebSocket port + 2)
3. Plugin property inspectors (HTML/JS) run in `opendeck-webview` windows and use separate WebSocket connections
4. Device button presses/releases trigger events sent to plugins via WebSocket

Key data flow: `Device (elgato-streamdeck crate) → Rust event handlers → WebSocket → Plugin process`

## Project Structure

```
src-tauri/src/              # Rust backend
├── main.rs                 # Entry point, runtime, startup
├── gui.rs                  # Slint glue: window, tray, callbacks (UI thread)
├── ui.rs                   # UiEvent bus from backend to GUI
├── render.rs / display.rs  # Key image rendering (resvg/tiny-skia) and push to devices
├── webview_host.rs         # Spawns opendeck-webview for HTML plugins / property inspectors
├── elgato.rs               # Direct hardware communication (elgato-streamdeck crate)
├── plugins/                # Plugin lifecycle, WebSocket/HTTP servers
├── events/                 # Event routing (inbound/outbound/frontend)
├── store/                  # JSON file-based persistence (profiles, settings)
└── application_watcher.rs  # Auto-switch profiles based on active window

src-tauri/ui/               # Slint UI (app.slint entry, compiled by build.rs)
src-tauri/webview/          # opendeck-webview helper crate (wry), shim.js injected into pages
static/                     # Embedded images, encoder layouts, bundled fonts
scripts/                    # Packaging scripts (dist/ output)

plugins/com.amansprojects.starterpack.sdPlugin/  # Plugin with basic actions
├── assets/manifest.json                         # Plugin metadata
├── assets/propertyInspector/                    # HTML UIs for action settings
└── src/                                         # Rust plugin using openaction crate
```

## Key Conventions

### Type Synchronization

Slint structs in `src-tauri/ui/*.slint` are filled from Rust structs in `src-tauri/src/shared.rs` by `gui.rs`. Changes to shared structs usually need a matching change in `gui.rs` conversions.

### Context System

A `Context` identifies a button/encoder position:

```rust
struct Context {
    device: String,    // Device vendor prefix and serial number
    profile: String,   // Profile name
    controller: String, // "Keypad" or "Encoder"
    position: u8,      // Key index or encoder number
}
```

An `ActionContext` extends this with an action instance index for nested actions (e.g., multi-actions).

### State Management

- **Backend**:
  - `DEVICES` (DashMap): Thread-safe device registry, keyed by device ID
  - `CATEGORIES` (RwLock): Plugin actions organized by category for UI
  - `Store<T>`: Generic JSON persistence with file locking, backup, and atomic writes
  - Profile locks: Use `acquire_locks()` (read) or `acquire_locks_mut()` (write) before accessing profiles
- **UI**:
  - `gui.rs` thread-local `STATE` holds selection (device, profile, slot), copied context, catalogue state
  - Backend → UI via `ui::emit(UiEvent)`; UI → backend via Slint callbacks wired in `gui::wire()`, async work on the tokio runtime (`crate::runtime()`)
- **Persistence**: JSON files in config dir (see `store/mod.rs`), with `.temp` and `.bak` for crash recovery

### Plugin Communication

- **WebSocket protocol**: Plugins/PIs connect to `127.0.0.1:PORT_BASE`, send JSON messages with `event` field
- **Message routing**: `inbound::InboundEventType` enum handles all incoming events, `outbound::` modules send to plugins
- **Outbound event types**: `willAppear`, `keyDown`, `keyUp`, `dialRotate`, etc. (Stream Deck SDK compatible)
- **Authentication**: Context validation ensures plugins can only access their own action instances
- **Plugin manifests** (`manifest.json`: Stream Deck SDK format + extensions):
  - `CodePathLin`: Linux binary path
  - `CodePaths`: Map of Rust target triples to binaries
  - Platform overrides: `manifest.{os}.json` files merged via `json-patch`
- **Property inspectors**: Communicate with plugins via `sendToPlugin`/`sendToPropertyInspector`

### Cross-Platform Considerations

- **Wine support**: Plugins compiled for Windows can run on Linux/macOS via Wine (spawned as child processes)
- **Device access**: Linux requires udev rules (`40-streamdeck.rules`), installed automatically with .deb/.rpm
- **Flatpak**: Special handling for paths (`is_flatpak()` checks), Wine must be installed natively

## Common Patterns

### Adding a New UI Action

1. Declare the callback in the `Backend` global in `src-tauri/ui/*.slint`
2. Implement the handler in `src-tauri/src/events/frontend/` if it touches backend state
3. Connect it in `gui::wire()` (use `run_task` for async work; errors surface as notices)

### Profile Management

Profiles are device-specific JSON files in `<config_dir>/<device_id>/<profile_name>.json`:

```rust
// Read profile
let locks = crate::store::profiles::acquire_locks().await;
let profile = locks.profile_stores.get_profile_store(&device, "Default")?;

// Modify profile
let mut locks = crate::store::profiles::acquire_locks_mut().await;
let slot = crate::store::profiles::get_slot_mut(&context, &mut locks).await?;
*slot = Some(new_instance);
crate::store::profiles::save_profile(&device.id, &mut locks).await?;
```

Auto-switching: `application_watcher.rs` polls active window every 250ms, switches profile and emits `UiEvent::ProfileSwitched`.

### Event Flow Examples

**Button press**: `elgato.rs` → `outbound::keypad::key_down()` → WebSocket → Plugin's `key_down` handler
**Set image**: Plugin sends `setImage` → `inbound::states::set_image()` → `elgato::update_image()` → Device hardware
**Property inspector**: User edits in iframe → `sendToPlugin` → Plugin updates → `setSettings` → Profile saved

## Integration Points

### External Dependencies

- `elgato-streamdeck`: Async hardware communication via HID, image format conversion for different device types
- `slint`: UI toolkit (winit backend, software renderer, system tray)
- `wry`/`tao`: webview helper; `rfd`: file dialogs; `interprocess`: single instance + argv forwarding (deep links)
- `tokio-tungstenite`: WebSocket server for plugin communication
- `tiny_http`: Static file server for plugin assets (icons, property inspectors)
- `Deno` 2.9.0+: Default system runtime for `.js`, `.mjs`, `.cjs`, and `.ts` plugins. Bun 1.1.0+ and Node.js 20.0.0+ are selectable in Settings. `OPENDECK_JS_RUNTIME=deno|bun|node` overrides the setting. Flatpak runs the selected runtime on the host.
- `image`: Image loading/manipulation, format conversion for device displays
- `enigo`: Keyboard/mouse input simulation (starter pack plugin)
- `active-win-pos-rs`: Detect focused application for profile switching (polls every 250ms)
- `sysinfo`: Process monitoring for ApplicationsToMonitor feature

### WebSocket Protocol

Port allocation: `PORT_BASE` (WebSocket), `PORT_BASE + 2` (HTTP static files)

- Dynamic port selection: Tries ports starting at 57116 until both WebSocket and HTTP ports are available
- Registration: Plugins send `RegisterEvent::RegisterPlugin { uuid }`, property inspectors send `RegisterPropertyInspector`
- Message queuing: `PLUGIN_QUEUES` buffers messages until plugin connects
- Separate socket collections: `PLUGIN_SOCKETS` and `PROPERTY_INSPECTOR_SOCKETS` (HashMap of uuid → WebSocket sink)
- Plugin lifecycle: Socket registered → messages processed → socket removed on disconnect

### File Locations

```
Config: ~/.config/opendeck/ (Linux) / ~/Library/Application Support/opendeck/ (macOS)
Logs:   ~/.local/share/opendeck/logs/ (Linux) / ~/Library/Logs/opendeck/ (macOS)
Plugins: <config_dir>/plugins/
```

Flatpak uses different paths with `~/.var/app/me.amankhanna.opendeck/` prefix.

## Testing & Debugging

- Run from terminal to see live logs: `cd src-tauri && cargo run`
- Windows user install: `just install` (release build → `%LOCALAPPDATA%\Programs\OpenDeck Slint`, stops and restarts running copy). Other recipes: `just --list`
- Plugin logs: Check `<log_dir>/plugins/<uuid>.log` (stdout/stderr captured from plugin processes)
- Debug logging: Uses Rust `log` crate (`log::debug!`)
- Property inspectors / HTML plugins: enable plugin debug mode to open devtools in `opendeck-webview`
