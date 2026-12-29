# labwc Panel

<table>
  <tr>
    <td width="50%"><a href="docs/screenshots/desktop.png"><img src="docs/screenshots/desktop.png" alt="Desktop with the panel and an open window" width="420"></a></td>
    <td width="50%"><a href="docs/screenshots/items.png"><img src="docs/screenshots/items.png" alt="Panel Settings — Items" width="420"></a></td>
  </tr>
  <tr>
    <td width="50%"><a href="docs/screenshots/appearance.png"><img src="docs/screenshots/appearance.png" alt="Panel Settings — Appearance" width="420"></a></td>
    <td width="50%"><a href="docs/screenshots/themes.png"><img src="docs/screenshots/themes.png" alt="Panel Settings — Themes" width="420"></a></td>
  </tr>
</table>

A Wayland panel for [labwc](https://labwc.github.io/), written in Rust with GTK 4 and gtk4-layer-shell. It provides an application menu, pinned launchers, one task button per window, and built-in indicators for networking, audio, brightness, power, and system load. Window information comes from the compositor's wlr foreign-toplevel management protocol.

## Install a prebuilt package

When the Linux release packaging workflow succeeds, its native packages and `SHA256SUMS` are attached to the corresponding [GitHub release](https://github.com/wintergreen-dream/labwc-panel-gtk4/releases). Download the package matching your distribution and architecture (x86_64 / amd64).

| Distribution | Package extension | Install from the download directory |
| --- | --- | --- |
| Arch Linux (Manjaro with compatible system libraries) | `.pkg.tar.zst` | `sudo pacman -U ./labwc-panel-gtk4-*.pkg.tar.zst` |
| Debian 13 | `.deb` (debian13) | `sudo apt install ./labwc-panel-gtk4_*_debian13_amd64.deb` |
| Ubuntu 26.04 LTS | `.deb` (ubuntu26.04) | `sudo apt install ./labwc-panel-gtk4_*_ubuntu26.04_amd64.deb` |
| Fedora 43 or 44 | `.rpm` (fc43 or fc44) | `sudo dnf install ./labwc-panel-gtk4-*.rpm` |

Download only the matching package, verify its SHA256 against the release's `SHA256SUMS`, and use the appropriate native package manager. Prebuilt packages do not require Rust or Cargo. They install the executable to `/usr/bin/labwc-panel-gtk4` and do not change your personal configuration or autostart. Start the panel from a labwc session using that executable, or add `/usr/bin/labwc-panel-gtk4 &` to your labwc autostart file yourself. If you previously installed from source, an old copy in `~/.local/bin` or an old autostart command may take precedence; verify your command path before switching. Uninstall using the same package manager. Older distributions and ARM systems are not covered by these builds.

## Install from source on Arch Linux or Manjaro

Install the missing dependencies. The build requires Rust and Cargo 1.92 or later.

```sh
sudo pacman -S --needed rust gcc pkgconf gtk4 gtk4-layer-shell libxkbcommon libpulse
```

Open a terminal in the directory containing `Cargo.toml` and run:

```sh
bash install.sh
```

The installer uses a single build job by default and places `labwc-panel-gtk4` in `~/.local/bin`. Set `CARGO_BUILD_JOBS` to use more build jobs. To try the panel, launch the installed binary from a terminal inside your labwc session.

### Autostart and updates

Use `bash install.sh --autostart` to install the panel and add its launch command to the labwc autostart file. The installer backs up the file when replacing existing autostart entries.

Alternatively, add this line to `${XDG_CONFIG_HOME:-$HOME/.config}/labwc/autostart`:

```sh
"$HOME/.local/bin/labwc-panel-gtk4" &
```

For a custom labwc configuration directory, pass `--config-dir /absolute/path`. If labwc uses `--merge-config`, pass that option to the installer too. To remove the installer-managed launch block, run `bash install.sh --disable-autostart`.

To update, run `bash install.sh` in the new source directory and restart the panel or log out and back in. The installer keeps your existing `panel.ini` and comments out recognized entries for the old standalone panel applets. Check any separate scripts that still start those applets. External StatusNotifierItem applets are outside the scope of the panel's built-in indicator tray.

## Configuration and languages

Open **Panel Settings** from the application menu or from the panel's context menu. Right-click the panel's menu button or an empty spot to open the context menu with **Panel Settings**, **Terminal**, and **Browser**. Settings are applied while the panel is running. The settings window runs in its own process and exits when closed.

Under **Themes → Interface colors**, choose the panel accent below the presets and click **Apply colors**. The choice applies to the panel, its menus, and its settings window. In `panel.ini` set `accent-color` under `[panel]`, for example `accent-color=#3584e4`, or remove the key to use the theme accent.

In **Items** and **Shortcuts**, use the arrows or drag handles to move items. The insertion marker shows where the item will land. Alt+Up and Alt+Down move the selected item from the keyboard. The remove button removes an item, and **Restore** brings back the last removed item before you apply. The add button opens a searchable list and inserts the new entry after the current selection. Command-line size overrides disable the corresponding fields in **Appearance**.

The configuration file is `${XDG_CONFIG_HOME:-$HOME/.config}/labwc-panel/panel.ini`. Use `--config /absolute/path/panel.ini` for an alternate file and `--height` or `--task-width` for a temporary size override. In **Backups**, save the applied settings to an INI file or restore an existing backup. Before a restore, the panel saves the previous configuration alongside the live file. Backup filenames use the pattern `panel.before-restore-YYYYMMDD-HHMMSS-00.ini`. Icons and commands that use custom paths need to be available on the destination machine.

The shipped configuration starts in English. Choose a language under **Panel Settings → Appearance → Interface language**, apply it, and restart the panel. Set `language=en`, `ar`, `es`, `fr`, `kk`, `ru`, or `zh-Hans` under `[interface]` to select a language directly. Arabic uses a right-to-left layout. The bundled catalogs cover Arabic, English, French, Kazakh, Russian, Simplified Chinese, and Spanish. System menus and application names can also follow the desktop language.

Translations are stored in `locales/*.ftl`. The installer copies them to `${XDG_DATA_HOME:-$HOME/.local/share}/labwc-panel/locales`. To override or add a locale, put a full or partial Fluent catalog in `${XDG_CONFIG_HOME:-$HOME/.config}/labwc-panel/locales`. Use a canonical BCP 47 filename such as `de.ftl`, set `language-name` to the native name, and set `text-direction` to `rtl` where appropriate. Keep English message identifiers and variable names unchanged. Missing or invalid messages fall back to English.

## Using the panel

| Element | Controls |
| --- | --- |
| Taskbar | Click to activate or minimize a window. Right-click for window actions or to pin its application. Drag within the taskbar to reorder window buttons, or use the scroll controls that appear when the taskbar overflows. The active window is scrolled into view when you switch windows. Task buttons show the window title and fall back to the application name. While dragging a file, pause over a target window's button and then drop the file inside the raised window. |
| Launchers | Click to launch an application or switch to its windows. Drag to reorder. Right-click for unpinning and any actions declared in the application's `.desktop` file. |
| Indicators and tray | Right-click an indicator and choose **Hide from panel** or **Show on panel**, or drag it between the panel and tray. **Items** controls ordering and visibility. Bluetooth, brightness, theme, screenshots, clipboard, displays, and notifications are in the tray by default. |
| Lock | Click to see idle locking, display power-off, idle suspend, and locking before sleep. When idle locking is enabled, the tray shows its estimated local time. |
| Date and time | Click to open the calendar. Set the date format and seconds in **Indicators**. |
| Keyboard layout | Click for the XKB layout list. Before the compositor reports its active group, the panel shows the initial layout. Layout switching uses the optional `[keyboard] switch-command`. Leave it empty for a read-only indicator. The default command sends Ctrl+Shift through `ydotool` and requires a running `ydotoold` with access to `/dev/uinput`. |
| Show desktop | Hover to peek at the desktop, or click to leave the windows minimized until the next click. |
| Spacers | In `[panel] layout`, use `stretch` to fill free space and `spacer:6` for a fixed six-pixel gap. |
| System load | Open the popup for CPU, RAM, swap, and local disk usage. Choose RAM, CPU, or icon-only mode in **Indicators**. |

On compositors with window capture support, hovering over a task button shows a single-frame preview. If several windows of the same application share a title, the panel uses the first matching window it can capture. Move the pointer onto the preview to use the controls below the thumbnail. Pinning and screenshots are on the left. Minimize, Restore, and Close are on the right. A screenshot saves the displayed frame as a full-resolution PNG. Saving uses the same screenshot folder and clipboard preference as the screenshot indicator. The title tooltip is used when a preview is unavailable. To disable previews, set `window-previews=false` under `[panel]` in `panel.ini` and restart the panel.

The default panel is 44 logical pixels tall, with 160-pixel window buttons. Launcher and task icons default to 32 pixels and indicator icons to 24 pixels. Adjust these values in **Appearance** or in `[panel]` through `height`, `task-width`, `launcher-icon-size`, `task-icon-size`, and `indicator-icon-size`.

In **Panel Settings → Appearance → Screen edge**, choose Bottom, Top, Left, or Right and apply the change. Left and right use an icon-only vertical taskbar. Window titles remain available as tooltips. Enable **Show only windows on the panel’s monitor** to filter the taskbar on multiple monitors. A window spanning two monitors is eligible on either, and a minimized window retains its last reported monitor. In `panel.ini` this is `[panel] edge=bottom|top|left|right`, and `height` is the panel thickness on any edge.

### Application menu

The left column shows pinned applications. Select **All applications** to browse categories, or use the search field to look across all available applications. The application list is cached after its first load and updated when the installed applications change. Click a star to pin or unpin an application. Right-click for actions from its `.desktop` file and for panel shortcuts. Press Esc to close the menu.

The right column contains common folders and system actions. Logging out, rebooting, and shutting down require confirmation. **Panel Settings → Application menu → Right column** lets you choose the built-in places, add custom folders and icons, and reorder the entries. Removing a custom entry removes its shortcut. Menu favorites and panel launchers are stored separately as `[menu-pinned] items` and `[launchers] items`. Legacy favorites in `[menu] pinned` are migrated on save.

Use **Application menu → Sizes and icons** to set the menu size and category icon style. The default menu is 710 × 710 logical pixels in Adwaita. Its left and right columns use a 60:40 split. Category icons can be symbolic or full color. The menu button can show text, an icon, or both. A theme icon name or an absolute PNG/SVG path can be used.

```ini
[menu]
width=710
height=710
pinned-icon-size=48
app-icon-size=48
shortcut-icon-size=24
action-icon-size=28

[menu-button]
mode=icon
text=
icon=view-app-grid-symbolic
icon-size=32
```

The `mode` option accepts `text`, `icon`, and `both`. Restart the panel after manual edits to `panel.ini`.

### Locking and power

Install `gtklock` for **Lock screen**, idle locking and locking before suspend. Verify manual locking before enabling the latter. The panel uses `gtklock --daemonize` and waits for the compositor to confirm the lock. The same locker can be opened with `labwc-panel-gtk4 --lock-screen`. Legacy `[desktop] lock-backend` and `[menu] lock-command` values no longer control locking.

In **Lock screen**, set the lock, display power-off, and suspend idle timers independently. The shipped configuration locks after five minutes and suspends after ten minutes of inactivity. Zero disables a timer. Suspend requests go through systemd-logind and may depend on your session's Polkit policy. Lid and hardware-button behavior are managed by logind. Display power-off is off by default and requires compositor support for the Wayland output power-management protocol. It keeps displays in their existing layout and wakes them on input.

### System integrations

| Feature | Requirement and behavior |
| --- | --- |
| Wi-Fi | Uses NetworkManager directly. Supports open and saved networks and WPA/WPA2/WPA3 Personal. Connection details include the adapter, frequency, link speed and IP addresses. Create an 802.1X profile in NetworkManager first. The panel refreshes after wake and when opening the network menu. |
| Bluetooth | Uses BlueZ and its first available adapter. Scan, pair and connect from the indicator. A scan ends after 15 seconds or when you stop it or close the menu. |
| Audio | Uses libpulse with PulseAudio or PipeWire's `pipewire-pulse`. Adjust the output, microphone and default devices. Middle-click toggles output mute. |
| Brightness | Uses logind or writable kernel backlight controls. The popup provides a slider and preset levels at 25%, 50%, 75%, and 100%. Audio and brightness support five-percentage-point scroll steps and transient sliders. |
| Battery and profiles | Charge, remaining time, power, and capacity come from UPower when the hardware supplies them. Power profiles require a provider of the power-profiles-daemon API. Set the low battery threshold in **Indicators**. |
| Screenshots | Install `grim` for captures and `slurp` for area selection. PNGs go into the `Screenshots` subdirectory of the XDG pictures directory. Esc cancels area selection. **Copy to clipboard** also copies the PNG and is enabled in the shipped configuration. |
| Clipboard | Uses `ext-data-control-v1` or `wlr-data-control-unstable-v1`. Retains the latest text, HTML, RTF, or image copy up to 16 MiB. It skips file-copy operations and items flagged by password managers. Retention can be paused or cleared. Screenshot copying also works with the indicator hidden. |
| Notifications | Uses `mako` running in the labwc session. The bell shows active notifications and history. **Do not disturb** uses mako's `do-not-disturb` mode. |

The panel can add an `[mode=do-not-disturb]` section with `invisible=1` to the user mako configuration. If mako runs with a custom file via `-c`, add that section to the selected file. Other mako modes are preserved. The size of the history follows mako's `max-history` setting. Its interface supplies no notification timestamps.

Example indicator settings:

```ini
[brightness]
device=intel_backlight

[battery]
low=15

[monitor]
mode=ram
disks=true

[clock]
format=date-time
seconds=false
```

Remove the brightness device override to detect it automatically. A battery threshold of zero disables warnings. The monitor accepts `ram`, `cpu`, or `icon`. Clock formats are `date-time`, `time`, `numeric`, and `date`. Change the placement of any enabled indicator through **Items** or the `[tray] items` list.

For a per-process memory measurement:

```sh
panel_pid=$(pgrep -n -f '(^|/)labwc-panel-gtk4( |$)')
awk '/^Pss:/ { printf "%.2f MiB PSS\n", $2 / 1024 }' "/proc/$panel_pid/smaps_rollup"
```

## Themes and fonts

The panel follows GTK 4 theme colors and the system font. Active tasks and some application items use icon-based highlights. The panel also reads the user's `${XDG_CONFIG_HOME:-$HOME/.config}/gtk-4.0/gtk.css`. Useful selectors include `#labwc-panel`, `#labwc-panel button.task.active`, `#labwc-panel-settings`, `popover.labwc-panel-popover`, `popover.applications-menu`, and `#labwc-brightness`. Popups and tooltips have six-pixel side margins. The old `background`, `hover`, and `active` keys in `[panel]` are no longer used. Restart after editing the CSS manually.

The theme indicator switches between dark and light. Its setting is saved as `[theme] mode=dark|light` and applied on startup. The first run starts with the dark variant. Without a Theme Studio palette, the Qt toggle uses the `simple.conf` and `darker.conf` palettes supplied by qt5ct and qt6ct. In **Themes**, pick a palette and variant, select the GTK 3, GTK 4, Qt 5, Qt 6, and labwc targets you want, and choose **Apply theme**. The six palettes from Theme Studio 0.1.0 include coordinated light and dark variants with a matching accent. GTK 4.16 and newer also receive libadwaita color variables. **Default** restores stock Adwaita colors, the Qt style's default palette, and labwc's unmodified theme colors for the selected targets.

Theme application writes GTK user styles and preferences, Qt color schemes and widget stylesheets, and a managed color block in labwc's `themerc-override`. The panel reloads its GTK 4 styling and signals the current labwc instance to reload. Open GTK and Qt applications may need a restart. Application-specific styling, `GTK_THEME`, and custom GTK CSS or QSS can take precedence. If a GTK, Qt, or panel settings write fails, the changes are reverted. When applying to several targets, a labwc theme write failure is reported separately and other targets can still be updated. Qt styles and the general Qt font require the matching qt5ct or qt6ct platform theme. Add this to the labwc `environment` file and log in again to make both available:

```sh
QT_QPA_PLATFORMTHEME=qt5ct:qt6ct
```

In **Themes → Interface colors**, you can adjust individual color roles and save a preset in `panel.ini`. **Apply colors** writes a dedicated block to the GTK 3 and GTK 4 user stylesheets. To use a saved preset in GTK applications, select it and apply it. In **Themes → Interface font**, choose a family, face and size for GTK, Qt and labwc. The font is applied separately from the palette and survives theme changes.

## Displays and wallpaper

Install `wlr-randr` with support for `--json` to use **Displays**. Select an output and set its scale, position or enabled state. Keep at least one display enabled. Apply and confirm the changes within 15 seconds, or the previous settings will be restored.

Save a display profile to reuse its output selection, scale, placement, and mode. The required outputs must be present. You can enable automatic application for an exact set of connected monitors. The first automatic application asks for confirmation.

In **Displays → Background**, choose a shared wallpaper or a custom image or color for each output. In **Panel and mirroring**, choose which screen shows the panel or select automatic placement. If that output disappears, the panel moves to an available output and returns when the preferred one reconnects. Install `wl-mirror` to mirror one output to another. Both must be enabled. The panel moves off the destination while mirroring is active.

Turning off a monitor with its physical button or through DPMS can leave the output enabled in the compositor. Disable it in **Arrangement** if you want to remove it from the layout. To inspect the reported state, run `wlr-randr --json`.

## Development

```sh
cargo test --locked
cargo build --release --locked
```

Test launch, settings, and display changes in a labwc Wayland session. When reporting an issue, include the panel version, distribution, labwc version, and the steps needed to reproduce it.
