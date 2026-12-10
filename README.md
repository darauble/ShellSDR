# ShellSDR

A terminal (TUI) software-defined-radio receiver and recorder for Linux, optimized to run on an old **Raspberry Pi 3** (1 GB RAM). It talks to SDR hardware through **SoapySDR** (primary target: an **SDRplay RSPduo**), demodulates audio (**NFM/WFM/AM/DSB/USB/LSB/CW**), decodes maritime **DSC** and **NAVTEX**, aircraft **HFDL** (ACARS, CPDLC, ADS-C), **2G ALE** on every channel in the band at once, **RTTY**, **weather fax**, **MFSK** text with pictures (RSID) and **DRM** (Digital Radio Mondiale) broadcasts, shows a power spectrum and waterfall, keeps bookmarks, records audio and baseband to WAV (also on a schedule), and plays back **SDR++/ShellSDR** baseband WAV files (baseband files have metadata saved in the RIFF Comment section). The UI is keyboard-first: every action has a visible control. Up to twelve VFOs run at once inside the received band, each of any type, each decoding and recording on its own. A running ShellSDR can be shared and used from another machine, also from Windows with the **ShellSDR Client**.

## At a glance
- **A whole receiver station in a terminal:** spectrum, waterfall, band plan, bookmarks, the EiBi broadcast schedule, recording, a scheduler and a daily report. It runs over SSH, in tmux or on a Pi without a desktop, and is driven from the keyboard (every action also has a clickable control).
- **Up to twelve VFOs at once** inside the received band, each of any type, each decoding and recording on its own: for example DSC, NAVTEX, HFDL and a voice channel at the same time from one RSPduo tuner.
- **Decoders built in, working straight from the IQ:** the DSC, NAVTEX/SITOR-B, RTTY, Digital (MFSK with pictures and RSID), FAX, HFDL, 2G ALE and DRM VFOs take their channel directly from the receiver's samples. There is no USB/LSB/AM demodulator in front of them, no virtual audio cable and no second program, and nothing to set except the frequency. Their messages are separated, enriched (station names and distances, ships, aircraft, the ITU NAVTEX stations, ALE networks and their stations) and kept in day files.
- **HFDL across a whole band:** every HFDL channel of a band is decoded at once, each by two demodulators (about 6 % more frames than one).
- **2G ALE across a whole span:** every known ALE channel inside the VFO's span (up to 64) is decoded at once: soundings, calls, AMD texts and LQA, with who the stations are from the web's network lists, and a watch on an address. One channel costs about 0.6 % of a Pi 3 core.
- **DRM tuned for weak signals:** the Dream receiver with fixes that keep its lock through short fades.
- **Made for small single-board computers:** written in Rust and optimised for a Raspberry Pi 3 (1 GB RAM). Decoding from the IQ skips the audio stage, and the channelizer only halves the rate down to each VFO's channel; four VFOs at 2 MHz take about a fifth of one *desktop* core.
- **Minimised baseband recording:** besides audio and the full baseband, a VFO can record only its own channel, shifted to the center and reduced to the lowest rate its decoder needs (for example 7.8 kHz for USB instead of 2 MHz). An overnight DSC or HFDL watch then takes megabytes instead of gigabytes. The WAV files carry their frequency in metadata and play back in ShellSDR with the VFO restored.
- **Unattended operation:** a scheduler (per VFO, named lists of jobs, "then return to" the previous tuning), a report of what was decoded with a midnight summary and each decoder's last messages, an event hook for phone notifications and a read-only status page for your phone.
- **A remote desktop for the radio:** a ShellSDR running unattended in a terminal (on the Pi, in tmux) can be shared. Another ShellSDR, or the **ShellSDR Client on Windows**, then shows its full screen and works it as if sitting at it, with its audio compressed by Opus, while the radio keeps recording and decoding where it is. The window version draws the spectrum, waterfalls and pictures at full pixel resolution. A headless server mode (`--serve`) streams the IQ instead.
- **Open:** GPL v3 or later, with Debian packages for x86_64 and arm64.

