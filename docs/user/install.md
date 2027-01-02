# Installing SaveSlot

Download the archive for your system from the [Releases](https://github.com/ProjectRojava/SaveSlot/releases) page and check it against `SHA256SUMS`:

```bash
sha256sum -c SHA256SUMS --ignore-missing        # Linux
shasum -a 256 -c SHA256SUMS --ignore-missing    # macOS
```
```powershell
Get-FileHash .\saveslot-<version>-windows-x86_64.zip -Algorithm SHA256   # Windows: compare with SHA256SUMS
```

**These builds are not code-signed** (planned for a later version), so your OS will warn the first time.

## Requirements

| OS | Minimum |
|---|---|
| macOS | 15 or newer |
| Windows | 10 or newer |
| Linux | a working **Vulkan** driver (Mesa for Intel/AMD, the proprietary driver for NVIDIA) plus the X11 or Wayland libraries listed below |

Without Vulkan SaveSlot cannot open its window. Some virtual machines and remote desktops have no GPU; run `vulkaninfo` to check, and see [troubleshooting](troubleshooting.md).

## Linux

`.deb` (Debian, Ubuntu): `sudo apt install ./saveslot_<version>_amd64.deb` (or `arm64`); it installs the menu entry and icon and pulls in the libraries.

`.tar.gz` (any distribution): extract and run `./saveslot`. You need `libvulkan1`, `libxkbcommon0`, `libxkbcommon-x11-0`, `libfontconfig1`, `libfreetype6` and the Wayland and X11/XCB client libraries. To get a menu entry, copy `saveslot.desktop` to `~/.local/share/applications/` and the icons to `~/.local/share/icons/hicolor/<size>/apps/`.

## macOS

Open the `.dmg` and drag `SaveSlot` to Applications (or unpack the `.tar.gz` and move `SaveSlot.app` there; releases before 0.11 have only the `.tar.gz`). The app is not signed by a registered developer or notarised, so macOS blocks its first start. Try to open it once, then go to **System Settings → Privacy & Security** and choose **Open Anyway**. Or remove the quarantine flag once:

```bash
xattr -dr com.apple.quarantine /Applications/SaveSlot.app
```

**0.8.0 says "SaveSlot is damaged and can't be opened".** You have a copy downloaded before 23 December 2026, when the app bundle was not signed as a whole. Download it again, or use the command above (**Open Anyway** is not offered for that copy).

Apple Silicon and Intel have separate downloads (`macos-aarch64`, `macos-x86_64`).

## Windows

Unzip and run `saveslot.exe`. SmartScreen may show "Windows protected your PC": choose **More info → Run anyway**. There is no installer yet.

## Where SaveSlot keeps its files

| | Linux | macOS | Windows |
|---|---|---|---|
| Settings, connections, window state (macOS and Windows paths follow the platform conventions) | `~/.config/saveslot/` | `~/Library/Application Support/dev.saveslot.SaveSlot/` | `%APPDATA%\saveslot\SaveSlot\config\` |
| History, logs, crash reports | `~/.local/share/saveslot/` | same folder as above | `%APPDATA%\saveslot\SaveSlot\data\` |

**Settings → Open config folder / Open log folder** takes you there. `SAVESLOT_CONFIG_DIR` and `SAVESLOT_DATA_DIR` override the locations. Passwords are never in these files; they live in the OS keychain.
