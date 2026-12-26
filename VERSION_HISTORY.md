# ShellSDR version history

What changed in each version, newest first. Back to the [README](README.md); the full feature specification is [SPECIFICATION.md](SPECIFICATION.md).

## What is new in 0.7.0
Everything since 0.6.0, gathered from the betas 0.6.1-b to 0.6.40-b. The SPECIFICATION.md sections are named for the details.

**Upgrading from 0.6.0: one thing to do by hand.** WSJT, ALE and plugin types without a `Dir:` of their own now write their day files straight into the recordings folder, as DSC, NAVTEX, RTTY and HFDL always did, not into a `wsjt`, `ale` or `<plugin>` subfolder. If you had ALE decodes in `ale/`, move its files up one level to see those days again.

### VFO types as plugins (SPECIFICATION.md 47)
- **A plugin library becomes a VFO type.** Put it in a plugin folder and restart ShellSDR. On Linux the folders are `$SHELLSDR_LIB_DIR/plugins`, `plugins` beside the program's `lib/shellsdr`, `~/.local/lib/shellsdr/plugins`, `/usr/local/lib/shellsdr/plugins` and `/usr/lib/shellsdr/plugins`. On Windows they are `%SHELLSDR_LIB_DIR%\plugins`, `plugins\` beside the program and `%APPDATA%\ShellSDR\plugins`. The new type appears in the type picker after the built-in types, and in bookmarks, the profile and scheduler jobs. Its settings are drawn from its own schema.
- **ShellSDR cuts the channels out.** A plugin says which channels it wants (where, how wide, at what rate) and is given them already decimated. Each block carries its time (a recording's own time in playback) and a mark when samples were lost. Its audio, mono or stereo, plays, records and goes over the network as a Voice VFO's. A plugin may also tune its VFO on its own, for example for a band scan.
- **Decoders with a view of their own**, as DSC, HFDL or ALE have:
  - in the Work Area: a menu bar (F9), status line, tabs and a banner (an alert one rings the bell);
  - a list with its detail, tables of the plugin's own rows, text (a log, live text) and channels;
  - plots (the channel, the audio's waterfall, or the plugin's own rows) with markers you can click and move;
  - pictures drawn row by row, saved as PNG;
  - the plugin's own keys and menus, and the mouse.
- **Records, Report and phone page.** ShellSDR writes the records to day files in the type's folder, then lists, searches and filters them, shows other days and copies a record. The type's counters, its "Activity by hour" line and a `PLUGIN` log category appear in the Report. The phone page shows them too. Each plugin keeps its preferences in its own file, and Help lists each plugin's keys.
- **Safe failures.** A plugin built for another interface version, or with a type id already taken, is listed with the reason and not loaded. A plugin that fails or panics is switched off for the rest of the run, and ShellSDR keeps running.
- **`shellsdr --plugins`** lists the plugins found, and whether each loaded or why not. **`shellsdr plugin-run <lib> --iq <baseband.wav> --vfo <Hz>`** runs one on a recording and prints its plan, its frames and its CPU time.
- **For plugin authors:**
  - the C interface `plugin-sdk/include/shellsdr_plugin.h` (ABI 1.1; plugins built for 1.0 load unchanged);
  - the Rust SDK crate in `plugin-sdk/` (`export_plugin!`, the `Plugin`, `Proc` and `Service` traits);
  - example plugins `tone` (a CW receiver) and `beacon` (a burst logger with every kind of tab);
  - plugins build as Linux `.so` and Windows `.dll`;
  - the README has a plugin chapter.
- **External plugins in every release** (47.22). Each GitHub release now also carries the `.tar.gz` and `.deb` files of the latest release of each external plugin in `plugins.list`. The first are **DAB / DAB+** ([DBL-DAB](https://github.com/darauble/DBL-DAB)) and a **CW skimmer** with neural decoders ([DBL-CW-AI](https://github.com/darauble/DBL-CW-AI), Linux only). The workflow checks that each plugin loads with that ShellSDR. `tools/dev plugins` builds them locally.

### WSJT: FT8, FT4, WSPR and more (SPECIFICATION.md 71)
- **A new VFO type.** One WSJT VFO decodes FT8, FT4 and WSPR on every dial of the ticked modes inside its span at once (*In span*), or just at the VFO's frequency. The dials are the IARU region's from WSJT-X's list, plus your own in `Own dials` (`FT8 14074, WSPR 10138.7`). Slots follow the system clock live, and the recording's own time in playback.
  - On request it also decodes **FST4, FST4W, JT9, JT65, Q65 and MSK144**, each with its own box, off by default.
  - **`Depth: Auto`** steps a mode down to Fast when its slots take too long, and back up when there is room.
  - A **clock check** tells you to set the clock when the decodes' median time offset passes 1 s.
  - A **hole of up to 1 s** in the samples (an `OVF`) is filled with silence, so a 2-minute WSPR slot survives a busy machine.
- **The view** has tabs:
  - **Decodes** (CQs bold, a line between slots);
  - **Stations**: each call heard today with its locator, distance, count, best SNR and modes;
  - **Channels**: each dial's level, slots and decodes, and why a dial is not decoded;
  - **Balloons**;
  - **Regulars**: the calls heard over 7 to 90 days. Enter shows a call's decodes.

  It can filter by mode, by CQs or by watched calls. **Watch** a call with F4: its decodes are highlighted and ring the bell.
- **WSPR pico-balloons.** U4B / Traquito telemetry is paired with the balloon's regular message into a fix: locator, position, altitude, temperature, voltage, speed and GPS state, with the distance to you. Zachtek's altitude is read too. **Traquito's extended telemetry** is read as well: the GPS and Tracker messages are built in, and a flight's own messages are read from its field list in `wsjt-extended/<CALL>.json`. Balloons you follow ring the bell and get a `BALLOON` line in the log.
- **Everywhere else:**
  - **Report:** decodes counted per mode, the calls and balloons per day and month, and a `WATCH` line for each watched call;
  - **scheduler:** a Record job on a WSJT bookmark;
  - **phone page:** the newest decodes, and a WSJT filter in the Activity feed.

  Day files are followed live, so decodes written by DSQrust or a second ShellSDR show within a second.

### Noise blanker and noise reduction (SPECIFICATION.md 72)
- **Voice:**
  - **`Noise blanker`** (`NB level`) cuts short pulses such as ignition, switching power supplies or lightning.
  - **`Noise reduction`** (SDR++Brown's IF noise reduction, `NR amount`) lowers the hiss between words.
  - **`Audio NR`** cleans the audio after the demodulator on AM, DSB, SSB and NFM. It offers:
    - `RNNoise`, a speech-trained neural network (5 % of a Pi 3 core);
    - `OMLSA`, from SDR++Brown, gentle (4 %);
    - `NR2`, WDSP's EMNR as in Thetis (13 %);
    - `DFN3`, DeepFilterNet3, only in builds made with `--features dfn3`, for a PC or a Pi 4 or 5.

  All of them are kept in bookmarks and change while you listen.
- **Every decoder has the noise blanker**, off by default: RTTY, NAVTEX, DSC, FAX, Digital and DRM on their channel, and WSJT, HFDL and ALE on the whole band before their channels are split off. With impulse noise in tests, unreadable NAVTEX became clean text, DSC read every call instead of none, and ALE decoded 10 of 10 calls instead of 0 to 7. Noise reduction is not offered for decoders: it made all of them decode worse.

### FM broadcast: stereo and RDS
- **WFM in stereo** (`Stereo`, `De-emphasis` 50 / 75 µs / Off). Without a pilot it fades to mono. Native recordings are stereo WAV, and network clients get stereo Opus at twice the bit rate.
- **RDS:** the station's name, PI, programme type, RadioText, the song playing (RadioText Plus), alternative frequencies, the country code and the station's clock.
  - **A Markdown log per frequency**, for Obsidian, shown in the view, saved with F2, and written beside a native recording. It sticks to the frequency within `RDS memory`.
  - Alarms (PTY 31) give a notice, a Report line and a line in `rds-alerts/`.
  - Station names appear on the spectrum and the phone page; `$ps` and `$pi` can be used in recording names.
- **FM band scan** (`s`). `Scan band` is Europe, Americas, Japan, OIRT, Wide or Custom, with `Scan dwell` and `Scan threshold`. A **station table** lets you tune, bookmark and save as Markdown.
- **FM Regulars:** every station identified goes into `rds/YYYY-MM-DD.ndjson`, and `t` shows each station code on each frequency, with the days it was heard.
- **The RDS view** has buttons and a function-key bar. `o` on any VFO block opens its view.

### DRM
- **DRM in stereo**, including parametric stereo (HE-AAC v2), also over the network. A DRM recording is a 2-channel WAV.

### NAVTEX and RTTY
- **Stations found from the sender the text names** (`MONDOLFO RADIO`, `SPLIT RADIO`, also garbled). The forms are data in `src/navtex/data/senders.csv`, plus your own in `stations/navtex_senders.csv`. Tallinn's F on 518 kHz and Split's F on 490 kHz are in the table. On a month of messages from Lithuania, the unknown stations fell from 263 of 693 to 54.
- **Save the live text** (NAVTEX and RTTY, "Save live text to the list"): what is being received goes to the list and the day file at once. It is also closed when reception stops, the VFO moves or ShellSDR quits (also on a kill). After a crash it is restored at the next start. With nothing open, the unsaved live text is saved as a free text, and NAVTEX's live text says where each closed text went: the list, a copy, a filter, or another day.

### DSC, Report and Regulars
- **DSC coast stations from the ITU** (Tools > Update stations from ITU): the names and positions of the coast stations you have heard, from MARS, are cached for good in `stations/itu_stations.csv`, which DSQrust shares.
- **New and gone in the Report.** The Today page and the midnight report list the day's newcomers and the regulars gone quiet: WSJT calls, WSPR balloons, HFDL aircraft and ground stations, NAVTEX stations and ALE addresses.

### Scheduler
- **Groups of jobs** (`F7 Group`). A named group holds the start, end, days, Once / Weekly, an On/Off switch and a "Then" for jobs that run together. Its jobs start in its order and fold under it. A job can be converted to a group, and a Then can name a group.
- **Run Now** (F9) starts the selected job or group at once, to test it.

### Screen and handling
- **Ctrl+1…9** (Alt+1…9 in any terminal) jumps to a module or a VFO of the left panel.
- **Ask to stop**, on by default: Space and the Stop controls ask "Stop reception?" first.
- **New themes: Iron and Light Blue.** Themes can now set a `background` color.
- **Recording names:** `?` in the file name prompt explains the placeholders, and `$f` is written in its largest whole unit (`7MHz`, `13264kHz`). Recordings made by SDR# open on their center frequency.
- **ShellSDR Client keys** are the same as in a terminal: F12 disconnects, Alt+M mutes, Alt+C changes the compression, and Ctrl+Up / Ctrl+Down change the volume.

### Builds and packages
- **The Raspberry Pi (arm64) build works again.** Rust 1.99 hung while compiling the WSJT decoders for arm64, so the build images now use Rust 1.100.1.
- **The Windows client compiles again.** It had broken on SIGHUP, which Windows does not have.
- **Third-party licences:** the packages carry `THIRD-PARTY.md`, the licences of every Rust crate compiled in, written by `tools/third-party`. The Linux packages also carry `GPL-3` and the DejaVu font's licence, and the Windows client carries the MinGW-w64 runtime's notices. `mfsk-core` (the WSJT decoders) is GPL-3.0-only, so the programs as built are distributed under GPL v3.

### Fixed
- A scheduled WFM recording's RDS `.md` no longer ends up as `(no RDS received yet)`.
- The sharing ShellSDR's status line follows the viewer's audio when it switches between stereo and mono.

## What is new in 0.6.0
- **2G ALE, a new VFO type:** one ALE VFO decodes every known ALE channel inside its span at once (up to 64), as HFDL does; several ALE VFOs feed one list. Tried live on the PC and the Pi 3.
  - **Calls** with time, channel, from, to, network and distance: soundings (`TWAS` / `TIS`), calls, AMD texts, LQA reports. `[x] soundings` shows or hides the soundings (they are always kept).
  - **Who they are:** networks and their stations from lists downloaded with `[Update]` (KiwiSDR's ALE networks, Utility World's ALE list, HFLink's amateur channels), a built-in seed so it works offline (HFGCS, the HFLink channels), and your own channels and stations. An amateur call sign is placed by its country.
  - **Views:** Calls, Stations (who and where, km, heard, last, channels, SNR, regulars), Networks (switch one on or off), Channels (each channel's state and traffic by hour).
  - **The VFO block:** `Span: 1000 kHz (5 channels)` tells how many channels are decoded; `Networks: [HFGCS,HFLink,+2]` the networks on in the span (ENTER or a click opens the Networks tab).
  - **Watch** (F4) an address: a banner, the bell, a desktop notification.
  - **Day files** `<YYYY-MM-DD>.ndjson` in `~/ShellSDR/ale` (always written), followed live, so DSQrust's and a second ShellSDR's calls show too.
  - **In the Report:** calls by kind (soundings, AMD, LQA), the addresses and channels heard per day and month, an `ALE` line in Activity by hour, the `ALE` log category (each watched address heard, each AMD text), a hook switch `on ALE watch`, and "nothing decoded" warnings as for the other decoders.
  - Light: about 0.6 % of a Pi 3 core per channel.
- **Regulars:** the stations heard again and again over the days, in every message view.
  - **DSC** (`r`): the MMSI, name or country, days heard of the last 7 and of the period, calls, last heard, a bar of the last 14 days (daily, weekly, gone) and the distance. `s` sorts (days, count, last, first, km), `n` shows all, new this week or gone, `p` the period (7, 30, 90, 365 days), `/` searches, Esc clears; Enter shows that station's messages today, F6 the detail (first and last heard, hours of the day, channels, position, categories, the stations it called), F5 copies it.
  - **HFDL** (`r`): aircraft by ICAO address, registration, type and operator; `g` the ground stations. F4 watches an aircraft (★ in the list), F6 its flights, routes and the ground stations it used.
  - **NAVTEX** (`g`): stations by transmitter letter and frequency (`K/518`), with the subjects and whether the messages came complete. **RTTY** (`r`): DWD Pinneberg's calls and anything heard with `DE` and a call, with the bulletins and the baud/shift pairs.
  - Counted in the background from the day files, so messages another program wrote (a second ShellSDR, DSQrust) count too; a small summary per past day is kept in `regulars/`. Calls with a failed error check are not counted.
- **DSC watch:** `w` watches the station of the selected message (or regular); Tools > Watched stations... edits the list. A call from a watched MMSI raises a yellow banner, the alert sound and a desktop notice, at most once in 10 minutes per station, never over a distress or urgency alert. Only calls with a good ECC count.
- **Last heard:** the Report's Today page and the phone page's Now tab show each decoder's last 5 messages: DSC ships, HFDL aircraft, NAVTEX messages, RTTY bulletins and ALE calls, newest first.
- **Up to 12 VFOs** (the limit was 4). A job's own VFO still counts towards it. Close VFOs' names go to separate rows in the graphical window too, as in the terminal, and sit on their click targets.
- **Several VFOs of one type:** with two NAVTEX VFOs the Live text and the IN PHASE / AFC status are the active VFO's, named in the Live box (`Live: Local 490.0 kHz`); with two HFDL VFOs the channel box shows the active VFO's channels (`Channels: Master`). The messages stay one list.
- **Three tuning modes, `[Center]` → `[Pan]` → `[Free]`** (the Global bar's button, `c`):
  - The wheel over the spectrum or the waterfall moves the spectrum by the active VFO's step. In **Pan** every VFO moves with it, keeping its place on screen; in **Free** the VFOs keep their frequencies and their markers slide; in **Center** the wheel tunes the active VFO with the spectrum following, as before.
  - **Shift+wheel (or Alt+wheel) tunes the active VFO**; **Ctrl+wheel** zooms, as before.
- **Voice modes as radio buttons:** every mode at once, three to a row (`(•) NFM ( ) WFM ( ) AM` ...); one click changes it. With the keyboard Left/Right step the mode as before.
- **Stations tuned the right way:** tuning an EiBi station works out the mode from its name and band (utility voice such as Shannon Aeradio, coast stations and Volmets in USB, broadcasters in AM, Morse in CW), and a decoder type when the station is one: a weather fax FAX, DWD's RTTY RTTY, NAVTEX, HFDL ground stations, `DIGITAL` broadcasts DRM, a name with `ALE` the ALE type. A type whose library is missing listens in USB (or AM) instead.
- **Stations:** `[ ] On strip [ ] Don't navigate` in the panel (`Don't navigate` stops a click on a station from retuning; F6 Tune still tunes); the Manager searches by frequency (`Freq: [    ] kHz  [ ] ±5 kHz`), and all its filters work together.
- **The Work Area follows the focus:** with a page open (Bookmarks or Schedule `[Manager]`, Report, Stations), clicking a VFO block (or `v`, Tab) shows that VFO's view; focusing the module again brings the page back. A click anywhere in the Work Area focuses it.
- **A view's own letter keys come first** while it has the focus (Digital and RTTY `c` clear again); `q` always quits.
- **A folder per scheduled recording:** the job editor's `Folder` row (with `[Browse…]`); empty, the job records to the VFO's folder as before. While such a job records, the VFO panel shows `Job: <folder>`.
- **FAX `c` clears the picture being received;** it goes on as a fresh start, its slant measured again.
- **File source:** resumes where it was left (the position saved with the file's path at exit); `[5m]` skip buttons.
- **The Report** counts DSC distress and urgency only with a good ECC: a garbled call no longer raises a warning, a hook notification or a phone alert.
- Profiles with several VFOs ask for 0.5.0 (the first version with several VFOs), not the build that saved them.
- NAVTEX and RTTY hour bars are UTC, as the stations' schedules are.
- **Specification:** section 47 specifies VFO types as plugins (`.so` / `.dll`), planned after 0.6.0.

## What is new in 0.5.0
- **Several VFOs:** up to four VFOs (Master and three more) inside the received band. `[Add VFO]` under the last VFO block adds one (it asks for a name), `[Rename]` and `[Remove]` manage it, `[x]` in its title switches it on and off, and `v` / `V` make the next or previous VFO the active one (the one whose view, keys and frequency editor you use). Every enabled VFO in the band runs: each is of any type, decodes on its own and plays to its own audio output at its own volume, mixed when outputs are shared.
  - **On the spectrum** every VFO is marked with its name (click a name to make it active), names that would overlap go down a row (up to four), `◂2` / `3▸` point to VFOs outside the band; the window shades each VFO's channel, Master's too.
  - **Recording per VFO:** each VFO's `[Record]` records it alone; the status bar shows `REC <file>` or `REC n`. When two VFOs would write files of the same name, the VFO's name goes in front (`DSC_8M_...`), unless the template has `$n`. The whole band's baseband is one VFO's at a time. A Voice, FAX or Digital recording whose VFO leaves the span closes its file and starts a new one when it is back.
  - **Messages from every VFO:** DSC has a status row per DSC VFO, HFDL merges the channels of every HFDL VFO, NAVTEX frames each VFO apart. The Report names the VFO of a recording, a picture, a DSC distress call or an HFDL / NAVTEX alert. A VFO outside the source's band decodes nothing.
  - **Less DSP load, more cores:** a VFO's front end costs about a fifth of what it did at a 2 MHz sample rate (four VFOs at 2 MHz took 58 % of a core on the development PC, now 22 %), and the VFOs run on threads of their own. Adding a VFO while the load is above 80 % gives a notice; `cargo run --release --example vfo_load` measures one to four VFOs.
  - **Network:** a client and server of this version run several VFOs (each VFO's data and meters by name, the audio mixed); with an older server the client runs the active VFO only and says so.
  - **Compatibility:** a profile with more than one VFO (or a schedule with jobs off Master) needs this version; an older ShellSDR opens it read-only. A profile of one VFO is unchanged.
- **The scheduler on several VFOs:** a job runs on a VFO you choose (`VFO:` in the job editor), so jobs on different VFOs record at the same time.
  - `Center:` sets the source center when the job starts, keeps it, or fixes it (`at`, `[Fit]` finds a center that fits the jobs overlapping it on other VFOs); `Span:` tells beforehand which VFOs would leave the band. A job never moves the center away from a VFO that records: it waits (`Waits: center held by ...`). `VFO: (own)` gives a Record job a VFO of its own for each run.
  - A Tune only DSC, NAVTEX or HFDL job is a continuous watch that writes its day file; it pauses out of span and decodes again when the center comes back. A message Record job holds its whole window.
  - **Turn VFO off:** a new Action that switches its VFO off at its start time.
  - The job's bookmark picker shows one list at a time (`◂ List: <name> ▸`). The Schedule page has `VFO` and `Center` columns and a day timeline per VFO.
- **RTTY, a new VFO type:** Baudot RTTY at any speed and shift, the receiver ported from fldigi (matched filters, automatic threshold correction, AFC), no external library. Put the VFO between the two tones.
  - `Pair` picks the speed and shift: 45.45/170, 50/85, 50/170, 50/450 (DWD), 50/850, 75/170, 75/850, 100/850, and your own (F6 in the view, typed as `110/850`, kept in the profile). Mark is the lower tone (the ITU sense, as DWD and the other utility stations send); `Reverse` for amateur RTTY. `Unshift` returns to letters after a space, `Squelch` drops characters below a signal-to-noise ratio (5 dB by default).
  - **Messages:** what RTTY receives is split into entries: a message from `ZCZC` to `NNNN`, and the text between messages titled by its `DE` call. One day file `<YYYY-MM-DD>.ndjson` (lines with `"mode":"rtty"`, so RTTY and NAVTEX can share a folder), written all the time as NAVTEX's, followed live (what DSQrust or a second ShellSDR appends shows within a second). `v` switches between Messages (the day's entries and the selected one in full; `p` / `n` other days; F2 saves one) and Live.
  - The station is named over the text (`DWD Pinneberg DDH7 (by the frequency), 1210 km, about German Bight`): by the call after `DE`, the frequency, or the weather service of the bulletin's heading. Your own stations go in `stations/rtty_stations.csv`.
- **Stations: the EiBi schedule in ShellSDR.** A new module below Bookmarks reads EiBi's shortwave schedule and its `README.TXT`; `[Update]` downloads the current season.
  - **Who is on this frequency:** with `[x] Lookup` the module lists the stations on the active VFO's frequency, on air first (`●`), then the nearest, each with the distance to its transmitter. ENTER or F6 tunes it, F4 copies it to bookmarks, typing finds by name, upper or lower case alike.
  - **The page** (`[Manager]`, `o`): every station in a table, filters by Name, Language and On air at (`[Now]`, F8), UTC or local time (F9), and the selected station's details beside it (type, mode, country, time slots, languages, targets, the transmitter site with distance and bearing, notes). It follows the module.
  - `[x] On strip` puts the stations on air on the strip in their own colour; the `[x]` in the module's title switches it off.
- **A status page for your phone:** in the Report's page, tab Settings, switch `Status page` on. ShellSDR then serves a small read-only web page (`0.0.0.0:7374` by default) with a random token; `open on phone` shows the link, and the browser's "Add to Home screen" makes it an app. Tabs: **Now** (health, a small waterfall, the VFOs, the schedule's current and next job), **Activity** (DSC distress and urgency, HFDL and NAVTEX alerts, every finished FAX or Digital picture), **Schedule** and **Log**.
  - It cannot take ShellSDR down: it is a separate process (`shellsdr --status-server`, started and watched by ShellSDR), at a lower priority, restarted when it ends. From outside your home network use a VPN; the page has no encryption of its own.
- **NAVTEX stations from the ITU list** (2017 edition, with each station's range and whether it is in service), and **the station checked against the text:** where the text is about, the positions and sea areas it names, the distance from you by day or night and the letter's earlier station of the day decide, not the letter alone. A letter read in the wrong time slot is mended; an unknown sender is said so. Your own stations go in `stations/navtex_stations.csv`.
- **Tuning as in SDR++:** a frequency tunes as you edit it (a digit, `Up`/`Down`, the wheel on a digit); the wheel tunes in the spectrum and the waterfall by the VFO's `Step` (Voice keeps a step per mode with SDR++'s defaults); `Ctrl`+wheel zooms (10 % a notch), centred on the active VFO.
- **Bookmarks:**
  - Each bookmark on the strip has a dotted line down the spectrum (in the window too). `[Color]` gives a list a colour, its labels take it; off-air bookmarks are dark grey.
  - `Rows:[◂ 3 ▸]` in the strip's title (1 to 10 rows); names up to 64 characters.
  - `[x]` in the module's title switches the strip and its lines off.
  - The page's menu (F9) tunes a bookmark on another VFO (`Tune on VFO...`) or in a new VFO named after it (`Tune in a new VFO`, Shift+F6).
- **Arrange the left panel's modules:** `A` (or `[Arrange]`) folds every module to its title with ▲ ▼; Tab / Shift+Tab pick one, Up / Down move it, `R` restores the built-in order, Enter keeps it, Esc goes back. Alt+Up / Alt+Down move the focused module at any time.
- **Folders:** every folder prompt has `[Browse…]` (F3), the file dialog for folders.
- **HFDL:** a `KM` column in the message list, the distance of the position a message reports.
- **A `Z` in a file name means UTC** when a recording's start time is read from its name; add it to your template (`$y$M$d-$h$m$sZ_$t_$f`).
- **ShellSDR Client for Windows:** `shellsdr-client`, a window into a ShellSDR that shares its screen, and nothing else: no radio of its own. It opens on a list of your servers, each with a **name** you choose ("ShellSDR on the Pi, HFDL"), its address, token and audio compression; double-click one (or `[Connect]`) and its screen fills the window, with a bar on top: `[Disconnect]`, the link's speed, the audio's compression, Mute and the volume. A lost link comes back to the list with the reason.
  - **Self-contained:** the Windows installer (`ShellSDR-Client-<version>-win64-setup.exe`) installs for your user only (no administrator rights), with a Start menu shortcut, an optional desktop one and an uninstaller in Settings > Apps; `opus.dll` and the font are included, nothing else to install. A portable zip has the same files.
  - **On Linux too:** both packages have `shellsdr-client` with a menu entry, beside `shellsdr --gui`.
- **Sound on any sound card:** when the sound card does not take ShellSDR's 48 kHz (Windows' shared audio takes only the card's own rate, often 44.1 kHz), the audio is opened at the card's rate and converted by ShellSDR. The same applies to the terminal and `--gui`.
- **The release packages from GitHub include FAX and DRM:** the workflow now builds `libfax.so.1` and `libdbldrm.so.1` from their own projects; before, its packages had neither.
- The window's font (DejaVu Sans Mono) is now built in, so the screen's lines and blocks look the same on every system.
- Builders: `tools/dev build release win64` cross-builds the client, its installer and the zip on Linux (MinGW, NSIS) in a container of its own (`docker/Dockerfile.win`); `all` builds it too. A build without SoapySDR (`--no-default-features`) is possible for any platform.

## What is new in 0.4.16
- **Folded modules take one line:** a folded module in the left panel is now just its title line, `─[+] Bookmarks [General]────`, with no frame below it, so more of the panel is left for the modules you have open. Click `[+]` or press `+` to open it again.

## What is new in 0.4.15
- **The link's speed in a window:** when you watch another ShellSDR (the Network source's `[Open window]`, in a terminal or in the `--gui` window), the bar at the top shows how fast its data arrive now, everything together (screen, spectrum and waterfall rows, pictures, audio): `Link 412 kbps`, or `Link 1.24 Mbps` above a megabit. It is measured each second, so you can see what a window size, the overlays or the audio compression cost on a slow link.

## What is new in 0.4.14
- **Notches for Voice:** up to 8 notches on the incoming channel, before the demodulator (as SDRuno and SDRconnect do), each anywhere in the channel view and 20 Hz to 3 kHz wide, to take out a carrier whistling next to the signal, an interfering signal on one sideband of an AM station, or a band of noise. A notch acts on its own frequency only: a whistle on the upper sideband of an AM station is removed while the lower sideband stays. It is placed in the Voice view's channel spectrum and waterfall, where its effect is seen; a row of marks above the channel waterfall shows each notch (`▼` its centre, `━` its width). `[Notch:ON]` in the channel's title (or `Enter`) switches them all off and on again, so you can compare. The notches stay with the VFO across restarts (as offsets from the dial, so they follow when you retune); bookmarks do not carry them.
- **From the keyboard:** `Tab` now stops at the Voice view too. There `n` notches the strongest signal in the passband (never an AM carrier), `Left`/`Right` select the previous or next notch, `Shift+Left`/`Right` move it by 10 Hz (`PgDn`/`PgUp` by 100 Hz), `Up`/`Down` (or `Alt+Left`/`Right`) make it wider or narrower and `Delete` removes it. With the mouse, a click on the channel spectrum or waterfall selects the notch there or adds one, and the wheel changes the width.
- **Clicking the Voice (and DRM) channel view no longer tunes:** only the main spectrum and waterfall tune.
- The channel spectrum is 4 times finer (2048 points) and the audio spectrum 8 times (11.7 Hz bins); the audio waterfall fills the view's width, and the spectra and waterfalls use all their bins up to the span's upper edge.

## What is new in 0.4.13
- **NAVTEX and SITOR-B in a VFO:** a new VFO type, `NAVTEX`, decodes NAVTEX (518, 490 and 424 kHz, 4209.5 kHz) and the other SITOR-B broadcasts (the HF maritime safety channels, Olympia Radio's news and weather), live or from a baseband recording. Put the VFO on the assigned frequency (the center between the two tones; the VFO snaps to 100 Hz). The decoder is fldigi's NAVTEX modem rewritten in Rust, with an automatic frequency correction that follows a drift up to 150 Hz; `Reverse` swaps the tones for a transmitter keyed the other way.
- **Messages, separated:** each `ZCZC` ... `NNNN` message is one record with its header (station letter, subject, serial number), the station's name and **distance** from your location, and the share of unreadable characters. Repeats are shown once, the best copy, with how many times it was received. Stations that send long free text in SITOR-B without NAVTEX headers (Olympia Radio SVO's `NW PRESS`) are saved as one long text, with the sender from `DE <call>`.
- **The NAVTEX view** (Work Area): the live text as it arrives, the day's messages and the selected one in full; filters for safety messages (A, B, D, L), search and rescue only, free text and every copy; search, save and copy; previous and next day. A search and rescue message (subject D) raises an alert (banner, bell, desktop notification) as a DSC distress does. Day files `YYYY-MM-DD.ndjson` in the NAVTEX folder, one line per message.
- **Bookmarks:** Tools > Add NAVTEX bookmarks makes the list `NAVTEX` with every channel. Your own stations can be added in `<message folder>/stations/navtex_stations.csv`.
- **NAVTEX in the Report:** messages (a repeat counts once), of them safety and search and rescue, free texts, repeats and the distinct stations heard, on the Today and Month pages, per station, by hour and in the midnight report. Each search and rescue message is logged under the new `NAVTEX` category, and the hook gets it when `on NAVTEX D` is checked (on by default). NAVTEX gives no "nothing decoded in an hour" warning: its stations are quiet most of the time.

## What is new in 0.4.12
- **DSC: a KM column** in the message list: the calling station's distance from your location, as known when the call was received (stored with each call since the day files' version 2). It is shown when the view has room for it, before the SRC column. Older calls whose station position was unknown then can get it with DSQrust's `tools/add-from-km.py` (it works on ShellSDR's DSC folder too); files not run through it are read as they are.

## What is new in 0.4.11
- **Scheduler "Then":** a Record job can say what to tune to when its recording ends. `None` stays as before, `Previous Tune` goes back to the Tune only job that fired last before it (e.g. DSC watch after a fax), or any other job of the list is chosen, whose bookmark is tuned. The radio is only tuned, nothing more is recorded, and the source stays on. Not when you stopped the job, nor when another job starts at that moment. The job list marks it with `▲` (Previous Tune) or `↴` (a chosen job).
- **The tuning in effect is marked:** the Tune only job (or "Then" target) the radio was last set to shows `●` in the normal text color, as a recording job shows `●` in the accent color, until you retune or another job takes over. Its state reads `Tuned since ...`, with `(after <job>)` when "Then" set it, and the Report logs `Then <job> (after <job>)`.
- Switching the Scheduler on (or activating a list) restores a "Then" too, when it was set later than the last Tune only job fired.

## What is new in 0.4.10
- **DRM in a VFO:** a new VFO type, `DRM`, receives Digital Radio Mondiale shortwave broadcasts, live or from a baseband recording. Put the VFO on the DRM channel's center (DRM frequencies are whole kHz, so the VFO snaps to 1 kHz); the programme plays as the VFO's audio and is recorded as its native recording (WAV). AAC and Opus services play out of the box; **xHE-AAC** services play when the system has the Fraunhofer FDK AAC library (`libfdk-aac2`, see below).
- **The DRM view** (Work Area): the channel's spectrum and waterfall as in the Voice view, the receiver's lights (IO, time, frame, FAC, SDC, audio), SNR and MER, the robustness mode, bandwidth, interleaving and QAM, delay and Doppler; the **services** of the multiplex as buttons (a click decodes another one, without restarting the receiver); the service's label, codec, bit rate, country and language and the broadcast's clock; how many frames decoded; the **text messages** heard; this session's recordings.
- **Settings:** `Service` (1 to 4, also from the view) and `Passes` (1 to 3: more decoding passes of the main channel gain a few tenths of a dB on weak signals for more CPU).
- **Better than plain Dream on weak signals:** the decoder (DBL-DRM, built on Dream 2.2 with the fixes of the sdroxide project) keeps its lock through short fades instead of starting the search again (twice the FAC frames on weak recordings), runs at 24 kHz (a third less CPU for the same decode) and evens out the input level itself. Below about 8 dB SNR a 16-QAM broadcast does not decode with any receiver.
- The decoder is `libdbldrm.so.1`, loaded like `libfax.so.1`: without it the `DRM` type is shown as unavailable and **ShellSDR** runs as before.

## What is new in 0.4.9
- **Bandplans:** the bands of a bandplan are drawn in one row at the bottom of the spectrum, colored by type, as in SDR++. Where bands overlap, their names are listed side by side instead of over each other. A new **Bandplan** module turns it on and off and chooses the plan and its colors. **Mixed** (SDR++'s worldwide plan) is built in; SDR++ bandplan files dropped into `~/.config/ShellSDR/bandplans/` are offered too.
- **Mix and match themes:** a theme is now three parts chosen independently: the UI theme (`Theme:` in Global Controls, `t`), the waterfall colors (`Colors:` in the Waterfall title, click or `T`) and the bandplan colors (in the Bandplan module). Each of the last two is **System** (the theme's own) or any other, e.g. Candy with the Retro waterfall. New waterfall colors: **Iron**. Your own go in `~/.config/ShellSDR/themes/` as `name.json`, `name.waterfall.json` and `name.bandplan.json`; old theme files still work.

## What is new in 0.4.8
- **Pictures as pictures in the window:** in the window (`--gui`), FAX pictures, MFSK pictures and the MFSK waterfall are now painted at pixel resolution, like the spectrum and the waterfall, instead of the terminal's half blocks. This works in a window into a sharing ShellSDR too (the pictures travel compressed, at most twice a second), when both ShellSDRs are 0.4.8 or newer.

## What is new in 0.4.7
- **HFDL in the Report:** HFDL messages are counted live and from files, by severity, by station and by hour, with the frames that failed their check. Two new measures: **planes seen** (distinct aircraft heard) and **stations received** (distinct ground stations heard), for the day, the month and the lifetime, kept in `<profile>_seen_YYYY-MM.json` next to the other report files (live reception only). HFDL alerts go to the log (category `HFDL`): emergency and caution as warnings, watched aircraft as info; the hook gets emergency and caution alerts (`on HFDL alerts` in Settings, on by default). The panel, Today, Month, Lifetime and the midnight report show them.

## What is new in 0.4.6
- **HFDL sensitivity:** each channel is demodulated twice with different settings and the copy of a frame that checks is kept. On five real recordings this decodes about 6% more frames than one demodulator (1058 against 999; dumphfdl 1040 on the same recordings), at about twice the receiver's CPU.

## What is new in 0.4.5
- **HFDL in a VFO:** a new VFO type, `HFDL`, decodes every HFDL channel of a band at once (aeronautical HF data link: ACARS, CPDLC, ADS-C, MIAM and the link messages), live or from a baseband recording. Put the VFO on a band center and set its `Span` (280 kHz by default, enough for the widest band); the channels inside it are found from the ground-station table. `F9` > Tools > `Add HFDL band bookmarks` adds a bookmark list `HFDL` with the 13 band centers.
- **The HFDL view** (Work Area, as the DSC view): the channels with their state (silent, activity, decoding), frames, errors and last frame; three tabs: **Messages** (time, severity, frequency, aircraft, flight, type, subject; details beside or below), **Aircraft** (ICAO address, registration, flight, type, last position and its distance, last frequency, messages; watched aircraft marked) and **Ground stations** (the system table with what was heard). Keys `F1` to `F9` as in the DSC view: save, views, watch, copy, details, search, follow, menu.
- **Alerts:** emergency and caution content (keywords you can edit, CPDLC MAYDAY / PAN PAN, ADS-C emergency reports) and watched aircraft give a banner, the status bar mark, a bell and an optional desktop notification. Link traffic and the blocks of an ACARS message joined later are stored but hidden by default (`n`, `j`).
- **Day files:** every message is stored, one NDJSON line per message (`YYYY-MM-DD.ndjson` in the VFO's `Messages` folder, the recordings folder by default), with what was known at reception; another ShellSDR writing the same folder shows up live.
- **Your location** is now one setting for the whole program (`[location]` in the profile), used by DSC and HFDL for distances; a DSC location from an older profile is taken over once.
- **Enrichment (optional):** name an aircraft file (OpenSky `aircraftDatabase.csv`), an airlines file (OpenFlights with a header) and an airports file (OurAirports `airports.csv`) in the Aircraft menu, and messages show the aircraft's type, operator, airline and route airports with distances. **Online lookups** at hexdb.io and adsbdb.com can be switched on separately (both off by default): aircraft and routes are asked at most once a second per service and cached (`lookup-cache.ndjson`) for display only.
- A recording's center frequency is also read from names with `kHz` or `MHz` (`8902.5kHz`, `8.9025MHz`).

## What is new in 0.4.4
- **An application icon:** the window (`--gui`) shows the ShellSDR icon (`assets/icon/shell-sdr-icon.svg`, compiled in). Both packages install it (`share/icons/hicolor/scalable/apps/shellsdr.svg`) with menu entries in `share/applications/`: `ShellSDR` (the window, in a build with the GUI) and `ShellSDR (terminal)` (every build), so the desktop's menu and dock show the icon for either.

## What is new in 0.4.3
- **Compression you can see and change:** the Network source's `Audio` row is now `Compression` (Opus 16 to 96 kb/s, or Off: PCM). What a connection actually uses is shown on both ends: in a window's bar (`Audio [Opus 32 kb/s]`), in the status bar of a running headless stream (`Network: Opus 32 kb/s`), and on the sharing ShellSDR in the viewer line and its status bar (`Shared: viewer 10.0.0.2, Opus 32 kb/s`), so a window shows it on the shared screen too. When Opus was asked for but cannot be had, it says why: `PCM 768 kb/s (no libopus on the server)` or `(no libopus here)`.
- **Changed while connected:** a click on the window bar's `[Opus 32 kb/s]` (or `Alt+C`) steps the compression, a right click steps back; on a running headless stream the `Compression` row does the same. The audio switches without reconnecting, with a 0.4.3 server; an older server reconnects (a stream) or says it changes only on a new connection (a window).
- **A window's own bar:** a window into a sharing ShellSDR keeps one line at the top for what stays on this side: `[Back]` (also `F12`, or `Ctrl+]` where the keyboard has `]`), the compression, and the audio heard here: `[Mute]` (`Alt+M`) and the volume `[-]` / `[+]` (`Ctrl+Up` / `Ctrl+Down`). Every other key and click goes to the shared screen, whose own Mute and volume are the server's speakers.
- **Start opens the window:** on a Network source pointing at a sharing ShellSDR, Space or `[Start]` opens its window (there is no stream to start), as `[Open window]` does.
- Fixed: `Ctrl+]` did not leave a window in `--gui`.

## What is new in 0.4.2
- **ShellSDR in a window:** `shellsdr --gui` is the same ShellSDR as in a terminal (the profile, the radio, every module, sharing, the Network source), drawn in a graphical window: the same screen and keys, with the **spectrum and the waterfall at the window's pixel resolution, and the Voice view's channel spectrum, channel waterfall and audio waterfall too** (with the filter edges). The window's own keys: `Ctrl+=` / `Ctrl+-` the text size, `Ctrl+0` back to normal; closing the window is quitting (it asks first while running, as `q` does). Its size and text size are kept in `~/.config/ShellSDR/gui.toml`.
- A window into a sharing ShellSDR opened from it (Network source, `[Open window]`) gets the same pixel plots.
- While a popup or dialog is open over the plots they are drawn as cells (the dialog stays readable).
- In both packages; without a desktop `--gui` says what is missing and exits (the terminal version needs none of it).
- Fixed: a Network source that asked a headless server and then pressed Start at once could be refused as busy.

## What is new in 0.4.1
- **A window into a running ShellSDR:** a ShellSDR with its TUI (e.g. on the Pi in tmux) can be shared, and another ShellSDR shows its screen and works it like a remote desktop, with its audio. Everything keeps running where the radio is: the source, the decoders, recordings, the schedule, the Report; the window is only a window. One focus for both sides: a key or a click from either acts on the same screen, each side laid out for its own size.
- **Sharing:** at the end of the Source module (every kind): `Share: [On]`, `Listen` (`127.0.0.1:7373`, only this machine; `0.0.0.0:7373` for the network), `Token` (the secret a viewer must give), the status (`waiting`, or the viewer and its size), and while a viewer is connected `[ ] Mute while viewed` (the audio here, the viewer hears it either way) and `[Disconnect]`. Saved in the profile: a profile with Share on shares from the start. The status bar shows `Shared: viewer <ip>`, the Report logs viewers coming, leaving and refused. A viewer cannot quit the program.
- **Viewing in a terminal:** the Network source (0.4.0) tells a sharing ShellSDR from a headless server: enter its address and token, and `[Open window]` shows its screen in this terminal. `Ctrl+]` comes back (this ShellSDR kept running underneath), `Ctrl+Up` / `Ctrl+Down` set the window's volume (0.4.3: a bar with `[Back]`, `F12`, the compression, the local Mute and volume).
- **Viewing in a graphical window:** see 0.4.2 (`shellsdr --gui` became the whole ShellSDR in a window). The window loads its display libraries only when it opens, so the package runs on a Pi without a desktop too; there `--gui` says what is missing (no `DISPLAY` / `WAYLAND_DISPLAY`, or the X11 / Wayland / OpenGL libraries: `libx11-6`, `libxkbcommon-x11-0` or `libwayland-client0`, `libegl1`, all on a desktop system already) and exits.
- One viewer at a time; the traffic is not encrypted (an SSH tunnel for the internet, as for the Network source).

## What is new in 0.4.0
- **Network source:** a ShellSDR can listen through another one. On the machine with the radio run `shellsdr --serve` (headless, no TUI); on the other choose **Kind: Network** in the Source module, enter the server's address and token, pick its device and press Start. The server runs the SDR and the DSP; the client gets the spectrum (1024 bins, the peak of each group kept), the VFO view, the decoders' input and the audio, compressed with **Opus** (16 to 96 kb/s, or uncompressed PCM), and sends tuning, mode, gains and the other settings back. Decoding (DSC, FAX, Digital), recording, bookmarks, the schedule and the Report work on the client as with a local radio. A native (audio) recording is made from the audio received; a baseband recording needs the radio's machine.
- **The server:** `shellsdr --serve` listens on `127.0.0.1:7373` (only this machine); `--serve 0.0.0.0` (or an address, `host:port`) for the network, with `--token SECRET` so that only who knows it can use the radio. One client at a time; the SoapySDR devices are offered, and `--serve-file WAV` (repeatable) also offers a baseband recording, played in a loop, for testing without a radio. `Ctrl+C` stops it and releases the device. The traffic is not encrypted: over the internet use an SSH tunnel (`ssh -L 7373:localhost:7373 pi4`, client server `localhost`).
- **Opus** is the system's **libopus** (`libopus0`, installed on most systems), loaded at run time; without it both ends fall back to PCM (about 0.8 Mb/s).
- **Upgrading:** a profile saved with the Network source selected needs 0.4.0 (an older ShellSDR opens it read only).

## What is new in 0.3.0
- **Module pages in the Work Area:** Bookmarks, Schedule and the new Report have a page that takes the Work Area (the VFO's tab, or its half in Split) when you open it with the module's button (`[Manager]`, `[Report]`) or `o`. `Esc` in the page gives the Work Area back to the VFO. Focusing a module never switches the Work Area.
- **Bookmarks:** the panel keeps the list, Find, the bookmarks and **[Quick Add]** (the active VFO into the list, no editor). The **Manager page** has the lists (with their strip visibility and buttons), a table with every column, the selected bookmark in full (with the jobs that use it), and function keys: F2 Add, F3 Edit (the editor is drawn in the page), F4 Copy and F5 Move to another list, F6 Tune, F7 Find, F8 Delete.
- **Schedule lists:** jobs live in named lists and **only the active list runs**, so you can plan e.g. a day of faxes and go back to DSC tracking with one `[Activate]`. Existing jobs become the list "Default". The **Manager page** has the switches, the lists, the job table with every column, a day **timeline**, the selected job's **last runs** (from the Report), and F2 Add, F3 Edit, F4 Copy, F5 On/Off, F6 Move, F8 Delete.
- **Switching the Scheduler on (or activating a list) brings back the current job:** a recording whose window is open starts again (also one you stopped), else the Tune only job that fired last is applied again, so casual listening with the scheduler off does not lose your place.
- **Report:** a new module for mostly unattended operation. The panel shows the uptime, the station the VFO is on and for how long, what was decoded today, free disk space and the newest problem. The page has **Today** (running times, work done live and from files, stations with their noise floor, activity by hour, health, the day's pictures), **Month**, **Lifetime**, **Log** (every event, filtered) and **Settings**. Logged are starts, quits and crashes, the source, bookmarks tuned, scheduled jobs (also ones that decoded nothing), recordings, DSC distress and urgency calls, fax and Digital pictures, and health: disk low, CPU hot, Raspberry Pi throttling, DSP overload, dropped IQ, the clock not synchronised, a noise floor 6 dB off its week. A **watchdog** restarts a SoapySDR source that stops delivering samples.
- **Report files** go to a folder of your choice (Settings: a NAS works; changing it offers Move or Start fresh), named by the profile: `default_report.v1.json`, `default_log_YYYY-MM-DD.log`, and at midnight `default_report_YYYY-MM-DD.md`, the day as Markdown with its pictures. Days follow local time or UTC (a switch); retention is configurable.
- **Event hook:** a command run for chosen events (errors, warnings, DSC alerts, health), e.g. a phone notification with Simplepush: `curl -s --data-urlencode "key=XXXXXX" --data-urlencode "title=ShellSDR $2" --data-urlencode "msg=$3" https://api.simplepush.io/send` (`$1` level, `$2` category, `$3` text; also `SHELLSDR_*` environment variables). `[Test the hook]` in Settings tries it.
- **Upgrading:** the schedule moves to `<profile>.schedule.v3.json` (the 0.2.x `.v2.json` is read once and kept, so a 0.2.x build still works with it).

## What is new in 0.2.7
- **Digital picture names follow the recording template:** a received picture is saved as `pictures/pic_` + the VFO's recording name at the picture's time (e.g. `pic_20261122-225707_digital_3955000Hz.png`), so two Digital recordings at the same time no longer write over each other's pictures. The `pictures/` subfolder is unchanged.

## What is new in 0.2.6
- **[Max] playback of a baseband file:** the File source has a **[Max]** button beside [Start]: the file plays as fast as the computer can decode it, for a recording you want decoded now (fax, DSC, Digital). The position line shows the speed reached (`▶▶45×`); **[1×]** returns to real time, Stop ends it. Nothing is played to the speakers at Max (recordings still get every sample), the spectrum and waterfall show every so many frames instead of scrolling faster, and the times of the decoded calls, marks and pictures are still the file's. A 30 min Shortwave Radiogram (minimized baseband) is decoded in about 40 s on a desktop PC; a 250 kHz baseband with a Voice VFO plays at about 8×.

## What is new in 0.2.5
- **Digital modes: MFSK with pictures and RSID** (e.g. Shortwave Radiogram, VOA Radiogram style broadcasts, amateur MFSK): set a VFO's `Type:` to **Digital** and tune it to the dial (the AM carrier of a broadcast, or the USB dial). Modes MFSK-4, 8, 11, 16, 22, 31, 32, 64, 128, 64L and 128L; `Carrier:` is the signal's audio offset (default 1500 Hz, or click the view's waterfall).
- **RSID** switches mode and carrier by itself, as in fldigi, and the text gets fldigi's marks as blue highlighted italic paragraphs (Obsidian): `==🔵*Before RSID: <<2026-11-18T18:51Z MFSK-32 @ 15770000+1496>>*==`, then `New RSID: ...`. An RSID of a mode ShellSDR does not decode yet (BPSK31, Olivia...) is only noted.
- **Pictures** (`Sending Pic:199x145C;`) are shown beside the text as they arrive; older ones with Left/Right.
- **Sideband:** `Upper`, `Lower` or `Both`. For an AM broadcast where one sideband is congested, take the other; `Both` locks onto the AM carrier and uses both sidebands as diversity (on a real Radiogram it found every RSID and picture, where one sideband missed some).
- **No garbage in the hiss:** a squelch on the decoder's quality (on by default, F7/F8 change it, 0 is off) keeps noise out of the text.
- **Saving:** the Digital recordings folder (`Dir:`) is the root. **[Record]** with Native writes a Markdown file that grows as the text arrives, pictures in its `pictures/` folder, linked in the paragraph after their `Sending Pic:` line. Without recording (or a `Tune only` job) everything is decoded and shown but nothing is written; **F2** saves the session so far the same way.
- It decodes straight from the IQ (no audio is made). The decoder is fldigi's, ported to Rust; ShellSDR is therefore under the **GPL v3 or later** from this version (see License).

## What is new in 0.2.4
- **One folder for everything a decoder writes:** F2 Save of a fax picture writes to the FAX recordings folder (`Dir:`); the separate `Pictures:` folder is gone.
- DSC writes its day files (`.ndjson`) to the DSC recordings folder when `Messages:` is empty, and Save offers the message folder. Messages from before stay in `~/.local/share/ShellSDR/dsc`: move them, or set `Messages:` to that folder.
- A `~` in `Dir:` now means the home folder for recordings too (it made a folder named `~`).
- The screen is no longer left half drawn after Start with an SDRplay device.

## What is new in 0.2.3
- **A recordings folder per VFO type:** the `Dir:` row of the VFO panel sets the folder of the VFO's type (Voice, DSC, FAX), so DSC baseband recordings and fax pictures can go to different folders. A type without its own folder uses the common one (`recordings_dir` in the profile, default `~/ShellSDR/recordings`).

## What is new in 0.2.2
- **Weather fax** (HF radiofax, e.g. DWD Hamburg 3855, 7880, 13882.5 kHz): set a VFO's `Type:` to **FAX** and tune it to the fax's published frequency (the receiver listens in USB 1.9 kHz below, so you hear the fax as usual). The Work Area view shows the picture as it comes in: with Unicode half blocks on any terminal, or as a real picture on terminals with the Kitty graphics protocol (Kitty, WezTerm, Ghostty; F3 switches).
- A new picture starts at each fax's START tone and is aligned on its phasing lines; a STOP tone ends it. Older pictures stay in memory (up to half of the computer's memory) and can be paged with F7/F8.
- **Straightening:** the slant (the sample clock error) is measured automatically every 100 lines; the status line says `Slant: measuring` until it is found, then the picture is redrawn straight. F4/F5 step the correction by hand (0.1 or 1 ppm), F6 switches Auto off and keeps the value.
- **F2 Save** writes the picture on screen to a PNG in the recordings folder (`Dir:` in the VFO panel) and frees the memory before it. **[Record]** with Native writes each fax to its own PNG in the recordings folder, line by line (the file opens at any time); a change of the correction rewrites it straight. The scheduler can record faxes too.
- Try it without a radio: `cargo run --release --example fax_baseband -- fax-audio.wav fax_3855000Hz.wav 3855000` makes a baseband file from a fax audio recording (USB, 1.9 kHz carrier) for the File source.
- The fax decoder is the [FAX library](https://github.com/darauble/radio_fax_decoder) (C++), loaded from `lib/shellsdr/libfax.so.1`. Without it the FAX type is shown as unavailable.

## What is new in 0.2.1
- **DSC decoder** (maritime Digital Selective Calling, ITU-R M.493): set a VFO's `Type:` to **DSC** and tune it to a DSC frequency (e.g. 2187.5, 8414.5 or 12577.0 kHz). It decodes straight from the IQ (no audio), and every call is written to `<folder>/YYYY-MM-DD.ndjson` (the `Messages:` folder in the VFO panel; empty = the DSC recordings folder, `Dir:`; until 0.2.2 `~/.local/share/ShellSDR/dsc`). Its Work Area view is the DSC decoder screen: the channel status, today's messages, the details (country, station names, positions and distances), alerts for distress (and urgency, if chosen), search, distress-only filter, follow/hold, save and copy.
- The DSC view is driven by **function keys** (F1 help, F2 save, F3 detail layout, F5 copy, F6 details, F7 search, F8 follow, F9 menu with your location, the aprs.fi ship lookup and the alert settings). ShellSDR itself uses no function keys.
- Two instances (both RSPduo tuners) can write to the same message folder; each view shows both. Only today's messages are shown; older day files stay in the folder.
- Scheduler: a DSC job's messages are always recorded; `Tune only` keeps DSC until another job or you change it, `Record` switches back when it ends (and can add the baseband).

## What is new in 0.2.0
- **VFO types**: a VFO has a `Type:` (only **Voice**, the audio demodulators, in 0.2.0; a **DSC** decoder is planned for 0.2.1). Every type keeps its own settings, so switching back and forth restores them.
- **Work Area**: the spectrum side now has a second view, the active VFO's own: for Voice a zoomed channel (fine click-to-tune for CW/SSB), an audio waterfall, level/SNR/AGC meters and this session's recordings. Show it as a tab (`w` switches) or side by side with the spectrum (`l`, or `[Tabs]`/`[Split]` in the Global bar).
- **Recording**: record the VFO's native output (audio), the baseband, or both at once. **Minimize baseband** keeps only the VFO's channel at the lowest rate it decodes from (e.g. 15.6 kHz for AM instead of 2 MHz); opening such a file puts the VFO back on it. Without `$t` in the name template, files end in `_n` (native) or `_b` (baseband). The template's times are UTC; a `Z` after the seconds (`$h$m$sZ`) tells other programs so.
- **Scheduler**: each job is `Tune only` or `Record` with Native and/or Baseband, and switches the VFO to its bookmark's type for the run.
- **Bookmarks** store the VFO type and its settings; the editor is built from the type. Bookmarks of a type your build does not have (borrowed from someone else's build) are kept and shown as `?Name`, but cannot be tuned.
- **Upgrading from 0.1.x** is automatic: the profile is backed up as `<profile>.toml.0.1.0.bak` and converted; bookmarks and schedules are converted into new files (`bookmarks.v2.json`, `<profile>.schedule.v2.json`), and the 0.1.x files are left untouched for an older ShellSDR. A file written by a newer ShellSDR is opened read-only (the status bar says so).