**How it compares** (as found in December 2026): IQ-based DSC, NAVTEX and RTTY demodulators exist in [SDRangel](https://github.com/f4exb/sdrangel/wiki/Channel-Rx-plugins), and SDRangel's [File Sink](https://github.com/f4exb/sdrangel/tree/master/plugins/channelrx/filesink) records a single channel, decimated by at most a factor of two. Multi-mode decoding is otherwise mostly split across separate programs fed with audio ([MultiPSK](https://wiki.radioreference.com/index.php/HF_Software_Decoders), Dream, dumphfdl, fldigi, PC-ALE, LinuxALE) or done in a web receiver ([OpenWebRX](https://github.com/luarvique/openwebrx); KiwiSDR's ALE extension decodes one channel at a time, scanning). The terminal SDRs found ([sdrrat](https://github.com/qewer33/sdrrat/wiki), [spectrs](https://codeberg.org/Caigh/spectrs), [sdrtop](https://hackaday.io/project/206911-sdrtop), [TSDR](https://github.com/floens/tsdr)) listen to FM/AM/SSB or measure. I found no other program that combines these HF utility decoders in one terminal receiver with several VFOs, records each channel at its decoder's minimum rate, and can be taken over as a remote desktop while it runs unattended.

**ShellSDR** (0.1.x) running happily on **RSPDuo** with a separate [DSC Decoder](https://github.com/darauble/DSC-Decoder-Seed) application on a **Raspberry Pi 3** in a [Twin Terminal Multiplexer](https://github.com/cosmos72/twin):

![Dual ShellSDR](screenshots/ShellSDR-Pi.png)

**Weather fax and DSC** (0.2.6): two ShellSDR instances on the two RSPduo tuners, one receiving Hamburg DDH3 on 3855 kHz from the schedule (FAX view with auto slant, recording the picture and the baseband), the other decoding DSC on 4207.5 kHz with the message list and details:

![Weather fax and DSC](screenshots/Shell-SDR-weather-fax-and-dsc.png)

**Digital** (0.2.6): a recorded Pop Shop Radio Radiogram on 3955 kHz played back from a baseband file, MFSK-64 after an RSID switch, receiving a 180x180 colour picture beside the text:

![Digital demodulator](screenshots/ShellSDR-Digital-Demodulator.png)

**Network Mode with Full Control** (0.4.4): a ShellSDR can now control remotely running instance and has a eGUI. eGUI has the same look and feel of TUI, but it can display granular waterfall and actual decoded pictures, not just blocky ASCII art. Remote ShellSDR can work as a headless server or it can be running in a detached terminal with its full UI and perform unattended monitoring and recording – a unique feature. In this mode local client ShellSDR actually works as a Remote Desktop equivalent (a second display) for the remotely running instance. A special row on the top of window show possible local controls, because „Mute“ in the normal window mutes the server, not the client 😄️

![Remote GUI Mode](screenshots/ShellSDR-Network-Mode.png)

**HFDL Decoder** (0.4.5): ShellSDR integrates directly the HFDL-ACARS decoder for those interested in aviation messages over HF – and it looks great in retro-terminal theme!

![Retro Terminal view with aircraft list](screenshots/ShellSDR-HFDL-Retro-Terminal-Aircraft.png)

Another view of decoded messages with details (similar to DSC):

![Retro Terminal view with aircraft list](screenshots/ShellSDR-HFDL-Messages.png)

HFDL Decoder specification and seed can be found [here](https://github.com/darauble/HFDL-ACARS-Decoder-Seed).

**Several VFOs** (0.5.0): up to twelve VFOs (four until 0.6.0) of any type inside the received band, each decoding and recording on its own:

![Four VFOs on one band](screenshots/ShellSDR-Multi-VFO.png)

**DRM** (0.4.10): Digital Radio Mondiale broadcasts, with the receiver's state, the services and their text:

![DRM view](screenshots/ShellSDR-DRM.png)


**NAVTEX** (0.4.13, 0.5.0): maritime safety messages with the station that sent them and its distance:

![NAVTEX view](screenshots/ShellSDR-NAVTEX.png)


**RTTY** (0.5.0): fldigi's receiver, messages from ZCZC to NNNN, here a DWD weather bulletin:

![RTTY view](screenshots/ShellSDR-RTTY.png)


**2G ALE** (0.6.0): every known ALE channel inside the VFO's span decoded at once: soundings, calls, AMD texts and LQA, who the stations are from lists downloaded from the web (or a built-in seed), their distance, the stations heard day after day, and a watch on an address.

![2G ALE view](screenshots/ShellSDR-ALE.png)


**Voice with a notch and the bandplan** (0.4.9, 0.4.14): notch on the channel before the demodulator; the bands drawn under the spectrum:

![Voice view with notches](screenshots/ShellSDR-Voice-Notches.png)

Multiple notches can be added if there are multiple offending interferences.


**The scheduler on several VFOs** (0.5.0): jobs on different VFOs at the same time, a timeline lane each (here DSC at 8 MHz and Olympia SVO side by side):

![Schedule page](screenshots/ShellSDR-Schedule.png)

Scheduler may tune existing "static" VFOs, configured by user. However, for recording purposes, when it fits into the band, a scheduled job can create "own" VFO on demand and destroy it after the recording is done. This eases configuration and screen clutter.


**Stations** (0.5.0): the EiBi schedule looked up at the VFO's frequency, with a page to search it and stations displayed in the bookmarks row:

![Stations module and page](screenshots/ShellSDR-Stations.png)


**Status on the phone** (0.5.0, the last messages 0.6.0): a *read-only* page served by the running ShellSDR with a DSC and NAVTEX decoders:

![Phone status page](screenshots/ShellSDR-Phone-Status-1.png)

Another page showing HFDL and 2G ALE status:

![Phone status page](screenshots/ShellSDR-Phone-Status-2.png)

Server configuration is in the **Report** module.

**Your own order of modules** (0.5.0): `A` folds every module to its title, the arrows move them:

![Arranging the modules](screenshots/ShellSDR-Arrange.png)

Click `A`, then `Tab` or `Shift+Tab` to select a module and arrows to change the position, `Enter` to apply.

**TIP:** In normal mode active module can be moved up/down with `Alt` and arrows.

**ShellSDR Client for Windows** (0.5.0-b): named servers:

![ShellSDR Client: servers](screenshots/ShellSDR-Client-Servers.png)

The remote ShellSDR in the window, with its audio:

![ShellSDR Client connected](screenshots/ShellSDR-Client-Windows.png)


## What is new
**0.6.0:** **2G ALE**, a new VFO type: every known ALE channel in the span decoded at once, calls with who and where, networks and stations from the web lists, watch, the Report. **Regulars** in the DSC, HFDL, NAVTEX and RTTY views: the stations heard day after day. A **DSC watch**. **Last heard**: each decoder's last 5 messages on the Report and the phone page. **Up to twelve VFOs**. Three tuning modes, `[Center]` → `[Pan]` → `[Free]`, with the wheel moving the spectrum. EiBi stations tuned with the right mode or decoder; Voice modes as radio buttons; a folder per scheduled recording. **0.5.0:** **several VFOs** (up to four), each of any type, decoding and recording on its own, with the scheduler running jobs on each; **RTTY**, a new VFO type with messages from ZCZC to NNNN; **Stations**, the EiBi schedule looked up at the VFO's frequency; a **status page for your phone**; NAVTEX stations from the ITU list checked against the text; tuning as in SDR++ (the wheel, the step, zoom); the left panel's modules in any order; and the **ShellSDR Client for Windows** (and Linux): a window into a sharing ShellSDR with a list of named servers, as a self-contained Windows installer. Every version's changes are in [VERSION_HISTORY.md](VERSION_HISTORY.md).

## Documentation
- [VERSION_HISTORY.md](VERSION_HISTORY.md): what changed in each version.
- [SPECIFICATION.md](SPECIFICATION.md): the feature specification, with the as-built notes and the step checklist.
- For developers: [HANDOVER.md](HANDOVER.md) (start here) and [LESSONS.md](LESSONS.md) (decisions and lessons learned).

## Supported systems

| Package | Architecture | Supported system |
|---|---|---|
| `shellsdr-<version>-x64.tar.gz`, `shellsdr_<version>-1_amd64.deb` | x86_64 | Ubuntu 24.04 (also Debian 13 Trixie and newer) |
| `shellsdr-<version>-arm64.tar.gz`, `shellsdr_<version>-1_arm64.deb` | aarch64 | Debian 13 Trixie / Raspberry Pi OS 13 64-bit (Pi 3, 4, 5, Zero 2 W) |
| `ShellSDR-Client-<version>-win64-setup.exe` | x86_64 | Windows 10 and 11: the network client only (installer) |
| `ShellSDR-Client-<version>-win64.zip` | x86_64 | the same, portable (unzip and run) |

32-bit (armhf) systems are not built. On Windows only the client runs: the receiver itself (SoapySDR devices, decoders, recording) is Linux.

## The ShellSDR Client on Windows
A window into a ShellSDR that shares its screen (Source module, `Share: [On]`; `Listen` on `0.0.0.0:7373` for the network, a `Token` to keep others out): you see and work it as at its terminal, and hear its audio.

- **Install:** run `ShellSDR-Client-<version>-win64-setup.exe`. It needs no administrator rights and installs into `%LOCALAPPDATA%\Programs\ShellSDR Client` for your user, with a Start menu shortcut (and a desktop one if you tick it). Everything it needs comes with it, `opus.dll` included. Windows may warn about an unknown publisher (the installer is not signed): *More info*, *Run anyway*. Or unzip `ShellSDR-Client-<version>-win64.zip` anywhere and run `shellsdr-client.exe`.
- **Servers:** give each a **name** of your own ("ShellSDR on the Pi, HFDL"), its address (`192.168.1.20` or `192.168.1.20:7373`), the token and the audio compression, and `[Save]`. They are listed on the left: double-click one, or select it and `[Connect]`. A server without a name is used as typed and not saved.
- **Connected:** the bar on top has `[Disconnect]`, the link's speed, the audio's compression (changed while connected), `Mute` and the volume of this computer. Everything below is the remote ShellSDR: its keys, clicks and wheel. `Ctrl+=` / `Ctrl+-` / `Ctrl+0`: larger / smaller / normal text.
- **Settings:** `%APPDATA%\ShellSDR\client.toml` (the servers, the tokens in plain text, the window and text size).
- **Uninstall:** Settings > Apps > ShellSDR Client. It asks whether to remove the saved servers too.
- The link is not encrypted: across the internet use a VPN or an SSH tunnel.

## Installing the Debian package
`tools/dev deb [x64|arm64|all]` (and the GitHub workflow, with each release) makes `dist/shellsdr_<version>-1_<amd64|arm64>.deb`: the release build with the themes, band plans, menu entries and, when built or in `assets/lib/<arch>/`, the FAX (`libfax.so.1`) and DRM (`libdbldrm.so.1`) libraries in `/usr/lib/shellsdr`. apt installs what it needs with it; Opus, the SoapySDR modules and the window's display libraries are recommended, `libfdk-aac2` (xHE-AAC) suggested. A beta `0.4.36-b` is version `0.4.36~b-1`, so the release sorts after it.

```sh
sudo apt install ./shellsdr_<version>-1_amd64.deb   # Ubuntu 24.04, 26.04, Debian 13 (x86_64)
sudo apt install ./shellsdr_<version>-1_arm64.deb   # Debian 13, Raspberry Pi OS 13, Ubuntu 26.04 (aarch64)
```

`sudo apt remove shellsdr` removes it again; the settings in `~/.config/ShellSDR` stay.

## Installing a release package
Install the runtime libraries (same names on **Ubuntu 24.04** and **Debian 13**) and the **SoapySDR** module for your device:

```sh
sudo apt install libsoapysdr0.8 libasound2t64
sudo apt install libopus0     # optional: Opus audio for the Network source (else PCM) and Opus DRM services
sudo apt install libfdk-aac2  # optional: xHE-AAC DRM services (Ubuntu: multiverse, Debian: non-free)
sudo apt install soapysdr0.8-module-rtlsdr
# e.g. for an RTL-SDR; SDRplay devices need
# SDRplay's API and the SoapySDRPlay3 module
```

Unpack the package into `/usr/local`:

```sh
sudo tar -C /usr/local -xzf shellsdr-<version>-arm64.tar.gz
```

This installs:

- `/usr/local/bin/shellsdr`, the program
- `/usr/local/share/shellsdr/themes/*.json`, the bundled color themes, waterfall colors and bandplan colors (**ShellSDR** finds them there; they are also built into the binary)
- `/usr/local/share/shellsdr/bandplans/*.json`, the bundled bandplans (**Mixed**, also built into the binary)
- `/usr/local/lib/shellsdr/`, the libraries of VFO types that need one (0.2.2: `libfax.so.1` for FAX; 0.4.10: `libdbldrm.so.1` for DRM). A type whose library is missing is shown as unavailable; **ShellSDR** itself always starts. Libraries are also looked for in `$SHELLSDR_LIB_DIR`, next to the program (`<bin>/../lib/shellsdr`) and in `/usr/lib/shellsdr`.
- `/usr/local/share/doc/shellsdr/`, the licence notices of `libfax.so.1` and `libdbldrm.so.1`, the GPL v3 and v2 texts and the FDK AAC licence (of the headers `libdbldrm.so.1` is built with).

To uninstall, remove those five paths.

## Running

```sh
shellsdr                              # default config ~/.config/ShellSDR/default.toml
shellsdr --config tuner2               # a second instance: ~/.config/ShellSDR/tuner2.toml
                                      #   (+ tuner2.schedule.v3.json)
shellsdr --config-path /path/to/x.toml   # a config file anywhere (schedule: x.schedule.v3.json beside it)
shellsdr --test                       # no hardware: a deterministic mock signal
shellsdr --serve                      # headless server for another ShellSDR's Network source (127.0.0.1:7373)
shellsdr --serve 0.0.0.0 --token SECRET   # the same, reachable from the network
shellsdr --serve --serve-file rec.wav  # also offer a baseband recording (looped) as an input
shellsdr --gui                        # the same ShellSDR in a graphical window (pixel spectrum and waterfalls)
shellsdr-client                       # only a window into a sharing ShellSDR (as on Windows): its server list
```

Settings are saved to the config file on exit, per VFO and per VFO type. **Bookmarks are shared by all instances** in `~/.config/ShellSDR/bookmarks.v2.json`. Your own themes go in `~/.config/ShellSDR/themes/`, your own bandplans in `~/.config/ShellSDR/bandplans/`.

The **RSPduo's** two tuners are used by running two instances, each with its own `--config`. If two instances are run with the same profile, the last to exit overwrites the configuration.

## Building release packages (Docker)

**Required beside this checkout:** the full packages are built from three projects side by side. **ShellSDR** itself is pure Rust; the two VFO types that need a C or C++ decoder get it from a shared library built from its own project:

| Directory | Project | Gives |
|---|---|---|
| `../FAX` | [FAX 1.3.0 or newer](https://github.com/darauble/radio_fax_decoder) | `libfax.so.1`, the FAX type |
| `../DBL-DRM` | [DBL-DRM 1.0.0 or newer](https://github.com/darauble/DBL-DRM) | `libdbldrm.so.1`, the DRM type |

Other places can be given with `FAX_DIR` and `DRM_DIR`. Without one of them the package is still built, with whatever library is already in `assets/lib/<arch>/` (or none, and that type is unavailable). The GitHub workflow checks both projects out at the tags named at its top (`FAX_REF`, `DRM_REF`; `v1.3.0` and `v1.0.0` now) and refuses a package without either library.

`tools/dev` compiles **ShellSDR** inside a container built on the oldest supported system, so the binary links against the oldest **glibc**, **libSoapySDR** and **libasound** it has to run with. Only **Docker** is needed on the host. This only compiles: the cross-built **arm64** binary is not run or tested (no **qemu**).

```sh
tools/dev build release arm64      # -> dist/shellsdr-<version>-arm64.tar.gz
tools/dev build release x64        # -> dist/shellsdr-<version>-x64.tar.gz
tools/dev build release win64      # -> dist/ShellSDR-Client-<version>-win64-setup.exe and -win64.zip
tools/dev build release all        # all three
tools/dev build debug x64          # unoptimized, unstripped -> dist/shellsdr-<version>-x64-debug.tar.gz
tools/dev image arm64              # rebuild the build images (base and ShellSDR's)
tools/dev shell arm64              # a shell in the build container
```

The defaults are `release` and `x64`. The version comes from `Cargo.toml`.

| Target | Image | How |
|---|---|---|
| `x64` | `shellsdr-build:x64`, on `radio-build-base:x64-<hash>` from `ubuntu:24.04` | native build, `x86_64-unknown-linux-gnu` |
| `arm64` | `shellsdr-build:arm64`, on `radio-build-base:arm64-<hash>` from `debian:trixie` | cross build with Debian's `aarch64-linux-gnu-gcc` and the arm64 multiarch `libsoapysdr-dev` / `libasound2-dev`, `aarch64-unknown-linux-gnu` |
| `win64` | `shellsdr-build:win64` from `ubuntu:24.04` (`docker/Dockerfile.win`, no shared base) | the client only, cross build with MinGW-w64 (`x86_64-pc-windows-gnu`, no SoapySDR: `--no-default-features --features gui`); `opus.dll` built in the image from the Xiph source (its SHA-256 checked); the installer by NSIS (`assets/windows/shellsdr-client.nsi`), the icon and version information by `build.rs` with `windres` |

**Details:**

- Two images per target, built on first use. `docker/Dockerfile.base` makes the shared base, `radio-build-base:<arch>-<hash>`: the distribution, the compilers (with the arm64 cross toolchain), cmake and Rust (installed with **rustup** and pinned: `RUST_VERSION`, currently 1.99.0). `docker/Dockerfile.build` adds ShellSDR's `-dev` packages on top, as `shellsdr-build:<arch>`.
- The base is shared with **DSQrust**, whose `tools/dev` works the same way and keeps a byte-identical `docker/Dockerfile.base`: the tag carries the file's hash, so on a machine that builds both, the base is built once and used by both (a copy that differs gets its own tag instead of replacing the other's). Keep the two copies the same.
- Each image is labelled with the hash of the Dockerfiles it was built from and is rebuilt by itself when they change; `tools/dev image <arch>` rebuilds by hand.
- The build runs as your user with `cargo build --locked`, so it follows `Cargo.lock` exactly.
- Build files go to `target/docker/<arch>/`, downloaded crates to `target/docker/cargo-home/`. The host's own `target/` builds are not touched, and later builds are incremental.
- Each build prints the binary type, the shared libraries it needs and the newest glibc symbol version it uses (2.39 for both targets at the moment), as a check against the oldest supported system.
- `libfax.so.1` (the FAX type) is built first, in the same container, from the FAX source in `$FAX_DIR` (default `../FAX`; FAX 1.3.0 or newer), portable (no AVX-512), into `assets/lib/<arch>/` (git-ignored). `tools/dev libfax [x64|arm64|all]` builds only it. Without the FAX source the package has whatever is in `assets/lib/<arch>/`.
- `libdbldrm.so.1` (the DRM type) is built the same way from the DBL-DRM source in `$DRM_DIR` (default `../DBL-DRM`) with CMake, into `assets/lib/<arch>/`. `tools/dev libdbldrm [x64|arm64|all]` builds only it. It contains Dream and faad2 and needs only the C and C++ runtime; xHE-AAC uses the system's `libfdk-aac.so.2` when present.
- VFO-type libraries in `assets/lib/<arch>/*.so*` are packed into `lib/shellsdr/`.
- The Linux packages carry both programs, `bin/shellsdr` and `bin/shellsdr-client`.
- The Windows client's packages need nothing but Windows' own DLLs: each build prints what the `.exe` and `opus.dll` import. The GitHub workflow installs, runs and uninstalls the installer on a Windows machine.
- `dist/` is git-ignored.

## Building from source on the machine itself
Needs **Rust** (edition 2024, 1.85 or newer) and the development packages:

```sh
sudo apt install build-essential pkg-config libsoapysdr-dev libasound2-dev
cargo build --release              # -> target/release/shellsdr
cargo run --release                # always use an optimized build with real hardware
cargo run --profile fast           # optimized too, but rebuilds in seconds on all cores
cargo test                         # unit tests
SHELLSDR_LIB_DIR=../FAX/build/src cargo run --release   # with a locally built libfax.so.1
tools/dev libdbldrm x64            # libdbldrm.so.1 into assets/lib/x64/ (needs Docker and ../DBL-DRM)
```

`release` (link-time optimization, one code unit) gives the fastest binary, for the Pi and the packages, but compiles the program on one core: a rebuild takes about a minute and a half. `fast` has the same optimization level without those two and is the one for everyday runs while developing. The debug build is usually too slow for real-time audio and skips; it is fine for `--test` mode and development.

A build run from the checkout's `target/` also finds the type libraries in `assets/lib/<arch>/` (e.g. `libfax.so.1` for the FAX type, `libdbldrm.so.1` for DRM), where the packages take them from.

## License
**GPL v3 or later** (`COPYING`) from 0.2.5: the Digital type's decoder is ported from fldigi, which is GPL v3 or later. Versions up to 0.2.4 were released under the MIT licence and stay available under it. The release packages also include `libfax.so.1`, whose decoder core (from OpenCPN's weatherfax plugin via KiwiSDR) is licensed under the GPL v3 (see `share/doc/shellsdr/libfax-NOTICE`), and `libdbldrm.so.1`, GPL v3 or later, which contains Dream and faad2 (GPL v2 or later) and is built with the FDK AAC headers (see `share/doc/shellsdr/libdbldrm-NOTICE`). The Windows client includes `opus.dll` (Opus, BSD licence) and the built-in DejaVu Sans Mono font (Bitstream Vera licence); both licences are in its `licenses` folder.

## Credits
- **[fldigi](http://www.w1hkj.com/)** (Dave Freese W1HKJ, Stelios Bounanos M0GLD, John Douyere VK2ETA and its contributors): the MFSK modem with pictures and the RSID detector of the Digital type are ported from fldigi 4.1.23, and its marks and picture names are kept. fldigi's MFSK code comes from **gMFSK** by Tomi Manninen OH2BNS; the MFSK varicode is by Nino Porcino IZ8BLY and Murray Greenman ZL1BPU; RSID by Patrick Lindecker F6CTE. Thank you.
- The DSC signal core follows fldigi's NAVTEX/DSC modem (Rik van Riel AB1KW), as adapted by Franco Venturi IW2DHW.
- The fax decoder core comes from OpenCPN's weatherfax plugin via KiwiSDR.
- The HFDL decoder follows **dumphfdl** and **libacars** by Tomasz Lemiech (szpajder): their message structure and JSON names, the ground-station table and the reference decodes of the test recordings.
- The DRM type is the **Dream** DRM receiver (Volker Fischer, Alexander Kurpiers, Andrea Russo, Julian Cable, Andrew Murphy, Oliver Haffenden, David Flamand and its other authors; Technische Universität Darmstadt) as fixed and wrapped by **[sdroxide](https://github.com/dividebysandwich/sdroxide)** (dividebysandwich), with **FAAD2** (M. Bakker, Nero AG and contributors) for AAC; all built into DBL-DRM. xHE-AAC is decoded by the **Fraunhofer FDK AAC** library when installed, Opus by **libopus** (Xiph.Org). Thank you.
- The 2G ALE receiver is written from MIL-STD-188-141B; **LinuxALE** (Charles Brain, Ilkka Toivanen), **gr-ale** (Milen Rangelov) and **KiwiSDR**'s ALE_2G extension (John Seamons) were its references. Its network lists come from **KiwiSDR**'s `ALE_nets.cjson`, **Utility World**'s ALE list and **HFLink**'s channel matrix.
- **SDR++** for the DSP structure and **tuiner** for the Rust/Ratatui reference.
