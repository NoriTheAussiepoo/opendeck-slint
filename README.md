# OpenDeck

Linux software for your Elgato Stream Deck

![Main menu](.github/readme/mainmenu.png)
[More screenshots](#showcase)

OpenDeck is a desktop application for using stream controller devices like the Elgato Stream Deck on Linux, Windows, and macOS. OpenDeck supports plugins made for the original Stream Deck SDK, allowing many plugins made for the Elgato software ecosystem to be used, or the [OpenAction](https://openaction.amankhanna.me/) API.

Only Elgato hardware is officially supported, but plugins are available for support for other hardware vendors.

> [!TIP]
> No Stream Deck in front of you? Use OpenDeck with [Tacto](https://tacto.live/) to turn any smartphone into one!

If you would like to support development of OpenDeck, consider sponsoring me on [GitHub Sponsors](https://github.com/sponsors/nekename), [Ko-fi](https://ko-fi.com/nekename) or [Liberapay](https://liberapay.com/nekename)! Considering that the power of your Stream Deck comes from the software you use with it, just $5 (only 2.5% of the cost of a Stream Deck+) goes a long way.

Special thanks go to the developers of [Slint](https://slint.dev/), [wry](https://github.com/tauri-apps/wry), the [elgato-streamdeck](https://github.com/OpenActionAPI/rust-elgato-streamdeck) Rust library, and [Phosphor Icons](https://phosphoricons.com/).

### Why use OpenDeck?

- **Stream Deck plugins**: OpenDeck supports the majority of the Stream Deck plugins that users of the Elgato ecosystem are already familiar with, unlike other third-party softwares which are much more limited (e.g. streamdeck-ui, StreamController, Boatswain etc).
- **Cross-platform**: OpenDeck supports Linux alongside Windows and macOS. macOS users also benefit from switching from the first-party Elgato software as OpenDeck can run plugins only built for Windows on Linux and macOS thanks to Wine. Additionally, profile files are easily moveable between platforms with no changes to them necessary.
- **Feature-packed**: From Multi Actions and Toggle Actions to switching profiles when you switch apps and brightness control, OpenDeck has all the features you'd expect from stream controller software.
- **Open source**: OpenDeck source code is licensed under the GNU General Public License, allowing anyone to view it and improve it for feature, stability, privacy or security reasons. [Most plugins are open-source, too.](https://marketplace.rivul.us/)
- **Written in Rust**: The Rust programming language, which OpenDeck is built with, is known for its performance, safety and resulting code quality.

## Installation

### JavaScript and TypeScript plugins

The Slint fork uses [Deno](https://docs.deno.com/runtime/getting_started/installation/) 2.9.0 or later by default for `.js`, `.mjs`, `.cjs`, and `.ts` plugins. OpenDeck looks for Deno on PATH and in `~/.deno/bin`. If Deno is unavailable or too old, OpenDeck opens a notice with the official installation guide.

Select **Deno**, **Bun** (1.1.0 or later), or **Node.js** (20.0.0 or later) under **Settings → Advanced → JavaScript plugin runtime** and restart OpenDeck. Existing runtime settings carry over. `OPENDECK_JS_RUNTIME=deno`, `OPENDECK_JS_RUNTIME=bun`, or `OPENDECK_JS_RUNTIME=node` takes precedence over Settings.

When Bun is selected, OpenDeck also checks `~/.bun/bin` and can run the official per-user installer after confirmation. Flatpak launches the selected runtime on the host.

### Linux

> [!TIP]
> If you're using a Debian, Ubuntu, Fedora, Fedora Atomic, openSUSE or Arch-based distribution, you can try the automated installation script:
>
> ```bash
> curl -sSL https://raw.githubusercontent.com/nekename/OpenDeck/main/install_opendeck.sh | bash
> ```
>
> The script installs upstream OpenDeck from a released .deb or .rpm file, the AUR, or Flathub and installs the udev subsystem rules. It can also install Wine and Node.js for those packages. To enable the optional Bun installer for the Slint fork, run this repository's `install_opendeck.sh` with `OPENDECK_INSTALL_BUN=1`.

- Download the latest release from [GitHub Releases](https://github.com/nekename/OpenDeck/releases/latest).
  - You should avoid AppImage releases of OpenDeck as they tend to have problems (you should also just avoid AppImages in general).
  - For users of Arch-based distributions, there is the `opendeck` package in the `extra` repo for the latest release, as well as the `opendeck-git` AUR package for the latest commit on the `main` branch of this repository.
- Install OpenDeck using your package manager of choice.
- Install the appropriate udev subsystem rules from [here](https://raw.githubusercontent.com/OpenActionAPI/rust-elgato-streamdeck/main/40-streamdeck.rules):
  - If you're using a `.deb` or `.rpm` release artifact, this file should be installed automatically.
  - Otherwise, download and copy it to the correct location with `sudo cp 40-streamdeck.rules /etc/udev/rules.d/`.
  - In both cases, you will need to reload your udev subsystem rules with `sudo udevadm control --reload-rules && sudo udevadm trigger`.
- If you intend to use some compiled plugins that are not compiled for Linux, you will need to have [Wine](https://www.winehq.org/) installed on your system. Some plugins may also depend on Wine Mono (which is sometimes, but not always included, in your distro's packaging of Wine).

> [!NOTE]
> If Flatpak is your only option, OpenDeck is [available from Flathub](https://flathub.org/apps/me.amankhanna.opendeck). Install the udev subsystem rules as described above. Install Wine and your JavaScript runtime on the host if your plugins require them.

### Windows

- Download the latest release (`.exe` or `.msi`) from [GitHub Releases](https://github.com/nekename/OpenDeck/releases/latest).
- Double-click the downloaded file to run the installer.

### macOS

- Download the latest release from [GitHub Releases](https://github.com/nekename/OpenDeck/releases/latest).
- If you downloaded a `.dmg`, open the downloaded disk image and drag the application inside into your Applications folder; otherwise, extract the `.tar.gz` to your Applications folder.
- Open the installed application. Note: if you receive a warning about OpenDeck being distributed by an unknown developer, _right-click the app in Finder and then click Open_ to suppress the warning.
- If you intend to use plugins that are only compiled for Windows, you will need to have [Wine](https://www.winehq.org/) installed on your system.

## Support

### How do I...?

To edit an action's settings, left-click on it to display its _property inspector_. To remove an action, right-click on it and choose "Delete" from the context menu.

To edit an action's appearance, right-click on it and select "Edit" from the context menu. You can then customise the image and text for each of its states. Left-click on the image to choose an image from your filesystem or right-click on the image to reset it to the plugin-provided default.

To select another device, or to switch profiles, use the dropdowns in the top right corner. You can organise profiles into folders by prefixing the profile name with the folder name and a forward slash. You can also configure automatically switching to a profile when a specific application's window is active.

To change other options, open Settings. From here, you can also view information about your version of OpenDeck or open the configuration and log directories. To add or remove plugins, visit the Plugins tab.

### Troubleshooting

- Ensure you are running the latest version of OpenDeck, as well as recent versions of related software (e.g. Spotify or OBS).
- Check the [FAQ](https://github.com/nekename/OpenDeck/wiki/0.-FAQ) and [GitHub Issues](https://github.com/nekename/OpenDeck/issues) to see if there's a fix for your problem already.
- Check the OpenDeck log file for any important messages. This file should be included with any support request.
  - You can also run OpenDeck from the terminal to see the logs directly if it's easier than finding the log file or if the log file is empty or missing details.
  - For issues with plugins, you can also check the plugin's logs (in the same folder, sometimes as well as a file named `plugin.log` or similar in the plugin's own folder).
  - The log directory can be opened from the settings page of OpenDeck, or alternatively located manually at the paths below:
    - Linux: `~/.local/share/opendeck/logs/`
    - Flatpak: `~/.var/app/me.amankhanna.opendeck/data/opendeck/logs/`
    - Windows: `%appdata%\opendeck\logs\`
    - macOS: `~/Library/Logs/opendeck/`
- When trying to run compiled plugins built for Windows on Linux or macOS, please ensure you have the latest version of Wine (and Wine Mono) installed on your system.
- If your device isn't showing up, ensure you have the correct permissions to access it (e.g. on Linux, installing udev subsystem rules and restarting your system), and that you have restarted OpenDeck since connecting it.

### Support forums

- [Discord](https://discord.gg/26Nf8rHvaj)
- [Matrix](https://matrix.to/#/#opendeck:matrix.org)
- [GitHub Issues](https://github.com/nekename/OpenDeck/issues)

### Building from source / contributing

> [!TIP]
> The development guide for agents present in [AGENTS.md](AGENTS.md) also serves as a useful introduction to the codebase for humans.

OpenDeck is a Rust workspace in `src-tauri` with a [Slint](https://slint.dev/) UI (`src-tauri/ui`) and a small `opendeck-webview` helper (`src-tauri/webview`) that hosts HTML plugins and property inspectors. You need a stable Rust toolchain. On Linux, you also need the development packages for `libudev`, `libdbus`, `webkit2gtk-4.1`, `gtk3`, `libxkbcommon` and `fontconfig`. On Windows, the WebView2 runtime must be installed (it ships with Windows 11).

```sh
cd src-tauri
cargo run              # debug build of opendeck and opendeck-webview
cargo build --release  # release build
```

Set `OPENDECK_SKIP_BUILTIN_PLUGINS=1` to skip building the bundled starter pack plugin. To produce a distributable bundle, run `scripts/package.ps1` (Windows) or `scripts/package.sh` (Linux), which place the archive in `dist/`.

With [just](https://just.systems/) installed, `just install` builds a release and installs it to `%LOCALAPPDATA%\Programs\OpenDeck Slint` on Windows, restarting OpenDeck if it is open. Run `just` to list the other recipes.

Before each commit, please ensure that all of the following are completed:

1. Rust code has been linted using `cargo clippy` and it discovers no violations
2. Rust code has been formatted using `cargo fmt`

When submitting contributions, please adhere to the [Conventional Commits specification](https://conventionalcommits.org/) for commit messages. You will also need to [sign your commits](https://docs.github.com/en/authentication/managing-commit-signature-verification/signing-commits). Feel free to reach out on the support channels above for guidance when contributing!

OpenDeck is licensed under the GNU General Public License version 3.0 or later. For more details, see the LICENSE.md file.

## Showcase

![Main menu](.github/readme/mainmenu.png)
![Multi action](.github/readme/multiaction.png)
![Plugins](.github/readme/plugins.png)
![Profiles](.github/readme/profiles.png)
