# NETSPEED

A Linux terminal-based network monitor and diagnostic toolkit written in Rust, powered by [Ratatui](https://ratatui.rs).

NETSPEED brings live network monitoring, speed testing, device discovery, connection inspection, Wi-Fi information, diagnostics, and data-usage tracking into one keyboard- and mouse-friendly terminal interface.

## Screenshots

A look at NETSPEED's terminal interface:

| Dashboard | Speed test |
|---|---|
| ![NETSPEED dashboard](screenshots/dashboard.png) | ![NETSPEED speed test](screenshots/speedtest.png) |

| Connections | Devices |
|---|---|
| ![NETSPEED connections](screenshots/connections.png) | ![NETSPEED devices](screenshots/devices.png) |

> Screenshots are genuine NETSPEED captures. Network identifiers and device details have been obscured before publication.

## Features

- **Dashboard** — live download/upload rates and network status.
- **Speed test** — test download and upload performance.
- **Connections** — inspect network sockets, states, owning processes, and optional host/GeoIP details.
- **Processes** — view estimated network usage by process.
- **Devices** — discover devices on your local network and manage local nicknames and notes.
- **Wi-Fi** — inspect signal, link speed, nearby networks, and Wi-Fi events; includes QR sharing and optional deeper scans.
- **Tools** — network information, DNS checks and benchmarks, traceroute, private-network port scanning, bufferbloat testing, security audit, and router information.
- **Usage** — a month-grid calendar with daily download/upload totals, monthly totals, and month navigation.
- **Settings** — customize the theme, graphs, layout, thresholds, data cap, sound, and privacy options.

## Requirements

- **Linux** — NETSPEED reads Linux `/proc` and `/sys` network information. The application itself is not currently supported on Windows or macOS.
- Rust toolchain with Cargo (installation instructions are below).
- A true-colour terminal is recommended. The full interface works best in a terminal at least 68 columns wide and 20 rows high.

Some optional features use system utilities when available:

- `ip` / `ss` for network and socket information.
- `iw` for Wi-Fi scanning.
- `tracepath` or `traceroute` for traceroute.
- `pw-play`, `paplay`, `aplay`, `play`, or `ffplay` for alert sounds.
- `hwdata` for device manufacturer names.

Certain deeper Wi-Fi and per-process UDP/QUIC inspection features may require elevated privileges or additional system configuration. NETSPEED does not need root for most features.


## Installing Rust and Cargo

You only need to install Rust once. Cargo is included with the standard Rust installation.

### Windows

NETSPEED itself currently requires Linux, so installing Rust on Windows does not make the application natively runnable there. You can install the Rust toolchain on Windows for Rust development or to work with the source code.

1. Open the official Rust installation page: <https://www.rust-lang.org/tools/install>.
2. Download and run `rustup-init.exe` for Windows.
3. Follow the installer instructions. If prompted, install the Visual Studio C++ Build Tools.
4. Open a new PowerShell or Command Prompt window and verify the installation:

   ```powershell
   rustc --version
   cargo --version
   ```

For running NETSPEED, use a supported Linux environment rather than native Windows.

### Linux

You can install the distribution-packaged Rust compiler and Cargo using one of these package managers:

**APT (Debian, Ubuntu, Linux Mint, and other APT-based distributions):**

```bash
sudo apt update
sudo apt install rustc cargo build-essential
```

**DNF (Fedora and other DNF-based distributions):**

```bash
sudo dnf install rust cargo gcc
```

**Pacman (Arch Linux, Manjaro, and other Pacman-based distributions):**

```bash
sudo pacman -Syu
sudo pacman -S rust base-devel
```

> **Tip:** Distribution repositories may provide an older Rust version. If a build fails because the compiler is too old, install or update Rust with rustup instead.

### macOS

NETSPEED currently depends on Linux-specific system interfaces and is not supported natively on macOS. You can still install Rust for development:

1. Visit <https://www.rust-lang.org/tools/install>.
2. Follow the macOS rustup instructions.
3. Open a new Terminal window and verify:

   ```bash
   rustc --version
   cargo --version
   ```

To run NETSPEED, use a supported Linux system.

## Build and run

Clone the repository:

```bash
git clone https://github.com/mr-codeey/NETSPEED.git
cd NETSPEED
```

Build and launch:

```bash
cargo run --release
```

Install locally with Cargo:

```bash
cargo install --path .
```

## Navigation

- `Tab` / `Shift+Tab` or `1`–`9` — switch sections.
- `q` / `Esc` — quit (or close an active popup/input first).
- Arrow keys, `PageUp`, and `PageDown` — navigate lists.
- Mouse clicks and the mouse wheel are supported.

### Usage calendar

The Usage section displays a traditional Sunday-to-Saturday monthly calendar.

- `[` / `←` — previous month.
- `]` / `→` — next month.
- `T` — return to the current month.

Each calendar day displays recorded download and upload totals when data is available. The monthly header summarizes the recorded traffic for the displayed month.

## Data collection and limitations

NETSPEED reads byte counters exposed by the Linux kernel for physical network interfaces and stores daily totals locally. When the application is reopened during the same system boot, it can use the difference in cumulative kernel counters to account for traffic since its previous run.

Important limitations:

- Usage is an aggregate across detected physical interfaces; the calendar does not currently provide a separate historical total for each interface.
- Kernel counters reset on reboot. Traffic from before the application next starts after a reboot cannot be reconstructed from those counters.
- On a first-ever run, collection starts from the first counter sample; earlier traffic is not available.
- Usage history is local to the machine and is not synchronized or backed up automatically.

## Privacy

NETSPEED is a local terminal application, but some features make network requests when used:

- Latency checks and speed tests contact external test endpoints.
- Public IP and DNS-related tools contact external services when run.
- Optional reverse-DNS and GeoIP lookups may send queried IP addresses to the relevant resolver or lookup service.
- Device discovery sends local-network discovery traffic (including mDNS/SSDP and local subnet probes).

GeoIP lookup is optional and disabled by default. Review the privacy settings and use the diagnostic tools only on networks and systems you are authorized to inspect.

## Local data

NETSPEED stores configuration and usage/device history in the user's standard Linux configuration and data directories, including:

- `~/.config/netspeed/` — settings.
- `~/.local/share/netspeed/` — usage history, device notes/history, Wi-Fi events, and cached lookup data.

## Development

Format, test, and build:

```bash
cargo fmt --all -- --check
cargo test
cargo build --release
```

Please see [CONTRIBUTING.md](CONTRIBUTING.md) before submitting a pull request.

## License

NETSPEED is licensed under the [MIT License](LICENSE).


## And there is some Ascii Art:   
```text
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⡀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠈⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠖⠃⠀⠀⠀⡁⠀⠀⠀⠀⠀⠐⠆⠀⠀⠀⠀⠀⠀⠁⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⡠⢔⡤⠊⠁⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠁⠀⠀⠀⠁⠀⠀⠘⠁⢀⠀⠀⠀⠀⢈⠓⠂⠠⡄⠀⠈⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⢀⣠⣶⠿⠞⠋⠁⠀⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠒⠁⠀⠠⡚⠁⢀⣙⣀⣈⡩⠬⢁⠀⢑⠶⠤⡆⠤⡀⠀⠀⠀⠀⠀⠀⢀⠴⢲⣋⣽⣷⠟⠃⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠁⠀⢠⠀⠀⣶⠃⠗⣡⣶⣮⣿⡿⠿⠿⢿⣿⣷⣶⣤⣤⠤⠴⠦⠬⣤⣤⠄⣉⠉⠝⢲⣿⡷⠻⠂⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠈⠀⠀⠀⠀⠁⡀⡸⠁⣰⣿⡿⠛⠋⣁⡀⠤⠤⢄⡀⠈⠛⢯⣿⣟⣾⣶⣶⣮⣭⣵⣾⣿⣟⠿⠉⢨⠖⠃⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⢠⠀⢠⠳⡧⣻⡿⠋⢀⠒⠉⠀⠀⠀⠀⠀⠀⠉⠢⠀⠀⠙⠛⣻⣿⣿⣿⢿⣿⣿⠟⡱⠖⠊⠁⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠁⢠⣧⠓⣾⣿⠁⠀⠃⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠉⢦⣠⣾⣿⠿⣿⣿⣿⡿⣫⠏⠁⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⡀⠀⠂⢃⣸⣿⠇⢠⠃⠀⠀⠀⠀⠀⠀⠀⠀⠀⢀⣠⣴⣿⠟⢿⠁⠸⡿⣿⣯⡶⠃⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠁⢘⡄⠘⣿⣿⠀⠸⡀⠀⠀⠀⠀⠀⢀⣀⣴⣾⣿⡿⡟⡋⠐⡇⠀⢸⣿⣿⠃⠀⠁⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⢡⠘⢰⣿⡿⡆⠀⣇⠀⣀⣠⣤⣶⣿⢷⢟⠻⠀⠈⠀⠀⠀⡇⠀⣼⣿⣿⠂⠀⡀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⢀⠔⢀⡴⢯⣾⠟⡏⢀⣠⣿⣿⣿⣟⢟⡋⠅⠘⠉⠀⠀⠀⠀⢀⠀⠁⢠⣿⣟⠃⠀⠁⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⢠⠞⣻⣷⡿⢙⣩⣶⡿⠿⠛⠉⠑⢡⡁⠀⠀⠀⠀⠀⠀⢀⠔⠁⠀⣰⣿⣿⡟⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⣡⣾⣥⣾⢫⡦⠾⠛⠙⠉⠀⠀⢀⣀⠀⠈⠙⠓⠦⠤⠤⠀⠘⠁⢀⡤⣾⡿⠏⠁⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠔⣴⣾⣿⣿⢟⢝⠢⠃⢀⣤⢴⣾⣮⣷⣶⢿⣶⡤⣐⡀⠀⣠⣤⢶⣪⣿⣿⡿⠟⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⡀⣦⣾⡿⡛⠵⠺⢈⡠⠶⠿⠥⠥⡭⠉⠉⢱⡛⠻⠿⣿⣿⣿⣿⣿⠿⠿⠿⠟⠭⠛⠂⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⢀⢴⠕⣋⠝⠕⠐⠀⠔⠉⠀⠀⠀⠀⠁⠀⠀⠀⠀⠀⠀⠀⠀⠀⠉⠁⠉⠁⠁⠁⠁⠈⠀⠁⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀
⢀⣠⠁⠈⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀
```

