y# ShellSDR Specification

A terminal (TUI) SDR receiver and recorder for Linux, optimized for Raspberry Pi (including Pi 3, 1 GB RAM). Inspired by SDR++ (feature model and DSP ideas) and tuiner (Rust/Ratatui reference), with a multi-VFO, recording-focused design and a strict TDD workflow.

Status: decisions locked from the first review round. Remaining defaults are marked DEFAULT and can be revisited; they are not blockers.

Progress (2026-10): Steps 0a-5 are done and user-confirmed on hardware (RSPduo): crate skeleton, SoapySDR spike, TUI layout/nav, Source module, Master VFO with the full SDR++ DSP chain + real source + cpal audio, themes (external JSON) + persistence, scrollable panel, editable center frequency, the Step 3.7 usability batch (reusable selection popup, Source device dropdown with re-probe, VFO mode dropdown, per-VFO audio output incl. PipeWire-sink routing), persistence (center/VFOs/theme/toggles/volume/selected device + per-device source settings), the Power Spectrum (Step 4), and the Waterfall (Step 5). 291 unit tests, clippy clean. Next: Step 6 (secondary VFOs; planned as version 1.0.0, section 37). See HANDOVER.md for the full orientation and the exact resume point.

Version 0.2.0 (2026-11-21, DONE, CONFIRMED 2026-12-07): VFO types, the Work Area, native/baseband recording with minimizing, schema-driven bookmarks v2, the scheduler's Tune only / Record, versioned files with migration from 0.1.x, `lib/shellsdr` in the packages. See section 13 (as built). 658 tests, clippy clean.

## 1. Goals and non-goals

### Goals
- A fast, low-footprint TUI SDR receiver and recorder that runs comfortably on a Raspberry Pi 3 (1 GB RAM).
- Device access through SoapySDR, so any SoapySDR-supported device works. Primary target: SDRplay RSPduo.
- Multiple VFOs (radios) sitting at offsets within one source's band, in a single DSP graph. Each VFO has its own processor (audio demod or, later, a decoder), audio output device, and recorder.
- Per-VFO audio and (Master-only) baseband recording, with a bookmark-driven recording scheduler (one Schedule module per instance) and WAV metadata (RIFF comments).
- Baseband file playback as an alternative source, reading center frequency from the RIFF comment.
- Keyboard-first operation with full mouse support, under a strict "no hidden shortcuts" rule.
- Selectable low-fi mode: power spectrum and waterfall can each be turned off to save CPU.
- Extensible toward decoder plugins (DSC, Navtex, WeFax) modeled as VFO processors.

### Non-goals (v1)
- No RSPduo dual-tuner / master-slave within a single process. Two tuners are used by running two ShellSDR instances, one per tuner (mirrors the user's existing SDR++ workflow).
- No digital-mode decoders shipped in v1 (but the architecture reserves the VFO-processor seam for them).
- No network streaming / server mode.
- No online frequency database / bookmark sync. Bookmarks are local.

## 2. Target platform and performance budget

- OS: Linux (Raspberry Pi OS and desktop Linux).
- Hardware floor: Raspberry Pi 3, 1 GB RAM, quad Cortex-A53.
- Delivered builds (`tools/dev build release <arch>`, `docker/Dockerfile.base` shared with DSQrust + `docker/Dockerfile.build`, output `dist/shellsdr-<version>-<arch>.tar.gz`):
  - `x64` (x86_64): oldest supported system Ubuntu 24.04 (also runs on Debian 13+); built natively on `ubuntu:24.04`.
  - `arm64` (aarch64): oldest supported system Debian 13 Trixie / Raspberry Pi OS 13 64-bit; cross-built on `debian:trixie`.
  - 0.2.0: the tarball also carries `lib/shellsdr/` for VFO-type libraries (13.10).
  - No 32-bit armhf build. The packages are compiled only, not run under emulation.
  - Runtime dependencies on the target: `libsoapysdr0.8`, `libasound2t64`, glibc 2.39 or newer, plus the SoapySDR module for the device.
- Performance principles:
  - A small fixed set of long-lived threads: UI thread, DSP thread, plus audio-output (cpal) and recorder-writer worker threads. No thread-per-block.
  - Single DSP graph. VFOs are consumers that sit at an offset in the band; adding/removing/enabling a VFO adds/removes a consumer, it does not spawn a separate graph.
  - FFT runs at a fixed, modest frame rate (DEFAULT 15 fps), decoupled from the sample rate (SDR++ reshaper approach).
  - Low-fi mode disables the FFT branch entirely (not merely hidden) when both spectrum and waterfall are off: zero FFT CPU cost.
  - Each VFO decimates the wideband IQ to its channel rate as early as possible.
  - Disabled VFOs consume no CPU (their channelizer + processor are torn down).
  - Bounded channels with backpressure; spectrum frames drop-oldest when the UI is behind.

## 3. Technology choices

- Language: Rust (edition 2024). Toolchain present on dev machine: cargo 1.100; the build images pin Rust 1.100.1.
- TUI: `ratatui` + `crossterm` with mouse capture enabled.
- Theming: a `Theme` maps semantic UI roles (idle/selected/editing field states, border/border-focused, text/dim/accent, OFF note) and a waterfall gradient (RGB color stops) + spectrum line color to concrete colors. Themes are selectable and persisted. Built-ins: Default, and "Retro terminal" (black / dark-green #005000 / bright-green #00FF00 / yellow #FFFF00), whose waterfall gradient reuses SDR++'s Zalias colormap stops. The renderer references theme roles, never hardcoded colors. Field states: idle = gray/dark-green, selected = white/bright-green, editing = yellow background + black text; the highlighted frequency digit is black-on-white.
- Inter-thread messaging: `crossbeam-channel`.
- SDR device I/O: SoapySDR. Binding choice to be finalized by a throwaway spike (see 3.1 and step 0b). Leaning toward the lower-level `soapysdr` crate because it exposes named gain elements (IFGR/RFGR) and bandwidth lists directly.
- DSP: custom, modeled on SDR++'s block/stream idea, NOT FutureSDR. Single graph with a wideband fan-out (splitter) feeding: the FFT branch and each VFO's channelizer. Behind a trait boundary (`SdrSource`, `Vfo`, `VfoProcessor`, `SpectrumSink`, `Recorder`) so components are unit-testable and a decoder can be slotted in later.
- FFT: `rustfft` (pure Rust, NEON-friendly on aarch64).
- Resampling/filters: hand-rolled DSP ported from SDR++: polyphase rational resampler (`dsp::resampler`, deep stopband), cascaded decimate-by-2 channelizer (`dsp::channelizer`), FIR low-pass (`dsp::fir`), NCO (`dsp::nco`), AGC (`dsp::agc`), DC blocker. (An earlier `rubato` dependency was removed: its linear-interpolation stopband was too shallow versus SDR++.)
- Audio out: `cpal` (per-VFO output device selection). On Linux/PipeWire, individual PipeWire sinks (which the ALSA layer does not expose by name) are listed via `pactl` and opened through the generic `pipewire` PCM with the `PIPEWIRE_NODE` environment variable pinned to the sink's node name (`engine::audio_target::AudioTarget`).
- Config: `serde` + TOML. `--config <name>` (→ `~/.config/ShellSDR/<name>.toml`) or `--config-path <path>` flag; default directory `~/.config/ShellSDR` on Linux.
- WAV/RIFF: custom writer and reader. Metadata via RIFF `LIST`/`INFO` `ICMT` as `key=value` lines. Reader needed for baseband playback (SDR++ has only a writer).

### 3.1 SoapySDR binding decision (LOCKED, verified by step-0b spike)
Decision: use the `soapysdr` crate (0.5.x, which targets SoapySDR 0.8). Not `seify`, not raw `sdrplay_api`.

Verified on the dev machine (SoapySDR 0.8.1, SoapySDRPlay module 0.5.1, RSPduo serial 22340A6E34):
- Enumeration exposes the RSPduo mode variants as distinct devices via the `mode=` arg: `ST` (Single Tuner), `DT` (Dual Tuner), `MA` / `MA8` (Master), and Slave when a master is active. Instance separation and master/slave selection is therefore just choosing the right device args, e.g. `driver=sdrplay,mode=ST` or `mode=MA` / slave. This is richer than SDR++'s hardwired single-tuner path.
- IFGR and RFGR are independently controllable named gain elements (`list_gains` -> `["IFGR","RFGR"]`), ranges `[20,59]` dB and `[0,9]` respectively; overall gain range `[0,48]`. So separate IF/RF gain control needs no raw-API fallback.
- Sample-rate ranges, filter-bandwidth list (0.2/0.3/0.6/1.536/5/6/7/8 MHz), antenna list (Tuner 1 50 ohm / Tuner 1 Hi-Z / Tuner 2 50 ohm), and frequency range are all queryable.
- AGC supported (`has_gain_mode` = true); device settings readable/writable: `rfgain_sel`, `agc_setpoint`, `biasT_ctrl`, `rfnotch_ctrl`, `dabnotch_ctrl`, `iqcorr_ctrl`.

SDR++ is not a reference for the binding (it links `sdrplay_api` directly), only for which controls matter. The device layer will wrap `soapysdr::Device` behind the `SdrSource` trait.

## 4. RSPduo dual-instance behavior (verified)

SDR++'s SDRplay module simply calls `sdrplay_api_GetDevices()` and lists whatever it returns; it always opens in `RspDuoMode_Single_Tuner`, tuner A, one instance (`Max instances = 1`). The "second instance only sees Slave" behavior is produced by the sdrplay_api service, not by SDR++ logic: once the first process selects the RSPduo in a mode, the service constrains what the next process may enumerate/open. SoapySDRPlay sits on the same `sdrplay_api`, so ShellSDR inherits the same behavior for free.

The step-0b spike confirmed SoapySDRPlay surfaces the modes as separate enumerable devices via the `mode=` arg (ST / DT / MA / MA8, and Slave once a master runs). ShellSDR's rule: enumerate exactly what SoapySDR returns and present that, label and all; do not special-case master/slave. A user picks the Master device in instance 1 and the Slave in instance 2 (each with its own `--config`), reproducing the existing SDR++ workflow, and gaining explicit master/slave selection that SDR++ lacked.

## 5. Screen layout

```
+----------------------------------------------------------------------------+
| Global: [Start/Stop] Vol[####----] [x] Mute [Spectrum:ON] [Waterfall:ON]   |
|  Freq: 1 4 5.5 0 0 0 0 0 Hz [Center|Free] Theme Panel:[◂ 32 ▸] [?] Help   |
+------------------+---------------------------------------------------------+
| LEFT PANEL       | RIGHT PANEL                                             |
| (TAB-cycled      |  +---------------------------------------------------+  |
|  modules;        |  | Bookmarks row(s): centered text labels            |  |
|  each            |  +---------------------------------------------------+  |
|  collapsible)    |  | Power spectrum (tunable freq range on X)          |  |
|                  |  | VFO markers overlaid; active VFO framed            |  |
| [-] Source       |  +---------------------------------------------------+  |
| [-] Radio        |  | Waterfall                                         |  |
| [-] Bookmarks    |  +---------------------------------------------------+  |
+------------------+---------------------------------------------------------+
| Status bar: device, sample rate, VFO summary, record state, messages       |
+----------------------------------------------------------------------------+
```

- Left panel width: 32 columns by default (also the minimum: the module rows are laid out for it), up to 96, in steps of 2, set with the Global bar's `Panel:` stepper (6.3). The right side always keeps at least 40 columns: on a narrower terminal the panel shrinks to fit, but the requested width is kept (and persisted as `left_panel_width`), so widening the terminal brings it back.
- Spectrum/Waterfall OFF: area stays visible, drawn black with a centered `OFF` note; the FFT branch is disabled when both are off.
- Bookmark strip: centered text only, no background fill, not drawn inside the spectrum. Row count user-selectable (1..10). Details in section 9.
- The active VFO is indicated by a highlighted frame, like any other active/focused area.
- 0.2.0: the right side becomes the Work Area, tabbed or split with the active VFO's type view (13.5).

## 6. Interaction model

### 6.1 Control visibility invariant (hard rule)
Every action has a visible, focusable, and mouse-clickable control. Keyboard shortcuts are accelerators for those visible controls; no action is reachable only by an unlabeled shortcut. Each review step verifies this for any UI it adds.

### 6.2 Navigation
- `TAB` / `Shift+TAB`: cycle focus across focusable regions: Global Controls bar, then left-panel modules (Source, Radio, Bookmarks, Schedule; a folded module's title shows a summary in brackets: source kind, active VFO, selected bookmark list, scheduler On/Off). Global Controls is a TAB stop so it is operable without a mouse.
- Arrows: move within the focused region/module. Within Global Controls, arrows move between buttons; `ENTER` activates the focused button.
- `ENTER` + arrows: list-selection mode inside a module (devices, VFOs, bookmarks). Arrows move selection, `ENTER` commits, `Esc` cancels.
- Mouse: every actionable element is clickable; spectrum is click-to-tune; scroll wheel adjusts the highlighted frequency digit and steppers. Rules (Step 3.13): left press acts (not release); a click focuses the region, selects the field and activates it like `ENTER` (toggles flip, list fields open their popup, editable fields enter edit mode); a click on a frequency digit edits that digit; popup items apply on click, a click outside a popup dismisses it, the wheel moves its highlight; clicking elsewhere is a focus-out that commits an in-progress edit; the wheel changes a value only on the already-selected control (no scroll hijacking), otherwise it scrolls the left panel; wheel on a frequency digit acts like Up/Down (tunes at once since 0.4.34-b, section 40). Only click/wheel/drag reporting is requested from the terminal (no any-motion tracking). Hold `Shift` while dragging to use the terminal's own text selection.
- Click-to-tune (Step 3.16): a left click anywhere in the spectrum plot (trace area and its frequency ruler) or the waterfall tunes the active VFO to the frequency under the clicked column, per the Center/Free mode (6.3). The clicked frequency is snapped to the active VFO's `Snap` interval (SDR++ snaps the same way). The dB label gutter left of the plot is not a target, and a display that is OFF is not clickable. The spectrum, the waterfall and the bookmark strip share one plot geometry: the same `PLOT_LEFT_COLS` gutter (fixed-width dB labels) and the same column-to-frequency mapping (`spectrum::freq_to_col` / `col_to_offset`), so a signal, its trace, the VFO marker and its bookmark label are in the same column. A pending center or VFO frequency edit is committed first (focus-out), but the frequency is read from the frame the user clicked on. One terminal column is `span / plot columns` wide (about 25 kHz for 2 MHz on 80 columns): use the frequency digits or the wheel for finer steps. Since 0.4.34-b the wheel over the plot tunes by the VFO's Step, Ctrl+wheel zooms, and a zoomed plot maps its columns to the zoomed window (section 40). Not yet: dragging the VFO.
- Collapse: the focused module responds to `+`/`-` and a clickable `[+]`/`[-]` glyph in its header, collapsing to header-only or expanding. Applies to Source, each VFO, Bookmarks. Collapsed state persists. Since 0.4.16 a folded module is one line, its title on a rule with no frame below: `─[+] Bookmarks [General]────` (37.3, 38).

### 6.3 Global controls
- Start/Stop: start/stop the source stream and all DSP. (`Space` accelerator.) Stopping asks first ("Stop reception?" / "Stop playback?", `[Cancel]` selected) while the Source module's checkbox `[x] Ask to stop` is on (the default, below the kind's rows, saved as `ask_to_stop`). It applies to Space and the Start/Stop controls; stops the program makes itself (a file's end, a schedule) do not ask.
- Global volume: a master gain applied on top of each VFO's own volume.
- `[x] Mute` (right after `Vol[...]`, its own cursor stop; ENTER, Left/Right or a click toggles it; `m` accelerator): the engine gets volume 0 while muted, the volume level itself is kept. Persisted (`muted` in the TOML).
- `Panel:[◂ 32 ▸]` (second line, after Theme): the left panel width in columns (section 5). A stepper like Volume: Left/Right or the wheel change it while it is selected, a click on `◂` / `▸` narrows / widens it by one step, and `Ctrl+Shift+Left` / `Ctrl+Shift+Right` are its accelerators from any region (focus does not move). Persisted.
- `[?] Help` (last control on the second line; `?` accelerator): opens the key-binding help (6.4).
- Spectrum on/off and Waterfall on/off: independent toggles; OFF = black + `OFF` note, FFT branch disabled when both off.
- Center frequency entry (top panel): sets the SOURCE CENTER frequency (where the SDR is tuned). The VFO's own frequency is edited in the Radio module (section 8).
  - Type digits directly, or select a digit and increment/decrement with Up/Down or scroll wheel.
  - Selected digit highlighted; Left/Right move the selected digit; `z` zeros digits to the right of the cursor.
  - Editing retunes live (0.4.34-b, as SDR++): each digit typed or stepped applies at once; `ENTER` and `Esc` only end the edit. (Before 0.4.34-b the center applied on `ENTER` and `Esc` cancelled.)
  - Changing the center frequency keeps every VFO's frequency (spec 37.2); in Center mode the active VFO follows to the new center (0.4.34-b).
- Center/Pan/Free cycle (`c` accelerator; Pan since 0.5.12-b, section 59.5 for the wheel), affects spectrum clicks (Pan clicks as Free):
  - Center: clicking in the spectrum re-centers the source on the clicked frequency AND moves the active VFO there; all VFO relative offsets are preserved (see 8.3). Secondary VFOs that would fall outside the new span are pulled back into the visible span.
  - Free: clicking in the spectrum moves only the active VFO's offset; source center unchanged. If the VFO's channel (frequency ± bandwidth/2) would not fit inside the span, the source retunes per SDR++ `tuner::normalTuning` (the same rule as tuning a bookmark, section 9): the VFO lands `span/2 - bw/2 - span/10` from the center, on the side it came from.

### 6.4 Help popup
- `?` (or ENTER/click on `[?] Help`) opens a modal, centered popup listing every key binding, grouped in sections: Global, Navigation, Frequency editing, Spectrum/Waterfall, Bookmarks list, Schedule, Editor forms and prompts, Mouse. Keys in a left column, descriptions (dim) beside them; section headings in `accent`.
- Scrolling when it is taller than the screen: Up/Down, PgUp/PgDn, Home/End, mouse wheel; the bottom border shows `↑/↓ more` while lines are hidden. Esc, ENTER or `?` closes it, a click outside closes it, a click inside is inert. It sits above every other dialog and captures the keyboard (no accelerators leak to the app behind it); `q` still quits (subject to 6.5).
- While a text field captures the keyboard (prompt, editor form, Find), `?` is text, not help.
- The content is a static table in `ui::help` kept beside `ui::run::translate_key`; a test checks that every global accelerator is listed. Any new or changed binding must update it.

### 6.5 Quitting
- `q` quits only while the source is stopped. While reception or file playback runs, `q` (from anywhere, including the help popup and other dialogs) does not quit: a modal dialog "Stop reception before quitting" / "Stop file playback before quitting" with `[OK]` opens instead (ENTER, Esc or a click closes it). Nothing is stopped for the user; Space or the Start/Stop control stops the source, then `q` quits.

## 7. Source module

Two source types, selectable; the module's UI changes to match. Default: SoapySDR.

### 7.1 SoapySDR source
- Device selection: enumerate SoapySDR devices; pick one (list-selection). One tuner per instance (one source). Two instances select the tuners the sdrplay_api service offers (section 4).
- Controls, populated from device capabilities where possible:
  - Sample rate / capture width (e.g. RSP 250 kHz ... 2000 kHz ...): from `getSampleRateRange`, else per-device fallback list.
  - Bandwidth (analog filter): from `listBandwidths` / `getBandwidthRange`.
  - Decimation (software, right after capture, SDR++ `IQFrontEnd` + `PowerDecimator`): None, 2x, 4x, 8x, 16x, 32x, 64x with SDR++'s precomputed multi-stage FIR plans and taps. Everything downstream (spectrum span, VFOs, baseband recording) runs at the effective rate `sample_rate / decimation`, shown next to the ratio. Applied live; persisted globally (`decimation` in the TOML, like SDR++'s `conf["decimation"]`).
  - Gains: IFGR and RFGR as separate named gain elements for RSP devices (exact element names confirmed by the step-0b spike); generic devices show their named elements and/or overall gain.
  - AGC toggle where supported.

### 7.2 Baseband file source
- Select a WAV baseband (IQ) file: ENTER (or a click) on the `File:` row opens a modal file dialog (`ui::file_browser`) in the current file's folder (cursor on it), else the recordings folder. It lists `../`, folders, then `*.wav` files with their size (dot entries hidden), shows the selected file's rate, center and length (or why it is not playable), and has the buttons `[Open] [Up] [Home] [Path…] [WAV only]/[All files] [Cancel]`. Keys: Up/Down/PgUp/PgDn/Home/End move, Enter or Right opens a folder, Enter chooses a file, Left/Backspace goes up, a letter jumps to the next name starting with it, `~` goes home, Tab switches between the list and the buttons, Esc closes. Mouse: a click selects a row, a click on the selected row opens it, the wheel scrolls, a click outside closes. [Path…] opens a typed-path prompt (`~` = home); a folder typed there reopens the dialog in it. An unplayable file keeps the dialog open with the error. Plays I/Q stereo 16-bit PCM (SDR++'s default, read as `/32768` like SDR++) and 32-bit float (SDR++ "Float32 mode"); mono or other formats are rejected with the reason shown in the module.
- Rows: `Kind`, `File: <name>`, an info line (`250 kHz  13.264000 MHz`, or the load error), the position `m:ss.t / m:ss.t` with a progress bar, `[Start]`/`[Stop] [Rewind]`, `Back: [5s] [10s] [30s] [1m] [5m]`, `Fwd:  [5s] [10s] [30s] [1m] [5m]` (0.5.9-b added [5m]; in a panel too narrow for the spaced row the buttons are drawn without spaces, `[5s][10s][30s][1m][5m]`). Each button is a click target; on a button row Left/Right selects the button and ENTER presses it. [Start]/[Stop] is the same switch as the global Start/Stop; Rewind goes to the beginning; the skip rows are the backward and forward directions. Skips while stopped move the start position; while playing they seek at once.
- On load: read the center frequency from the RIFF `ICMT` (`center_freq`), else from SDR#'s `auxi` chunk, else from the file name like SDR++'s file source (the first `digits[.digits]` + `Hz` / `kHz` / `MHz` that is not the sample rate, e.g. `20261104T100029_baseband_13264000Hz.wav`; 66), and tune the center to it (VFOs keep their offsets). While the File source is selected the center is locked to the file's (as SDR++ locks its waterfall center); the VFOs tune freely within the span. The span is the file's sample rate (Source decimation still applies).
- Playback runs in real time in SDR++'s block size (sample rate / 200, 5 ms), feeding the same decimator, spectrum and VFO chain as a device.
- At end-of-file: stop and rewind (DEFAULT; looping may be added later as a visible toggle). A user Stop keeps the position (pause).
- Persisted: `source_kind` and `file_path`; a file that is gone at startup keeps its path and shows the error.
- Play position (0.5.9-b): saved at exit as `[file_position]` (`path`, `frame`), tied to the file it belongs to, and restored at startup when that same file loads again (clamped to the file's end), so the next Start continues where playback was left. Not saved at the start of the file. Opening a different file starts it at 0 and drops the saved position; a saved position whose `path` is not the loaded file is ignored.

## 8. Radio / VFO module

0.2.0: each VFO gets a `Type:` (only `Voice` at first), settings become per VFO per type, and recording becomes Native / Baseband / both with optional minimizing (13.2 to 13.6).

1.0.0 (planned): several VFOs running at once (at most 4), each its own block in the left panel, per-VFO volume, VFOs keeping their frequencies when the center changes, jobs on any VFO; section 37 replaces this section's notes on secondary VFOs.

- At least one VFO always exists: "Master" (fixed name, cannot be removed).
- Additional VFOs can be added/removed, each with a user-given name.
- Every VFO (including Master) has:
  - enabled flag: disabled = channelizer + processor torn down (no CPU), row collapses to header. Master may be disabled but not removed.
  - collapsed flag: header-only display, independent of enabled.
- Per-VFO settings:
  - Processor / mode: audio demod NFM, WFM, AM, DSB, USB, LSB, CW (SDR++ set minus RAW). The mode list is the extension seam for future decoders (DSC/Navtex/WeFax) as additional processor types; a decoder VFO emits text/data to a panel and binds no sound device.
  - Bandwidth: edited in per-mode steps down to a per-mode minimum (`Mode::bandwidth_step` / `Mode::min_bandwidth`). CW: 100 Hz steps, minimum 100 Hz (default 200 Hz; SDR++ `cw.h` allows 50..500 Hz). All other modes: 500 Hz steps, minimum 500 Hz.
  - Step (0.4.34-b, section 40): the wheel's tuning step over the spectrum; Voice also snaps clicks to it. It replaced Voice's Snap row.
  - CW tone (CW only): 250..3000 Hz in 10 Hz steps (SDR++ allows 250..1250). Up to 1250 Hz the CW chain is exactly SDR++'s (3 kHz IF); above it the IF rate is raised to `2.2 * (tone + bw/2)` (`dsp::chain::cw_if_rate`) so the pitch stays below Nyquist. CPU note: a 3000 Hz pitch from 2 MHz costs about 4x the default narrow CW channel filter.
  - Audio output device + audio sample rate (per VFO, via cpal). (Not shown for decoder processors.)
  - Per-VFO volume / mute (global volume is applied on top). Mute is done (Step 8c): a `[ ] Mute VFO` row right after `Audio:` (ENTER, Left/Right, wheel or a click toggles it), persisted as `muted` in the VFO's TOML entry. It silences only the VFO's audio output: recording taps the audio before the volume, so a muted VFO still records. With one audio chain (until Step 6) the active VFO's mute zeroes the engine gain (`AppState::effective_volume`); per-VFO chains will carry their own gain. Per-VFO volume is still to do.
  - Squelch (SDR++-style power squelch).
  - Recorder: Audio, or Baseband (Baseband only on Master).
  - Filename pattern (SDR++-style template, e.g. `$t_$f_$h-$m-$s_$d-$M-$y`) with a VFO-name token.
  - Scheduling is not per VFO: see the Schedule module (section 9b). (Changed in Step 8b after a design review: per-VFO intervals scatter jobs, cannot start/stop the source, and record whatever the VFO happens to be tuned to.)
- Visible controls: a `[+ Add VFO]` action at the bottom of the VFO list; each VFO header shows `[+/-]` collapse, an enable checkbox, and (secondary only) a `[Remove]` action. All focusable and clickable; accelerators provided.

### 8.1 Active VFO
1.0.0: how the active VFO is chosen and tuned is in 37.2.
- Exactly one VFO is active, shown with a highlighted frame in the list and marked in the spectrum overlay. The active VFO is the one whose frame is focused in the Radio module.
- Click-to-tune in the spectrum affects the active VFO (Free) or re-centers the source (Center).

### 8.2 Decoder-as-VFO (future-proofing, no decoders in v1)
Superseded by the `VfoType` seam of 0.2.0 (13.2); the text below is the original intent.
The `VfoProcessor` trait is the plugin seam: it consumes a VFO's channelized IQ and produces either audio (demodulators) or decoded output (decoders). Picking the processor type is part of the VFO "mode" selection. Master can be disabled so it does not demodulate when only a decoder VFO (or baseband recording) is wanted.

### 8.3 Keep current distance between VFOs
1.0.0 (proposed, 37.2 and 37.14 Q1): replaced by absolute frequencies; VFOs the center leaves go out of span.
When a Center-mode click (or an out-of-bounds Free entry) changes the source center, the inter-VFO offsets captured at the moment of the click are preserved; all VFOs shift together with the new center.

### 8.4 WAV metadata (RIFF ICMT, key=value)
Every recorded WAV embeds a `LIST`/`INFO` `ICMT` comment with at least: `center_freq`, `vfo_freq`, `start_time`, `end_time`, `timezone`, `vfo_name`, `mode`, `bandwidth`, `sample_rate`, `rec_type` (audio|baseband), `format_version`. Baseband playback parses `center_freq`. Exact key list is frozen in step 8 and documented alongside the WAV module. 0.2.0: `format_version` 2 (13.6).

## 9. Bookmarks module

0.2.0: bookmarks carry a VFO type and its settings, the editor is built from the type's schema, unknown types are inert, and the file becomes `bookmarks.v2.json` (13.7, 13.9).

- Modeled on SDR++'s Bookmark Manager plugin (`misc_modules/bookmark_manager`), not the Frequency Manager. No import of SDR++ bookmark files (user decision, Step 7).
- Bookmarks live in named lists. Each list can be shown on or hidden from the strip. A fresh store starts with one empty "General" list (SDR++ default).
- A bookmark stores: name (unique within its list), frequency, mode, bandwidth, CW tone, AM AGC (every per-mode setting needed to reproduce the tuning), UTC start/end time (HHMM; 0000/0000 = all day; a window may wrap past midnight), the weekdays it airs (Su..Sa), geo info and notes.
- On air (SDR++ `bookmarkOnline`): off on an unchecked weekday; all day when start = end = 0000; otherwise inside `[start, end)`, wrapping when start > end; never when start = end != 0000. The end minute is exclusive in both cases (SDR++ makes it inclusive in the wrapping case only).
- Strip (above the spectrum, text only, no fill, not inside the spectrum graph): labels centered over their frequency column using the spectrum's plot geometry, so a label sits exactly over its trace column and the VFO marker. Labels are packed into the user-selected 1..10 rows with SDR++'s greedy rule (by frequency, first row without overlap, one blank column between labels); labels that fit nowhere are skipped. The selected bookmark is placed first. Every bookmark in view gets a `┬` tick on the strip's bottom border. Names longer than 64 characters (or the plot width) are cut with `…`. Title shows the UTC clock. Theme roles: on air `text`, off air `dim`, the selected bookmark reversed + bold in its on/off-air color. Clicking a label tunes it at once and selects it in the module.
- Left-panel Bookmarks module, one row per control: `List:` (Left/Right cycle, ENTER picker), list buttons `[New] [Rename] [Del] [Hide]/[Show]`, bookmark buttons `[Add] [Edit] [Remove] [Tune]`, `Strip rows:` (Left/Right or wheel 1..10, ENTER steps and wraps), `Sort:` (Frequency/Name), `Find(/):` (case-insensitive filter over name, notes and geo info), a 10-row scrolling bookmark window (kHz frequency + name, on/off-air colors), and a details line for the selected bookmark (mode, bandwidth, schedule).
- Keyboard on the bookmark rows: Up/Down move (Up from the first row leaves to Find; Down past the last wraps to List), Left/Right switch to the previous/next list, Home/End first/last, PgUp/PgDown page, ENTER tunes, Delete removes (with confirmation). `/` anywhere focuses the module and types into Find (ENTER keeps the filter and returns to the rows, Esc clears it).
- Mouse on the bookmark rows: the first click selects, a click on the already-selected row tunes (SDR++'s double-click without a timing window); the wheel scrolls the window without moving the selection.
- [Add] captures the active VFO (frequency, mode, all mode settings) as "New Bookmark" (or "New Bookmark (n)") into the selected list and opens the editor. [Edit] opens the editor on the selected bookmark. Deleting a list or removing a bookmark asks for confirmation (Cancel is the default). New/Rename list ask for a name in a prompt (non-empty, unique).
- Editor form (modal): Name, List (move to another list), Frequency (the shared digit editor), Mode (changing it resets the bandwidth to the mode default), Bandwidth (Hz), CW tone (CW only, 250..3000 Hz), Start/End UTC (HHMM), Days (seven toggles), Geo info, Notes, [Apply] [Cancel]. While the form is open every key is text (no accelerators). Entering a text field selects its content; typing replaces it, arrows/Home/End keep it and move the cursor. Typing on a selected text field starts editing it. Esc reverts the field being edited, a second Esc cancels the form. Apply validates (name, unique within the target list, times, bandwidth, tone) and keeps the form open with the error otherwise. Clicks outside the form are ignored.
- Tuning a bookmark applies its mode and settings to the active VFO, then the frequency: Center mode re-centers the source on it; Free mode moves only the VFO while its channel fits the span, else retunes the source per SDR++ `tuner::normalTuning` (VFO placed `span/2 - bw/2 - span/10` from center, near the top edge when the target is below the span, near the bottom when above). Other VFOs keep their offsets.

## 9b. Schedule module (scheduler: record or tune)

0.2.0: Action becomes Tune only / Record (Native, Baseband or both) and a job may switch the VFO type for its run (13.8, 13.9).

Decided in Step 8b after a three-viewpoint design review (operator UX, architecture/cost, ops/minimalism). A global list of bookmark-driven jobs; the scheduler can start and stop the source to save power on the Pi.

- Left-panel module after Bookmarks, one row per control: a summary line (`REC <job>`, or `Next <day> <time> <job>`, or `Scheduler is off` / `Clock not set: waiting`), `Scheduler: [On]/[Off]` (master switch; Off is drawn in `accent`), `Auto start/stop: [x]`, `Local time: [ ]`, buttons `[Add] [Edit] [Remove] [Off]/[On]` (the last switches the selected job), a 6-row scrolling job window, and two details lines for the selected job (window, days, mode, kHz; then its state: `REC until ...`, `Next ...`, `Waits: manual recording / source stopped / another job`, `Skipped to ...`, `Source failed: retry Ns`, `Off`).
- Job row: `›x 0600-0630 Am!▲NAVTEX`: selection marker, state (`●` running in `accent`, `●` in `text` for the tuning in effect (0.4.11, 31), `x` on, `-` off in `dim`), the window, the action `A`/`B`/`T` (record Audio / record Baseband / Tune only), `m` when the job mutes the VFO, `!` when it overlaps another enabled Record job, the "Then" mark (`▲` / `↴`, 0.4.11), and the name. A Tune only job shows only its start: `›x 0600      T   DSC`; a Turn VFO off job (0.4.38, section 43) `›x 0800      O   Turn off`.
- Job order: always sorted by start time as shown (local time when `Local time` is on), then end time, then the order the jobs were added. Adding or editing a job, switching `Local time` and a change of the UTC offset (DST) re-sort the list; the selection stays on its job.
- Every job is bookmark-driven (user decision; no frequency-only jobs). [Add] opens the editor and at once a picker of all bookmarks (`List: Name (kHz)`, the Bookmarks module's selection highlighted). In a new job, choosing a bookmark fills Start, End and Days from the bookmark's broadcast schedule; the user may override them. Choosing another bookmark while editing a job changes only the bookmark (name and tuning): the job keeps its Start, End and Days. The job's name is the bookmark's name. The job stores the bookmark's list + name and a snapshot of its tuning: the live bookmark's tuning is used when it still exists, the snapshot otherwise (`(bookmark gone)` in the details).
- Editor form (modal): Bookmark `[..]` (ENTER/click opens the picker) with its tuning shown below it, Start and End (HHMM; `0000-0000` = all day; start = end otherwise is rejected), Days (seven toggles, at least one), Repeat (Weekly/Once: a Once job switches itself off after its occurrence), Action (`Record audio` / `Record baseband` / `Tune only`; Baseband only on Master), Mute (`[x] while it runs`), [Apply] [Cancel]. With `Tune only`, End and Mute are disabled (dim, skipped by navigation, clicks ignored; End reads `none: tunes at Start only`) and End is not validated; the previous End comes back when switching to a Record action. A Tune only job is stored with its start minute as window (`0600-0601`). Old schedule files without `action`/`mute` load as Record, unmuted. Same key model as the bookmark editor; every key is text while it is open.
- Times are stored in UTC. With `Local time` checked, the module and the editor show and accept local time (the current UTC offset from the C library); weekdays rotate when the start crosses midnight. A DST change moves a job by an hour in local terms (it stays fixed in UTC, like bookmarks).
- Window rule: SDR++'s time-of-day rule (wrap past midnight, end exclusive), but the weekdays are those of the occurrence's *start* (a Monday 22:00-02:00 job runs until Tuesday 02:00). Bookmarks keep SDR++'s rule (weekday of now). Shared core: `schedule::window`.
- When a job starts it tunes the Master VFO to its bookmark: the source center and the VFO both go to the bookmark frequency, with its mode, bandwidth, CW tone and AM AGC (user decision), and a Record job starts recording as the job's type (the VFO's own recorder type is restored afterwards); a Tune only job only tunes. Name template and folder are the VFO's. A job with Mute mutes the VFO while it runs (the recording is unaffected) and gives the VFO its own mute state back when it ends; back-to-back jobs restore the state from before the first one; a job without Mute leaves the VFO's mute alone.
- Rules (level-triggered: re-evaluated every UI tick, nothing armed, so a restart or crash inside a window resumes in a new file and a clock jump just changes the answer):
  - One Record job runs at a time (one VFO until Step 6). Among open occurrences the earliest start wins, list order breaks ties; the others wait and start when it ends if still inside their window.
  - Auto start/stop (default on): a job that finds the source stopped starts it; the scheduler stops only a source it started, once no job needs it (back-to-back jobs keep it running). A source the user started is never stopped. With Auto off, a due job waits for the user to press Start.
  - The user wins: pressing Stop on the source or the recorder during a job skips that occurrence until its window ends. A manual recording is never interrupted; a due job waits for it to end. A user retune during a job is not undone.
  - Master switch Off: nothing fires (e.g. while listening). Switching it off during a job stops the recording, skips that occurrence, and leaves the source running for the user.
  - Switching it On again restores the current job (0.3.0, user request 2026-11-24): every skipped occurrence is forgotten, so a Record job whose window is open starts again at once (in a new file), also one the user had stopped; when no Record job is open, the Tune only job that fired last (within a week; the last in list order on a tie) is applied again (type, settings, frequency) and, with Auto start/stop, a stopped source is started. It happens once, at the switch: retuning afterwards is left alone. A Tune job is not re-applied over a running recording. Activating a schedule list does the same (19.8). The Report logs `Resumed <job> (Tune only, from <time>)` or the Record job's start.
  - Source start failure (the engine stops while the job still records): retried every 10 s while the window is open. A recording write error ends the occurrence (no retry loop).
  - Clock sanity: nothing fires before 2025-01-01 (a Pi without RTC before NTP sync).
  - Tune only jobs have no end (user decision): a Tune job fires once, in its start minute, then holds nothing (no slot, no overlap flag, no source ownership), so a Record job may start in the same minute (it starts after the tune). With Auto start/stop it starts a stopped source and leaves it running for the user; without, it only tunes. It never retunes a running recording (a job's or the user's): then that occurrence is missed, as is one whose minute passed without a tick. Several Tune jobs in one minute: the last in list order tunes. A Once Tune job switches itself off after firing. Its status is always `Next ...`. (Changed after review: Tune jobs used to hold their window like Record jobs.)
- Persistence: per instance (two RSPduo instances must not both record a job), `<config stem>.schedule.v3.json` (0.3.0, with lists: 19.8; `.v2.json` in 0.2.x, 13.9) next to the instance TOML, saved atomically at every change (master switch, Auto, Local time, jobs, a Once job switching off). Skipped occurrences are not persisted.
- The status bar marks a scheduled recording `SCHED REC <file>`.
- Deferred: `--headless` (run the schedule without a TUI, for systemd on a Pi), jobs on secondary VFOs and several simultaneous jobs (Step 6; planned in 1.0.0, 37.7), a `[Schedule]` button in the bookmark editor, a free-disk-space check before a job starts, power measurements (Step 10).

## 10. Configuration and persistence

0.2.0: `min_version` in every file, migration from 0.1.0, VFO -> Type -> settings in the profile TOML, Work Area layout persisted (13.4, 13.9).

- One TOML file per instance. `--config <name>` selects `~/.config/ShellSDR/<name>.toml` (schedule `<name>.schedule.v2.json` beside it, 0.2.0); `--config-path <path>` takes an explicit file path; default `~/.config/ShellSDR/default.toml`. Two instances use different `--config` files for independent bookmarks/settings.
- Persistence model matches SDR++: settings persist from the last-closed instance.
- Persisted: source type + settings, all VFOs (incl. enabled/collapsed/active), bookmark view (selected list, strip rows, sort), UI toggles (spectrum/waterfall, center/free), collapse states, global volume, last frequency.
- Bookmarks themselves are NOT per instance: one JSON file shared by all instances, `<config dir>/ShellSDR/bookmarks.v2.json` (0.2.0; 13.9) (independent of `--config`), saved immediately on every change (atomic write: temp file + rename). Each instance checks the file's modification time once a second and reloads it when another instance saved it (keeping the selected list and bookmark by name).
- `--test` mock mode (deterministic synthetic IQ) for running and testing without hardware.

## 11. Architecture

### 11.1 Threads
- UI thread: ratatui draw loop, keyboard + mouse input, UI state. Never blocks on DSP.
- DSP thread: owns the source and the single processing graph (fan-out -> FFT branch + per-VFO channelizers -> processors). Never blocks on UI.
- Channels: FFT frames DSP->UI (bounded, drop-oldest); commands UI->DSP; cpal callback threads per active audio VFO; recorder writer threads.
- Runtime-adjustable params (tune, squelch, mode, per-VFO + global volume, deemphasis) via shared atomics read per-sample, avoiding graph rebuilds. Structural changes (sample rate, decimation, add/remove/enable VFO) rebuild only the affected consumer(s).

### 11.2 DSP graph (single graph, SDR++ model)
`source -> preproc (optional decim, DC block) -> splitter`, where the splitter feeds:
- FFT branch (reshaper throttle -> rustfft -> dB magnitude -> spectrum channel), disabled in low-fi.
- Master baseband recorder tap (raw wideband IQ) when active.
- Each enabled VFO: NCO frequency-translate by the VFO offset -> rational resample to channel rate -> bandwidth FIR -> `VfoProcessor` (demod/decoder) -> AF chain (resample to audio rate, HPF, deemphasis) -> cpal sink and/or recorder.

### 11.3 Testability (TDD)
- Pure logic unit-tested directly: frequency digit editor (incl. pending-edit + apply-on-enter + out-of-bounds recenter), VFO offset / keep-distance math, center/free retune math, filename templating, RIFF ICMT encode/decode, scheduler time logic, bookmark model, config serialization.
- DSP blocks tested with synthetic signals and known-output assertions (NCO, decimator, FM/AM/SSB/CW demod).
- Mock source enables end-to-end tests without hardware: spectrum-frame production, record to temp WAV then re-read and assert (including ICMT round-trip).
- UI as pure state + render function tested via ratatui `TestBackend` buffer assertions; input handlers tested as pure state transitions.

## 12. Implementation plan and review checklist

Strict TDD: for each step, write failing tests first, implement to green, refactor. Each step ends with the app running and the new feature demonstrably working, and MUST be reviewed and confirmed by the user before starting the next step. "No hidden shortcuts" (6.1) is checked on every UI-bearing step.

Legend: [ ] not started, [~] in progress, [x] done + user-confirmed.

- [x] Step 0a: Repo + crate skeleton. DONE + confirmed. `cargo` project (edition 2024, `shellsdr`), modules `cli` + `config`, `--config`/`--test` parsing, config path resolution + TOML round-trip, 8 unit tests green, clippy clean, save-triggered `cargo test`+`clippy` hook added.
- [x] Step 0b: SoapySDR spike (throwaway). DONE. Verified on RSPduo via the `soapysdr` crate against SoapySDR 0.8.1: IFGR/RFGR are separate named gain elements, sample-rate/bandwidth/antenna ranges queryable, mode variants (ST/DT/MA/MA8) enumerable via `mode=` args, AGC + settings available. Binding locked to `soapysdr` crate (spec 3.1). Spike deleted.
- [x] Step 1: TUI layout + navigation. DONE + confirmed. Seams implemented test-first: `ui::nav` focus/collapse state machine (TAB/Shift+TAB cycle Global→Source→Radio→Bookmarks, +/- collapse focused module); `ui::layout` pure region split (global bar / left panel / bookmarks strip / spectrum / waterfall / status bar, bookmark-row-count driven); `ui::render` draws all controls with the focused region framed and OFF notes on disabled displays (TestBackend assertions); `app::AppState` holds nav + toggles (spectrum/waterfall/center-free/run); `ui::run` event loop with keyboard + mouse capture, testable key translation. 31 tests, clippy clean, fmt.
- [x] Step 2: Source module. DONE + confirmed. `source` module added: `SdrSource` trait seam (capabilities, set rate/freq/gain, start/stop with `IqSink`), `MockSource` with RSPduo-like caps from the spike + deterministic tone streaming, `source::model` selection state (SoapySDR/File kind, capability-to-UI mapping exposing IFGR/RFGR as separate controls, sample-rate/bandwidth/antenna/AGC options). Source module renders real contents; default SoapySDR; Left/Right toggles kind when Source focused. 43 tests, clippy clean. Per option (b): real SoapySDR streaming thread deferred to step 3.
- [x] Step 3: Master VFO. DONE + CONFIRMED (works end-to-end on hardware). PIECE A (hardware-free), STEP 3.5 (theme system + field navigation), and PIECE B (hardware bring-up) all complete and user-confirmed. Piece A implemented test-first: `freq` digit editor (cursor, inc/dec by power of ten, zero-right, type-digit, pending-until-commit, out-of-bounds flag); `vfo::model` (Mode NFM/WFM/AM/DSB/USB/LSB/CW with defaults + IF rates, Vfo with enable/collapse/CW-tone, snap/within-band math); `vfo::radio` RadioModule (Master VFO, active selection, mode cycling, frequency commit); `dsp::nco` (NCO translate + decimator, verified tone-to-DC) and `dsp::demod` (FM/AM/SSB/DSB/CW, verified by tone recovery on synthetic signals); AppState holds radio; Radio module renders frequency (highlighted digit + pending-edit color), mode/bandwidth/snap/CW-tone/audio.
- [x] Step 3.5: Theme system + Radio field navigation. DONE + CONFIRMED (theme works, persists; accepted). `ui::theme` with role colors + waterfall gradient sampler (Default + Retro-terminal). Retro UI greens lightened for readability (#30C030 idle / #66FF66 text / #FFFF33 accent) while the waterfall keeps authentic SDR++ Zalias stops. Theme applied across ALL regions (global bar, borders, Source/Radio/Bookmarks, spectrum/waterfall OFF, status bar) via theme roles, verified by tests (status text + borders green under retro). `ThemeKind` cycle via `t` + visible "Theme:[..]" control. Radio field cursor (`RadioField`): Up/Down move field (idle gray / selected white), ENTER edit (yellow-bg/black), in-field arrows, ENTER commit+exit, Esc cancel; freq digit highlight black-on-white only while editing; CW-tone field only in CW. 101 tests, clippy clean.
- [x] Step 3.6a: External JSON themes. DONE + confirmed (themes load and switch; user verified). Themes are JSON files (`name` + hex role colors + variable-length `waterfall` hex array). Search-path loader (env `SHELLSDR_RESOURCE_DIR`, user `~/.config/ShellSDR/themes`, dev `assets/themes`, system dirs) with embedded `include_str!` fallback; disk overrides built-ins by name. Shipped `assets/themes/{default,retro}.json`. 113 tests, clippy clean.
- [x] Step 3.6b: Scrollable left panel. DONE + CONFIRMED (scrolls to the expected field, scrollbar shows). NOTE: the scrollbar is display-only; dragging it with the mouse is not yet wired (deferred to the mouse-usability item). Left panel is a vertical scroll viewport: `ui::scroll` (pure geometry: content height, offset clamp, needs-scrollbar, ensure-visible, page step) + `ui::panel` (per-module natural heights, focused-field virtual span). Modules render into an off-screen buffer at natural height; the visible slice is blitted; a ratatui `Scrollbar` shows when content overflows. Focus changes (TAB) and field navigation auto-scroll the focused field into view (field granularity, so a module taller than the viewport still scrolls its fields in); PgUp/PgDown + mouse wheel scroll; resize reconciled each frame. Content no longer clips behind frames (modules are 1-line-per-field, no wrap; File transport restacked to fit the 32-col panel). Superseded fixed-split `left_panel_rows` removed. 127 tests, clippy clean.
- [x] Step 3.6c: Theme persistence. DONE + CONFIRMED (persisting works). `Config` gains a `theme: Option<String>` (the last-used theme name); `config::{load_or_default, save}` added (save creates parent dirs). Main restores the saved theme on startup via `AppState::select_theme` and persists `current_theme_name()` on exit. Verified end-to-end: selecting a theme and quitting writes it to the `--config` TOML, and relaunching restores it. 134 tests, clippy clean.
- [x] Step 3 Piece B1: DSP chain (hardware-free). DONE + CONFIRMED. `dsp::chain::VfoChain` assembles the per-VFO receive chain: wideband IQ -> NCO translate -> filtered anti-alias `dsp::channelizer` (cascaded decimate-by-2 FIR to the IF rate) -> channel low-pass FIR (cutoff = bandwidth/2) -> demod -> audio AGC (AM/SSB/CW) -> audio-band FIR -> ported SDR++ polyphase `dsp::resampler` to 48 kHz -> clamp. NOTE: the original B1 used a `dsp::plan` integer-decimation planner and a `rubato` FastFixedIn resampler; both were replaced during Step 3.8 (the planner by the filtered channelizer, rubato by the SDR++ polyphase resampler for a deep stopband) and `rubato` was removed as a dependency. Verified end-to-end: a narrow-FM signal 200 kHz off center is recovered as a 48 kHz tone that dominates. soapysdr + cpal build/link on this machine.
- [x] Step 3.6d: Editable center frequency (top panel). DONE + CONFIRMED (works). The Global Controls bar is now a navigable focus region (`ui::global::GlobalField`: Start/Stop, Volume, Spectrum, Waterfall, Frequency, Center/Free, Theme) with the same idle/selected/editing model as the VFO. The center frequency uses the shared digit editor (highlighted digit while editing); ENTER edits/commits, Esc cancels. Committing the center reprojects all VFOs preserving their offset from center (`RadioModule::reproject_to_center`). Keyboard: Up/Down move the global cursor (or change the digit while editing Frequency), Left/Right act in-field, ENTER/Esc, 0-9 type, z zero-right. 150 tests, clippy clean.
- [x] Step 3 Piece B2: Real source + audio. DONE + CONFIRMED (works across modes). Carrier AGC: `AmAgcMode` (Off/Audio/Carrier, default Audio) per VFO, selectable via an AM-only "AM AGC" field, applied on the complex IF before detection (SDR++ `process_complex`). Volume applied in the cpal callback from a shared atomic. Real `soapysdr` source + DSP thread + cpal output live-verified on the RSPduo, including running a second instance (Slave).
- [x] Step 3.7: Usability batch (from hardware review). DONE + CONFIRMED (2026-12-07 review; what was left is in section 59). Reusable selection popup (`ui::popup::ListPopup` + centered overlay) built and wired to the VFO Mode picker, the Source device/sample-rate/bandwidth pickers, and the per-VFO audio-output picker. Native-driver print corruption fixed (SoapySDR `log` no-op handler + scoped stdout/stderr fd silencer around device open/stream). Status bar now shows the real device / run state / mode.
  - [x] AM Carrier AGC (Off/Audio/Carrier, default Audio, per-VFO, selectable).
  - [x] Volume bug fixed (applied in audio callback).
  - [x] Persistence: last center frequency, full VFO settings (freq/mode/bandwidth/snap/CW tone/AM AGC/audio device/enabled/collapsed via `VfoConfig`), selected source device (args, re-resolved on startup) plus per-device Source settings (sample rate, bandwidth, antenna, named gains, AGC) stored in a `source_devices` map keyed by device args (by value/name so they survive capability reordering, SDR++-style; other devices' entries preserved across saves), Center/Free, spectrum/waterfall on/off, volume. Config extended; `AppState::to_config`/`apply_config`; verified via config round-trip + apply/restore tests. (Saving the spectrum dB window: section 59.)
  - [x] Source device dropdown: field-nav Source module (Kind/Device/SampleRate/Bandwidth/gains/AGC), re-probe-on-select (SDR++ open-probe-close pattern), popups for device/rate/bandwidth, in-place gain/AGC, device persistence.
  - [x] VFO mode dropdown (reusable popup; Left/Right quick-cycle, ENTER popup).
  - [x] Per-VFO audio output device selection: `Vfo.audio_device` (persisted), cpal + PipeWire-sink enumeration (`AudioTarget` Default/CpalDevice/PipeWireSink; PipeWire sinks routed via the `pipewire` PCM + `PIPEWIRE_NODE`), picker on the Audio field (Left/Right quick-cycle, ENTER popup), engine restart on live change.
  - [x] Mouse usability: click-to-focus/edit with hit-testing (Step 3.13), click-to-tune in the spectrum/waterfall (Step 3.16), the wheel over the plot (0.4.34-b). Dropped at the 2026-12-07 review: dragging the left-panel scrollbar and dragging the VFO (the wheel tunes). The rest is in section 59.
- [x] Step 3.8: Port SDR++'s full DSP chain + fix AM clipping/chirp. DONE + CONFIRMED by user (audio listenable across modes; AM with Carrier AGC very similar to SDR++). Fixes: filtered `dsp::channelizer` (cascaded /2 FIR, no aliasing), ported SDR++ polyphase `dsp::resampler` (deep stopband), audio-AGC headroom (set point 0.3 / ceiling 0.9), exact SDR++ per-mode IF rates. Verified offline via `examples/am_chain_dump` + FFT/PSD (0% clip, ~5 kHz band, -60 dB stopband matching SDR++) then confirmed on hardware. Binary+lib split added.
- [x] Step 3.9: Full demodulator audit against SDR++ (triggered by unintelligible USB, A/B `wav/2026-11-04-*`). DONE + CONFIRMED (2026-12-07 review). SSB/DSB rewritten as SDR++ `dsp::demod::SSB` (channel extracted centered at carrier +/- bw/2 per the USB REF_LOWER / LSB REF_UPPER VFO reference, symmetric channel filter selects the sideband, `FrequencyXlator` shift back by +/- bw/2, `Re()`, AGC setPoint 1.0 / maxOut 10, no post-demod filter). CW rewritten as SDR++ `dsp::demod::CW` (complex shift by +tone, `Re()`, AGC 100/5), tone now taken from the VFO (default 800, clamp 250..1250) and pushed live (`Command::SetCwTone`). NFM/WFM deviation = bandwidth/2; NFM default-on audio low-pass bw/2; WFM 15 kHz/4 kHz audio low-pass + 50 us de-emphasis at 48 kHz (`dsp::deemphasis`); DSB default bandwidth 4600. AM unchanged (already matched SDR++'s structure; keeps the confirmed 0.3 headroom AGC). Verified by new sideband-rejection / full-passband / pitch / deviation / de-emphasis tests and `examples/ssb_chain_dump` (37 dB image rejection, 0.8 dB ripple). 257 tests, clippy clean.
- [x] Step 3.10: Source hardware settings actually reach the device (triggered by the Fix01 A/B: ShellSDR's speech band is flat/noise-like with an ~8 dB higher relative floor, i.e. an RF SNR gap, not a demod gap). DONE + CONFIRMED (2026-12-07 review). Gains, hardware AGC, antenna and analog bandwidth are now applied at Start AND live (`Command::SetGain/SetAgc/SetAntenna/SetHwBandwidth`; previously gains/AGC applied only at Start and antenna/bandwidth never). Changing the source device or sample rate while running restarts the engine. New Antenna field in the Source module (shown when the device has more than one port, SDR++-style; popup + Left/Right), persisted. Gain defaults for a device with no saved settings follow SDR++ (range minimum; for RSP reductions = maximum gain) instead of the range midpoint; gain adjust snaps to whole values; IFGR/RFGR labeled "(red.)" as they are reductions. 261 tests, clippy clean.
- [x] Step 3.11: Clip-before-volume fix (triggered by `*-Fix02.wav`: ShellSDR waveform rectangular at ~0.45, 14.4% of samples on the rail vs SDR++ 1.1%). DONE + CONFIRMED (2026-12-07 review). `VfoChain::process` no longer clamps (SDR++ does not; its AGC overshoots 1.0); the full-scale limit now happens after the volume in `engine::audio::output_sample`. `examples/ssb_chain_dump` now reports peak and the clip-free volume (peaks ~2.2x full scale on loud SSB, so volume <= ~0.46 never clips); with the distortion gone it measures 66 dB image rejection, 0.0 dB ripple. 263 tests, clippy clean.
- [x] Step 3.12: Identical-input A/B against SDR++ + channelizer block-phase fix. DONE + CONFIRMED (2026-12-07 review). New `examples/iq_wav_demod` runs an SDR++ baseband WAV through the real `VfoChain` (SDR++ block size sr/200). On `wav/20261104T100029_baseband_13264000Hz.wav` it exposed a real bug: `Decim2` restarted its decimation phase at every block, so blocks whose length is not a multiple of the total decimation emitted extra samples (157 instead of 156.25 per 1250-sample block: +0.48% time base, a phase slip every block, also in the live engine since SoapySDR block sizes vary). Fixed by carrying the phase; new tests require the channelizer and the whole chain to be independent of block boundaries. After the fix, with bandwidth matched to SDR++'s (2300 Hz), ShellSDR vs SDR++ on the same baseband: median phase-invariant similarity 0.999 (10th pct 0.997), AGC level tracking within -0.3..+0.1 dB, all bands within ~1 dB, frequency offset 0.000 Hz. Analysis scripts saved in `tools/analysis/`. 266 tests, clippy clean.
- [x] Step 3.13: Mouse control (re-prioritized ahead of Step 6 for usability). DONE + CONFIRMED (2026-12-07 review). `render_with_hits` records a `ui::mouse::HitMap` while drawing (ratatui is immediate-mode, so the last drawn frame is the source of truth; no duplicated layout math): Global bar controls per span (each volume segment and each center-frequency digit separately), left-panel module header / `[+]`/`[-]` glyph / body, Source and Radio field rows, each VFO frequency digit, and popup frame + items (with their real indices when the list is windowed). Left-panel rects are mapped through the scroll offset and clipped to the viewport. `ui::mouse::apply_mouse` implements the rules in 6.2 by calling the existing keyboard actions, so mouse and keyboard cannot diverge. The terminal is asked for click/wheel/drag reporting only (DECSET 1000/1002/1006/1015, no 1003 any-motion), the event loop drains all pending input per redraw, and an applied mouse event forces a redraw so the next click hits a fresh map. 287 tests, clippy clean.
- [x] Step 3.14: Small polish batch. DONE + CONFIRMED (2026-12-07 review). (1) CW bandwidth now steps by 100 Hz with a 100 Hz minimum (was 500 Hz steps and a 500 Hz floor, so the 200 Hz CW default jumped up to 500 Hz on the first decrement); step and minimum are per-mode (`Mode::bandwidth_step`, `Mode::min_bandwidth`), other modes unchanged at 500 Hz. The narrower CW channel filter costs more taps (about 3,000 at 100 Hz vs about 1,500 at 200 Hz, at the ~3.9 kHz CW channel rate): check CPU in Step 10. (2) Status bar: the run state is drawn in the theme `text` color when Running and `dim` when Stopped; the rest of the status bar stays `dim`. 291 tests, clippy clean.
- [x] Step 4: Power spectrum (RAISED PRIORITY). DONE + CONFIRMED (2026-12-07 review). `dsp::fft::SpectrumAnalyzer` ports SDR++'s exact recipe (reshaper throttle keep/skip, Nuttall window × alternating ±1 for a DC-centered time-domain fftshift, `rustfft` forward, `dB = 10·log10(|X|²/N²)`, one-pole IIR time average). Engine taps the wideband IQ before per-VFO translation, feeds the analyzer only when a display wants it (low-fi: the FFT is skipped entirely when both spectrum and waterfall are off) and publishes the latest frame via a drop-oldest shared slot. `ui::spectrum` renders a Braille dB trace (ratatui `Chart`) with a dB Y-axis, a center-anchored absolute-frequency ruler (tuned center labeled at the middle column, nice ±1/2/5·10^k offset ticks either side, auto-scaled Hz/kHz/MHz units), a center line, and the active-VFO marker; the trace is themed from the top stop of the JSON `waterfall` gradient. The dB window auto-ranges by default (slowly follows recent frames' min/max with 5 dB headroom, SDR++-style) and is manually adjustable (ceiling `,`/`.`, floor `<`/`>`, `a` toggles auto), mirroring SDR++'s Max/Min vertical sliders; the current window + mode is shown in the Spectrum title. The same `DbRange` will drive the waterfall color mapping. Defaults: FFT 4096, 20 fps, avg α 0.5. Mapping helpers (peak-decimate, freq↔col, ruler labels, DbRange) unit-tested; analyzer verified by synthetic tones (DC centered, ±sr/4 peaks, ~20 frames/s). 233 tests, clippy clean. Click-to-tune and a mouse-draggable dB slider deferred to the mouse-usability item. TODO(persistence): the spectrum dB window is not yet persisted (source device settings now are).
- [x] Step 5: Waterfall (RAISED PRIORITY). DONE + CONFIRMED (2026-12-07 review). `ui::waterfall` adds a bounded newest-first `WaterfallHistory` (ring of raw dB frames, decimated at render time so resize is handled) and a `Waterfall` widget that stacks frames newest-at-top, two time-steps per character row via the upper-half-block glyph ("▀", fg = newer, bg = older) for double vertical resolution. Columns reuse the spectrum's `peak_decimate` so the waterfall lines up with the trace above it; color comes from `db_to_color` = the shared `DbRange` normalization into the theme's full JSON `waterfall` gradient (`Theme::waterfall_color`), so spectrum and waterfall share one palette. The engine's FFT frames feed both the spectrum and the history; waterfall on/off keeps the area visible (black + `OFF`) and shares the low-fi FFT gating with the spectrum (FFT skipped only when both are off). History is cleared when the engine stops. Pure history + color mapping unit-tested (newest-first + capacity, gradient-ends mapping, NaN/out-of-range clamp, newest-row-on-top render). 245 tests, clippy clean.
- [x] Step 3.15: Global Mute + Help popup. DONE + CONFIRMED (2026-12-07 review). `GlobalField::Mute` (after Volume) and `GlobalField::Help` (after Theme); `AppState::muted` + `effective_volume()` (what the engine gets), persisted as `muted`; `m` accelerator (the earlier spec's `d` was never implemented). `ui::help` (sections table, `HelpView` scroll model reconciled with the screen size each frame, centered renderer) per 6.4; `?` accelerator, modal keyboard + mouse handling. 504 tests, clippy clean.
- [x] Step 3.16: Click-to-tune in the spectrum and waterfall (6.2, 6.3). DONE + CONFIRMED (2026-12-07 review). `HitTarget::Plot { x, cols }` recorded over the spectrum plot (incl. its ruler) and the waterfall whenever the display is ON; `spectrum::col_to_offset` is the exact inverse of `freq_to_col` (middle column = DC). `AppState::click_tune(hz)` snaps to the active VFO's snap interval and reuses `tune_active_to` (Center: re-center the source, other VFOs keep their offsets; Free: move the VFO, SDR++ normal tuning when its channel leaves the span). Alignment fixes found on the way: the waterfall now draws in the spectrum's plot columns (it used the full width, so it was stretched against the trace and the bookmark strip), and the spectrum's dB labels are fixed-width so ratatui's Chart always keeps the `PLOT_LEFT_COLS` gutter (3-character labels like `-70` had shifted the trace one column left of the markers). Verified live in tmux with SGR mouse clicks. 514 tests, clippy clean.
- [x] Step 3.17: Resizable left panel (5, 6.3). DONE + CONFIRMED (2026-12-07 review). `GlobalField::Panel` stepper `Panel:[◂ N ▸]` between Theme and Help (`HitTarget::PanelStep` for the arrows); `Ctrl+Shift+Left/Right` accelerators (`Action::PanelNarrower/PanelWider`). `ui::layout::left_panel_width` clamps the requested width to 32..96 and to the screen (right side keeps 40 columns); `compute_layout` takes the requested width. `AppState::resize_left_panel` steps from the width actually shown (`screen_width` recorded each frame), so a narrow screen never needs dead key presses. Persisted as `left_panel_width` (clamped on load; old configs get 32). Verified live in tmux (Ctrl+Shift+Right x5 -> 42, saved and restored). Note: the Global bar's second line is now 80 columns with borders under the Default theme (exactly fits an 80-column terminal); a longer theme name such as `Retro terminal` pushes `[?] Help` off the edge there (its `?` accelerator still works). 520 tests, clippy clean.
- [x] Step 6: Secondary VFOs. REPLACED by version 1.0.0 (section 37, multiple VFOs). Add/remove via visible `[+ Add VFO]`/`[Remove]`, naming, active-VFO frame, keep-distance retune (center/free), per-VFO enable/collapse. Review: VFO collection ops, offset preservation. Superseded by version 1.0.0 (section 37, steps 37.13).
- [x] Step 7: Bookmarks (done before Step 6 at the user's request). DONE + CONFIRMED (2026-12-07 review). Implemented per section 9. `bookmarks::model` (Bookmark/BookmarkList/BookmarkStore, UTC on-air logic ported from SDR++ `bookmarkOnline`, `UtcNow` from the system clock without a date crate, JSON store with atomic save, `StoreFile` mtime tracking for multi-instance reload); `bookmarks::manager` (lists, field/button cursors, sort, find filter, selection, scroll window, view settings; dialogs and tuning returned as `Request`s); `bookmarks::editor` (the modal form); `ui::text_input` (shared single-line input: char cursor, digits-only/limit, select-all-on-focus); `ui::prompt` (name prompt); `ui::bookmark_strip` (SDR++ row packing + render, ticks, hits); `ui::bookmark_view` (module body + editor render); `vfo::model::normal_tuning_center` (SDR++ normalTuning) and `RadioModule::apply_settings`. Keyboard: a text-capture mode (`AppState::text_capture`, `run::translate_text_key`) so letters typed into names/filters are text, not accelerators. Mouse: rows, buttons, strip labels, prompt and every editor field/digit/weekday/button are click targets. 391 tests, clippy clean.
- [x] Step 7.5: Source decimation (requested before recording, to save baseband bandwidth). DONE + CONFIRMED (2026-12-07 review). `dsp::power_decimator` ports SDR++'s `PowerDecimator`/`DecimatingFIR` with its 2x..64x plans and the verbatim taps (`dsp::decim_taps`, generated from `decim/taps/*.h`); block-boundary invariant, exact `len/ratio` output count, >60 dB alias rejection. Source module `Decimation:` field (popup, Left/Right, wheel, click) shows the effective rate. Engine decimates right after the stream read and feeds the FFT and the VFO chain at the effective rate; `Command::SetDecimation` rebuilds decimator, analyzer and chain live. 401 tests, clippy clean.
- [x] Step 8a: Per-VFO recording (Audio, Master Baseband). DONE + CONFIRMED (2026-12-07 review). `record::wav` (16-bit PCM writer, SDR++ Int16 scaling with saturation; ICMT written at close, after `data`, so `end_time` is real; reader for playback/tests), `record::naming` (SDR++ template tokens + `$n`, UTC clock, unique names, part names), `record::recorder` (writer thread fed by a bounded channel, never blocks the DSP thread, counts drops; splits at the 4 GiB RIFF limit and on a sample-rate change into `_partN.wav`). Taps as in SDR++: Baseband = the decimated IQ, Audio = the VFO's audio before the volume. Radio module rows `Rec:` (Audio/Baseband, Baseband only on Master, locked while recording), `Name:` (template prompt), `Dir:` (folder prompt, default `~/ShellSDR/recordings`), `[Record]`/`[Stop]` with elapsed time, size, drop warning or error. Recording runs while the source runs; Stop ends it; an engine restart continues in a new file; the switch is never persisted. ICMT key list frozen in `src/record/mod.rs`. 427 tests, clippy clean. Remaining in Step 8: scheduler, baseband file source.
- [x] Step 8a.1: CW tone up to 3000 Hz (user request, before the scheduler). DONE + CONFIRMED (2026-12-07 review). Range 250..3000 Hz in the Radio field, bookmarks and the bookmark editor (shared `vfo::model::CW_TONE_MIN_HZ`/`CW_TONE_MAX_HZ`). The CW IF rate follows the pitch above SDR++'s 1250 Hz (`dsp::chain::cw_if_rate`), so a 3000 Hz pitch is not aliased (it would come out at ~906 Hz on the 3906.25 Hz IF). Tests: a 3000 Hz pitch at 100 and 500 Hz bandwidth from 2 MHz, and an unchanged IF for 250..1250 Hz.
- [x] Step 8b: Recording scheduler, Phase 0 + 1. DONE + CONFIRMED (2026-12-07 review). Phase 0: `schedule::window` (weekly UTC windows: occurrence identity, next start, overlap, local-time shift with weekday rotation, clock sanity; `Bookmark::is_online` now uses its time rule) and `bookmarks::model::atomic_write`. Phase 1: the Schedule module per section 9b: `schedule::job` (bookmark-driven job, tuning snapshot), `schedule::planner` (pure level-triggered state machine: source ownership, skip on user Stop, manual recording priority, retry backoff, Once, master switch), `schedule::module` (view state), `schedule::editor` (form, bookmark picker, local time), `schedule::store` (per-instance JSON), `schedule::glue` (AppState effects: tune Master to the bookmark, center + VFO, record), `ui::schedule_view`, mouse/keyboard wiring. No controller extraction was needed: the scheduler drives the existing desired-state switches. 491 tests, clippy clean.
- [x] Step 8c: Scheduler actions + VFO mute. DONE + CONFIRMED (2026-12-07 review). Per-VFO mute (`Vfo::muted`, `RadioField::Mute`, `[ ] Mute VFO`, persisted; zeroes the engine gain while one chain exists). Jobs gain `action` (`JobAction::Record`/`Tune`) and `mute`; the editor's Action field cycles Record audio / Record baseband / Tune only, plus a Mute checkbox; the planner's `Effect::StopJob` carries the action, `JobState::Recording` became `Active`; the glue mutes/restores and records only for Record jobs.
- [x] Step 8c.1: Clean terminal start/exit (user request). DONE + CONFIRMED (2026-12-07 review). On start the alternate screen is explicitly cleared and ratatui's buffers reset, so no shell output shows through the first frame; on exit (and on a panic) the screen is cleared before leaving the alternate screen, so no UI is left in the terminal or its scrollback even where the alternate screen is unsupported. Native prints *during* a session are still only silenced around device open/stream activate. 538 tests, clippy clean.
- [x] Step 8d: Baseband file source (section 7.2). DONE + CONFIRMED (2026-12-07 review). `source::file` (`describe`/`probe`: I/Q 16-bit PCM or 32-bit float, center from ICMT then the SDR++ file-name rule; `IqReader` seekable frame reader; `Pacer` real-time pacing), `record::wav::WavInfo::format`. `SourceModule` File fields (`FilePath`, `FileTransport`, `FileBack`, `FileFwd`, `field_row` for the read-only rows between them), `FileView` (meta, error, position, pending seek, button cursors), kind-aware `selected_sample_rate`/`stream_key`/`source_label`. `AppState::load_file`/`press_file_button`/`file_finished`/`center_band` (center locked to the file). Engine `Input::{Soapy, File}` with `Command::Seek` and shared position/EOF; the event loop forwards seeks, mirrors the position, and stops + rewinds at the end. Config `source_kind` + `file_path`. File-open dialog `ui::file_browser` (folder navigation, WAV filter, header details, type-ahead, buttons, mouse), user request after review. Verified on `wav/20261104T100029_baseband_13264000Hz.wav`: 3.010 s played in 3.01 s wall, 20 spectrum fps, seek, start at an offset, EOF stop. 575 tests, clippy clean.
- [ ] Step 8: Recording + scheduler + RIFF metadata. Per-VFO Audio record, Master Baseband record, filename templates, scheduler intervals, WAV ICMT write; baseband file source reads center freq. Freeze ICMT key list. Review: template, ICMT round-trip, scheduler firing, WAV write+reread.
- [ ] Step 9 (superseded by 0.2-2, section 13.12): Decoder seam validation (no shipped decoders). Confirm `VfoProcessor` trait cleanly supports a stub text decoder VFO (disabled Master, collapsed rows). Review: seam works end-to-end with a dummy decoder.
- [ ] Step 10: Pi hardening. Footprint + CPU measurement on Pi 3, low-fi validation, RSPduo IFGR/RFGR verified on hardware. Review: measured budgets acceptable.

Version 0.2.0 steps: section 13.12.

(Steps are reorderable on request. Power spectrum and waterfall were raised ahead of secondary VFOs / bookmarks at the user's request, and Bookmarks (Step 7) was done before Secondary VFOs (Step 6). Recording is grouped after VFOs exist.)

## 13. Version 0.2.0: VFO types, Work Area, versioned files (DONE, CONFIRMED 2026-12-07)

Decided in the 0.2.0 design Q&A (2026-11-21) and implemented the same day (steps in 13.12); the sections it changes carry a "0.2.0" pointer here. Where the build differs from the first plan, the text below says so ("as built"). The version was bumped to `0.2.0` in step 0.2-1, since the files a 0.1.x build reads as "newer" are written from then on. Roadmap after it: 13.11.

### 13.1 Scope
- One VFO (Master) whose type can be changed in its own panel. Secondary VFOs (Step 6) stay out of 0.2.0, but every new structure is keyed by VFO name so Step 6 needs no schema change.
- The only type in 0.2.0 is `Voice`: today's demodulators (NFM/WFM/AM/DSB/USB/LSB/CW), unchanged in sound (the `examples/iq_wav_demod` A/B must give the same output before and after).
- Keep in mind (not designed here): 0.2.1 adds a `DSC` type whose core is an external `.so` and whose native output is decoded messages, not audio.

### 13.2 VFO type seam
- A `VfoType` trait (registry of the types compiled in) replaces the planned `VfoProcessor` (8.2, Step 9). Per type:
  - `id()`: the persisted type name (`"Voice"`).
  - `availability()`: `Ok`, or `Unavailable(reason)` when its library could not be loaded (13.9). An unavailable type is listed but cannot be selected; a VFO, bookmark or job using it is inert.
  - `defaults()` and `schema(&settings)`: the type's settings as a JSON object and its field descriptors (13.3). The schema is computed for the current settings, so ranges and steps may depend on other fields (Voice: bandwidth step and minimum depend on the mode).
  - `normalize(&mut settings, changed_key)`: applies dependent rules and validates (Voice: a mode change resets bandwidth and snap to the mode defaults; CW tone 250..3000 Hz).
  - `native_output()`: `Audio` (48 kHz mono WAV) or `Data` (format decided by the type, 0.2.1).
  - `native_token()`: the `$t` value of its native recording (`audio` for Voice).
  - `min_baseband_rate(&settings)`: the lowest IQ rate it decodes from (Voice: 1.25 x bandwidth); see 13.6.
  - `build_processor(&settings, source_rate, offset)`: its DSP (`VfoProcessor`: wideband IQ in, native output out, plus the channel IQ and meters for its view). As built, Voice's processor is the whole `VfoChain` (NCO, channelizer, demod, AF), unchanged: a settings change rebuilds it, as a mode change did before. Audio through the seam is sample-identical to the old path in all seven modes (test).
  - Also `bandwidth_hz`, `snap_hz`, `mode_label` (`$r`, status bar) and `summary` (lists: `USB 2.3 kHz`).
  - Code: `vfo::types` (`mod.rs` trait + registry, `schema.rs`, `voice.rs`, `libs.rs`). Unit tests compile a second, data-output type (`Test`) into the registry, so type switching is tested; the shipped build has only Voice.
- The Work Area view of a type (13.5) lives in `ui`, looked up by type id, so the DSP seam does not depend on ratatui.
- Changing a VFO's type rebuilds only that VFO's processor (as a mode change does today); its frequency stays.

### 13.3 Settings schema (JSON API between VFO types, the VFO panel and bookmarks)
- A schema is a list of fields: `{"key", "label", "kind", "default", "bookmark": bool, "visible_if": {"key": [values]}}` plus per-kind data. Kinds: `text` (`max_len`), `integer` and `number` (`min`, `max`, `step`, `unit`), `frequency_hz`, `choice` (`options`: list of `{value, label}`; optional `radio_columns`: shown in the VFO panel as that many radio buttons to a row instead of a picker, 0.5.10-b, spec 59.7), `bool`.
- `bookmark: true` marks the settings a bookmark stores and applies (Voice: mode, bandwidth, CW tone, AM AGC). The rest are VFO-only (Voice: snap, squelch, recording choices).
- One schema-driven form renderer builds both the VFO panel's type rows and the bookmark editor's type rows, keyboard and mouse included (same field states and hit targets as today), so the two cannot diverge. After each change the form calls `normalize` and re-reads the schema.
- Unknown keys in a settings object are kept untouched on save (forward compatibility).

### 13.4 Per-VFO settings hierarchy (config)
- `VFO -> Type -> settings`. Common to all types of a VFO: name, frequency, enabled, collapsed, active type, audio device, mute, name template. Per type: everything else (Voice: mode, bandwidth, snap, CW tone, AM AGC, squelch, the recording checks of 13.6).
- TOML shape (per profile, `--config`):
  ```toml
  min_version = "0.2.0"
  [work_area]
  layout = "Tabs"        # Tabs | Split
  tab = "Spectrum"       # Spectrum | Vfo
  [vfo.Master]
  frequency_hz = 14200000
  vfo_type = "Voice"
  audio_device = "default"
  muted = false
  rec_template = "$t_$f_$h-$m-$s_$d-$M-$y"
  [vfo.Master.types.Voice]
  mode = "Usb"
  bandwidth_hz = 2800.0
  rec_native = true
  rec_baseband = false
  rec_minimize = false
  ```
- Each type the VFO has used keeps its table, so switching back restores it. A table of a type this build lacks is kept verbatim.
- Recording choices (Native, Baseband, Minimize) are therefore persisted per VFO per type.

### 13.5 Work Area
- The right side (bookmark strip + spectrum + waterfall) becomes the Work Area, with two layouts, persisted as `work_area.layout`:
  - Tabs: a one-line tab row on top, `[Spectrum] [Master: Voice]`, both clickable; the selected tab is persisted (`work_area.tab`). The Spectrum tab is today's view.
  - Split: two equal halves, the VFO view on the left (next to the left panel), today's view on the right; the tab row turns into the halves' titles.
- Global bar: a `[Tabs]`/`[Split]` control at the end of the first line (as built: the second line was already 80 columns; with both displays OFF the first line is 72). Accelerators: `w` switches the tab, `l` toggles the layout; both are in the help table (6.4). The tab row shows the same hint (`w: switch, l: Split`).
- The VFO view shows the active VFO's type view. Hidden views cost no CPU (their FFTs are not fed), like the spectrum OFF rule.
- Voice view (0.2.0), stacked top to bottom:
  - Zoomed channel: spectrum + waterfall of about +/-1.5 x bandwidth around the channel center (for USB/LSB the channel sits bw/2 beside the dial), limited to what the channel IQ holds (AM: about +/-7.8 kHz), filter edges drawn dim (`┊`), the dial marked. A click in it moves only the VFO (the source stays), snapped to 10 Hz (for CW/SSB, where one wide-view column is about 25 kHz). Fed by a small FFT of the VFO's channel IQ before the channel filter.
  - Audio waterfall: the demodulated audio 0..4 kHz (CW pitch, SSB voice band). Fed by a small FFT of the 48 kHz audio.
  - Meters line: `Level -42 dBFS  SNR 18 dB  AGC +23 dB` (level after the channel filter; SNR = passband mean over the median of the bins outside it; `AGC off` when the mode has none). Squelch is not implemented in ShellSDR yet, so it has no meter.
  - Recordings list: this VFO's recordings of the session (name, length, size, drops).
- Pi 3 budget: both view FFTs small (DEFAULT 512 points, 10 fps), measured in Step 10.

### 13.6 Recording: native, baseband, or both
- VFO panel rows (as built: one row per checkbox, each a cursor stop): `Rec: [x] Native (audio)`, `     [ ] Baseband`, `     [ ] Minimize baseband`, then today's `Name:`, `Dir:` (the recordings folder of the VFO's type: each type has its own, `recordings_dirs` in the profile keyed by the type id; a type without one uses the common `recordings_dir`, default `~/ShellSDR/recordings`) and one `[Record]`/`[Stop]` that starts and stops every checked output together. At least one check is required to record (otherwise the reason shows next to [Record]); the checks are locked while recording.
- Native: the type's output (Voice: audio before the volume, as today).
- Baseband: the IQ after the Source decimation (as today; no longer Master-only, though Master is the only VFO in 0.2.0).
- Minimize baseband: done after the Source decimation and independent of it: NCO shift to the VFO frequency, then the existing power-of-two channelizer to `effective_rate / 2^k`, the smallest that is at least `min_baseband_rate`. As built, Voice's minimum depends on the mode, because SSB sits beside the dial and CW is shifted up by its pitch: AM/NFM/WFM 1.25 x bandwidth, DSB/USB/LSB 2.2 x bandwidth, CW 2.2 x (pitch + bandwidth/2). Examples at 2 MHz: AM 10 kHz -> 15.625 kHz; USB 2.8 kHz -> 7.8125 kHz; CW 200 Hz at 800 Hz -> 3.906 kHz. The rate is fixed when the recording starts; the minimizer stays on its frequency when the source retunes. ICMT `center_freq` is then the VFO frequency, so the file plays back with the VFO at offset 0.
- Playback: a minimized file plays and demodulates in the same mode (the chain runs at the file's rate when it is below the mode's IF rate; tests for USB, AM and CW check the recovered tone). Opening a minimized file also puts the VFO back on the recorded frequency, type and settings (ICMT `vfo_freq`, `vfo_type`, `vfo_settings`), since the file is only the VFO's channel.
- File names: same template. `$t` expands to the native token (`audio`) or `baseband`. When the template has no `$t`, `_n` (native) or `_b` (baseband) is added before `.wav` (and before `_partN`). Both outputs of one recording share the same timestamp. The time tokens are UTC; a template can say so with a literal `Z` after the seconds (`$y$M$d-$h$m$sZ`), and a name read back (`dsc::time::base_time_from_name`) is UTC when a `Z` follows its seconds, local time otherwise (0.4.32).
- ICMT `format_version` 2: adds `vfo_type`, `vfo_settings` (the type settings as compact JSON), `minimized` (0/1); `rec_type` becomes the native token or `baseband`; `center_freq` is the IQ's center for a baseband (the source center, or the VFO for a minimized one) and the source center for a native file, as before. Playback keeps reading version 1 files. The session's finished recordings are listed in the Voice view.

### 13.7 Bookmarks v2
- A bookmark is: common fields (name, frequency, UTC window, days, geo info, notes) + `vfo_type` + `settings` (that type's `bookmark: true` fields). [Add] captures the active VFO's type and bookmark settings.
- Editor: the common fields, then a `Type:` choice of the available types; switching it rebuilds the type rows from that type's schema with its defaults (as Mode resets Bandwidth today). The type rows come from the schema renderer (13.3).
- Unknown type (a borrowed bookmark from a build with other types, or a type whose library failed to load): listed and drawn on the strip in `dim` as `?DSC`; the common fields stay editable; its `settings` are saved verbatim; Tune and new jobs are refused with a message. Its `Type:` row is read-only.
- Tuning applies the type first, then its settings, then the frequency (same Center/Free rules as 9).

### 13.8 Scheduler
- Editor: `Action` becomes two radio rows, `( ) Tune only` and `( ) Record`, with `[x] Native [ ] Baseband` under Record (at least one; disabled under Tune only). Minimize comes from the VFO's own setting for the bookmark's type at run time.
- The job's tuning snapshot becomes `vfo_type` + `settings` (from the bookmark).
- When a job starts and the bookmark's type differs from Master's, the job switches Master to that type and its settings for the run, then restores the previous type (with its settings) afterwards, like the mute restore. Back-to-back jobs restore the state from before the first one.
- A job whose type is unknown or unavailable never fires; its details line says why.
- Job row action letters: `T` tune, `N` native, `B` baseband, `NB` both (two columns, then `m` and `!`): `›x 0600-0630 NBm NAVTEX`.
- As built: the editor rows are `( ) Tune only`, `( ) Record`, `    [x] Native`, `    [ ] Baseband`, `Mute`; under Tune only the output and Mute rows are disabled. A Record job with neither output is refused ("Choose Native or Baseband to record"). A bookmark of a type this build lacks cannot be picked for a job.

### 13.9 Versioned files and migration
- Every persisted file gets `min_version`: the lowest ShellSDR version that can read it (semver string). Missing means `0.1.0`.
- Profile TOML: a 0.1.0 file is copied to `<name>.toml.0.1.0.bak`, then migrated in memory (`vfos[]` -> `[vfo.<name>]` with type Voice; `rec_type` Audio/Baseband -> `rec_native`/`rec_baseband`) and written as 0.2.0 on the next save.
- Bookmarks: 0.2.0 uses `bookmarks.v2.json`. If it is missing, `bookmarks.json` is read once and migrated into it (every bookmark becomes Voice, its mode settings become `settings`); the old file is never written again, so a 0.1.x instance keeps working on it. The mtime reload watches the v2 file.
- Schedule: likewise `<profile>.schedule.v2.json`, migrated once from `<profile>.schedule.json` (`rec_type` -> the Native/Baseband checks, tuning -> type Voice + settings).
- A file whose `min_version` is newer than the running build is loaded best effort and read-only: it is never saved, and the status bar warns.
- Migration is a pure function per file and version step (`0.1.0 -> 0.2.0`), unit-tested with real 0.1.x samples.

### 13.10 Libraries and delivery
- Types with an external core library are compiled in (cargo feature per type) and `dlopen` their `.so` at runtime (`libloading`), so a missing library only makes that type unavailable (13.2); the binary always starts.
- Search order: `$SHELLSDR_LIB_DIR`, `<exe dir>/../lib/shellsdr`, `/usr/local/lib/shellsdr`, `/usr/lib/shellsdr`.
- `tools/dev` and the CI tarball gain `lib/shellsdr/` (empty in 0.2.0; a type's `assets/lib/<arch>/*.so` is copied there), installed by the same `sudo tar -C /usr/local -xzf ...`. README updated. Verified: the x64 and arm64 packages build in Docker, glibc floor still 2.39, no new runtime dependency (`libloading` uses glibc's `dlopen`).

### 13.11 Roadmap after 0.2.0
- 0.2.1: `DSC` VFO type (section 14). As decided in 14.1, its core is compiled in (ported from DSQrust), not an external `.so`.
- 0.3.0: Work Area pages, simpler side modules and the Report module (sections 19, 20); later the network remote and a graphical window (21).
- Later: notches for Voice (user-placed notch filters, as in SDRuno / SDRconnect; done in 0.4.14, section 35, on the channel before the demodulator); secondary VFOs (Step 6; planned as 1.0.0, section 37); `--headless`.

### 13.12 Steps (strict TDD, each reviewed before the next)
- [x] 0.2-1: Versioning + migration framework (`version.rs`): `min_version` in the TOML and both JSON files, `<file>.0.1.0.bak` for a legacy profile, read-only newer files (status bar `READ-ONLY: ...`), `bookmarks.v2.json` / `<profile>.schedule.v2.json` migrated once from the 0.1.x files, which are never written again. DONE + CONFIRMED.
- [x] 0.2-2: `VfoType` seam + registry; `Voice` wraps the chain; settings as JSON; the engine builds the processor through the registry (`Command::SetVfoSettings`). Sample-identical audio (test). DONE + CONFIRMED.
- [x] 0.2-3: Schema (`vfo::types::schema`) + `ui::schema_form`; hierarchical config (13.4, migration from `[[vfos]]`); `Type:` row (picker, Left/Right); the Voice rows are `RadioField::Setting(i)` from the schema. DONE + CONFIRMED.
- [x] 0.2-4: `RecChoice` per type, `RecKind`, `recording_plans` (one writer per output), the engine's `RecTaps` + `Minimizer`, `_n`/`_b` suffixes, ICMT v2, minimized-file playback and VFO restore. DONE + CONFIRMED.
- [x] 0.2-5: Work Area frame: `compute_layout_with`, tab row, Split, `[Tabs]`/`[Split]`, `w`/`l`, persistence, FFT off while the spectrum tab is hidden. DONE + CONFIRMED.
- [x] 0.2-6: Voice view (`ui::vfo_view`): zoomed channel (fine click-to-tune until 0.4.14, where a click places a notch instead), audio waterfall, meters, recordings list; engine `VfoViewFrame` (512-point FFTs at 10 fps, only while the view is on screen). DONE + CONFIRMED.
- [x] 0.2-7: Bookmarks v2: `vfo_type` + `settings`, 0.1.x fields migrated on load, schema-driven editor with `Type:`, unknown types inert (`?Name` dim on the strip, `?DSC` details, Tune refused with a notice, settings kept). DONE + CONFIRMED.
- [x] 0.2-8: Scheduler: Tune only / Record + Native/Baseband, typed tuning snapshot, type switch + restore, jobs of an unknown type never fire (`Never: DSC not in this build`), migrated jobs. DONE + CONFIRMED.
- [x] 0.2-9: Library loader (`vfo::types::libs`, search order 13.10), `lib/shellsdr` in packages and CI, version `0.2.0`, README / HANDOVER. DONE + CONFIRMED.

## 14. Version 0.2.1: the DSC VFO type (DONE, CONFIRMED 2026-12-07)

Decided 2026-11-21 (Q&A after the 0.2.0 build). Sources: the DSC seed (`DSC-Decoder-Seed`: requirements, algorithms, conformance vectors), the C++ ncurses decoder (`/home/sp/Programs/dsc`: the interface copied for the Work Area) and DSQrust (Rust + Qt 6: the decoding and data library ported here).

### 14.1 Core
- Compiled in, not a `.so` (this replaces 13.11's plan): DSQrust's library is ported to `src/dsc/` (decoder, parser, domain tables, record model, NDJSON store, enrichment, stations, online lookup, alerts, presentation). The `lib/shellsdr` loader stays for future C/C++ cores.
- The seed's conformance suite is copied to `tests/dsc/conformance/` and run by DSQrust's runner, ported as the integration tests `dsc_conformance` and `dsc_runner_selftest`.
- New dependencies: `jiff` (time zones, the day file's local date) and `ureq` (aprs.fi lookup, as DSQrust; TLS by `rustls` + `ring`, compiled in). Verified: the x64 and arm64 packages build in Docker, glibc floor still 2.39, no new runtime library (the binary needs the same `libSoapySDR`, `libasound`, `libc`, `libm`, `libgcc_s`).

### 14.2 Signal path
- The VFO frequency is the DSC frequency itself (e.g. 8414.5 kHz), not a USB dial. There is no audio: the processor decodes the IQ directly.
- `NCO(-offset)` -> the power-of-two channelizer to the smallest `rate / 2^k` >= 8 kHz (as built: the seed's filter divides by `sinc(2 i fc)`, which turns negative below about 8 kHz, so the demodulator needs at least that rate; at 2 MHz the channel runs at 15.625 kHz) -> a slow AGC (DSQrust's discriminator takes the log of integer levels, so the input is normalized to a fixed RMS) -> the seed's demodulator with complex input: the mark tone at +85 Hz, the space tone at -85 Hz -> the receiver -> calls.
- The demodulator is DSQrust's, generalized: the audio path (`process(&[i16])`, used by the conformance suite) feeds `(x, x)` into the same complex core, so both paths share one implementation.
- `bandwidth_hz` 400 (markers), `snap_hz` 500 (DSC frequencies end in .0 or .5 kHz), `min_baseband_rate` 8000 (a minimized file must still decode), `mode_label`/`summary` `DSC`, native token `dsc`.
- Meters for the view: the tone level (0..1, seed 06 2) and the state: SILENT, ACTIVITY (level > 0.6), DECODING (the receiver is reading a call).

### 14.3 Settings (`[vfo.Master.types.DSC]`)
- Schema (VFO panel): `message_dir`, the directory of the day files (picked with the directory browser, typed, or empty = the DSC type's recordings folder, `Dir:`; until 0.2.2 `$XDG_DATA_HOME/ShellSDR/dsc`).
- Kept in the same table but set from the Work Area's Tools menu (not in the schema, so not in the panel or bookmarks): `location` (`lat, lon` or empty), `lookup` (aprs.fi on/off), `api_key`, `endpoint`, `alert_sound`, `alert_urgency`, `desktop_notify`, `save_dir`, `detail_layout`.
- Only the processor-relevant part of the settings rebuilds the processor (`VfoType::dsp_settings`); DSC has none, so a Tools change never interrupts a call being read.

### 14.4 Native output: the messages
- The native recording of DSC is always on: while the radio runs and the VFO is DSC, every call is recorded (seed STO-01), even duplicates and garbled ones. It cannot be disabled.
- VFO panel: `Rec: [x] Native (dsc, always)` is shown checked and locked (as built: the panel is 30 columns wide); `[ ] Baseband`, `[ ] Minimize baseband`, `Name:`, `Dir:` and `[Record]` work as for Voice but `[Record]` records the baseband only (without Baseband checked it says `Check Baseband to record`). Audio and Mute rows are hidden (no audio).
- Records: DSQrust's schema (v 2), one line per call appended to `<message_dir>/YYYY-MM-DD.ndjson` by local date (seed STO-02, STO-03, STO-08), on a writer thread. Source label = the VFO frequency (`8414.5 kHz`). Time: the wall clock at the call's phasing (time source `wallclock`); during file playback, the file's recorded start time plus the play position (`filename`).
- Enrichment as DSQrust: station CSVs in `<message_dir>/stations/`, the built-in coast stations, the position cache, the user's location and distances; aprs.fi lookup on a worker when enabled with a key; alerts (distress always, urgency if enabled).

### 14.5 Only today's messages
- The view shows the current local day only: today's day file at start, then every line appended to it, by this VFO or by another ShellSDR instance writing to the same directory (re-read about every second; this VFO's own records are shown at once and not twice). At local midnight it switches to the new day. No other day file can be opened (the standalone `Open`, `WAV`, `Live`, `Stop` and `Quit` commands do not exist here).
- Changing `message_dir` reloads the view from the new directory.

### 14.6 Work Area view (the ncurses decoder's interface)
- Status box: `LIVE*` (radio running, VFO is DSC) or `Stopped`, `msgs: n`; one row for this VFO: Channel (VFO frequency), Source (device or file), Status (`idle`, `silent`, `activity`, `DECODING...`, `API_REQ...`) with a level bar. The alert banner sits on top while an alert is active.
- Messages box (`Messages: x of n  Pages: p of q  File: YYYY-MM-DD`): TIME, severity letter, SRC, FMT, CATEGORY, FROM, TO; severity shown by letter and colour; garbled (`!!`) rows dim.
- Detail box (on demand): the DSQrust detail text (identification, parties with country, name, position and distance, distress, messages 2/3, expansion, reception, raw symbols), scrollable. Beside the list on a wide view, below it on a tall one; F3 cycles `Auto View` / `Horizontal` / `Vertical`.
- Function-key bar at the bottom of the view (Midnight Commander style, clickable): `1Help 2Save 3Layout 5Copy 6Detail 7Search 8Follow 9Menu`. F-keys are reserved for Work Area views: ShellSDR itself binds none. They act on the active VFO's view whenever it is on screen (Tabs or Split), whatever has the focus.
- F9 menu bar (keyboard and mouse): View (Detail, Detail layout, Follow/Hold), Filter (Search, Distress only, Clear filters), Tools (Set my location, Online ship lookup, Set aprs.fi API key, Alert sound, Alert on urgency, Desktop notifications, Reload stations, Acknowledge alert), Help (Keys, About).
- Focus: when the view is visible, the Work Area joins the Tab cycle after Schedule (messages, then the detail when open). Focused: Up/Down/PgUp/PgDn/Home/End move the selection (switching to Hold), Enter opens/closes the detail, `/` search, `d` distress only, `f` follow, `a` acknowledge the alert, `b` alert sound, Esc clears the filters. Other keys keep their ShellSDR meaning.
- Search (seed VIEW-06), distress-only (VIEW-07), Follow/Hold (06 6), Save to `.txt` (offers the message folder; 0.2.1 and 0.2.2 remembered the last directory in `save_dir`, now unused), Copy (`wl-copy`, `xclip` or `xsel`).
- Alerts: banner until acknowledged, the terminal bell when `alert_sound` is on, `notify-send` when `desktop_notify` is on; while the DSC view is hidden the status bar shows the alert.

### 14.7 Scheduler and bookmarks
- A DSC job: Native is always on (its check shown locked). `Tune only` switches Master to DSC with no end (it stays until another job or the user changes it); `Record` is the same with an end time, after which the previous type is restored; Baseband is optional.
- A DSC bookmark is its type and frequency (DSC has no bookmark settings).

### 14.8 Version
- `Cargo.toml` 0.2.1. `FILE_MIN_VERSION` stays `0.2.0`: a 0.2.0 build reads 0.2.1 files and shows DSC bookmarks, jobs and VFO tables as an unknown type (13.7), keeping them verbatim.

### 14.9 As built
- Day files of other dates: a call whose local date is not today (file playback of an older recording) is written to its own day file and not shown; a notice names the file.
- File playback time: the file name's start time (seed TIM-02, `YYYYMMDD` + `HHMMSS`), else its modification time, plus the play position.
- The status bar shows an active alert too (red), so it is seen with the view hidden.
- Keys: letters ShellSDR does not bind now reach the focused view (`Action::Char`), and `F1..F12` arrive as `Action::FKey`, used only by the DSC view; elsewhere they do nothing.
- Fixed with 0.2.1 (a 0.2.0 bug): a Tune only job of another type had its type restored on the next tick (only Record jobs count as running); it now stays (14.7).
- A DSC Record job without Baseband records nothing extra (the messages are always recorded) and only holds DSC for its window.
- Tests: the seed's 17 suites (`dsc_conformance`, all normative cases pass; `detail` and two `list-row` cases are informative wording differences, as in DSQrust), `dsc_iq_decode` (all 15 audio vectors decoded through the IQ path with the same symbols), the service, the glue, the view, the scheduler rules. `examples/dsc_baseband.rs` writes a synthetic baseband with three calls for trying the view.

### 14.10 Steps
- [x] 0.2.1-1: Port the DSQrust library to `src/dsc/` with its unit tests; conformance suite + runner pass. DONE + CONFIRMED.
- [x] 0.2.1-2: Complex demodulator core; `DSC` type + processor (channelizer, AGC, decoder); calls and meters from the DSP thread to the UI; IQ decode of the conformance recordings. DONE + CONFIRMED.
- [x] 0.2.1-3: `DscService`: today's view, writer thread, follow the day file, midnight, enrichment, lookup, alerts, notifications, settings. DONE + CONFIRMED.
- [x] 0.2.1-4: VFO panel (message folder, locked Native, baseband-only Record) and scheduler rules. DONE + CONFIRMED.
- [x] 0.2.1-5: The DSC Work Area view: boxes, F-key bar, F9 menu, dialogs, focus, mouse, help. DONE + CONFIRMED.
- [x] 0.2.1-6: Status-bar alert, README / HANDOVER, Docker packages. DONE + CONFIRMED.

## 15. Version 0.2.2: the FAX (weather fax) VFO type (DONE, CONFIRMED 2026-12-07)

Decided 2026-11-21 (after 0.2.1). Sources: the fax decoder `../FAX` (C++ library `fax::fax` + `fax` tool, GPL v3 core from OpenCPN via KiwiSDR) and its sibling design `../../workspace_ms/scheduler-station/docs/`.

### 15.1 Core: the FAX library, extended (FAX 1.3.0)
- Not ported to Rust: FAX has a C API (`include/fax/fax_c.h`) and a shared library `libfax.so.1`, which ShellSDR loads with `dlopen` (`fax::ffi`, found like every type library, 13.10). Without it the FAX type is unavailable (it cannot be chosen; a VFO or bookmark of that type is kept).
- FAX changes, committed in FAX in its own style:
  - `99c0663` Phasing fix: the line-start skip is taken only from the phasing lines directly after a START tone, and only when at least 75% of them look like phasing lines (one level with a single ~5% pulse). Chart lines after a false START (sparse text, a vertical frame) no longer shift the picture (DWD 3855 kHz at 48 kHz: from line 389 on it was shifted by 1360 samples).
  - `b7cb165` PNG output by default (`--pgm` keeps the old format). The PNG is valid while it grows: every 16 lines the zlib stream is sync-flushed, closed with an empty final stored block, the Adler-32 and IEND, and the IHDR height and CRC are rewritten; the next lines overwrite that tail.
  - `a3a7d01` Live decoding (`fax::LiveDecoder`): `FaxDecoder` runs as a demodulator only and the demodulated stream is kept (1 byte per sample at 12 kHz, 43 MB per hour, bounded by a cache limit, oldest dropped first), so a picture is drawn from it at any clock correction. Pictures: a START followed by real phasing lines begins an aligned picture; a START without phasing lines is ignored inside a picture; a STOP ends one; the gap after a STOP is a picture without START, dropped at the next START if shorter than 200 lines. In live mode the tones are detected on the whole line (no false START/STOP at 48 kHz). Slant jobs copy the lines and run in any thread. C API, `libfax.so.1` (only `fax_*` exported), `FAX_PORTABLE` (no AVX-512), ctest with a synthetic fax.
- Licence: the package includes `lib/shellsdr/libfax.so.1` and `share/doc/shellsdr/{libfax-NOTICE,GPL-3}`; the binary package as a whole is GPL v3 because of it; ShellSDR's own source stays MIT.

### 15.2 Signal path
- The VFO frequency is the fax's assigned (centre) frequency, as published (e.g. DWD 3855.0 kHz); markers show 1.2 kHz around it, snap 100 Hz. The processor (`vfo::types::fax::FaxProcessor`) is the Voice USB chain (3 kHz) with its dial 1900 Hz below, so the fax carrier is 1900 Hz audio. The 48 kHz audio plays (Audio and Mute rows as for Voice: `VfoType::plays_audio`) and goes as 16-bit samples (`DataItem::FaxAudio`) to the UI's `fax::service::FaxService`, which pushes it into the library (decimated to 12 kHz there). A minimized baseband keeps 12 kHz.

### 15.3 Settings (`[vfo.Master.types.FAX]`)
- Schema: `lpm` (120, 60, 90, 240; bookmark), `ioc` (576 or 288 -> width 1809 or 904 px; bookmark), `auto_slant` (on), `clock_ppm` (the clock correction in FAX's `-s` convention, -500..500, step 0.1). (0.2.2 also had `save_dir`, `Pictures:`; since 0.2.4 F2 Save writes to the FAX type's recordings folder and the key is dropped on load.)
- Not in the schema: `display` (`Blocks` / `Pixels`), `ppm_step` (0.1 / 1).
- None of them rebuilds the processor (`dsp_settings` is empty). A new LPM or IOC starts the decoder again (the pictures so far are dropped).

### 15.4 Pictures, cache, recording, saving
- The cache keeps up to half of the computer's memory (`MemTotal / 2`), then the oldest part is dropped.
- [Record] with Native writes each fax to its own PNG that grows line by line (valid at any moment), named by the recording template at the picture's start (`$t` = `fax`, `.png`, `_2`... if taken). A picture without START gets a file once it has 200 lines. A picture over 20000 lines (2 h 45 min at 120 LPM) continues in `_part2`, ... A change of the clock correction rewrites the current part from the cache. The lines a picture lost when the next START was found (a few, written already) are cut off when its file is closed. Baseband (WAV) can be recorded at the same time.
- [Save] (F2) writes the picture shown (from its oldest line in memory down to the last line on screen) to the FAX type's recordings folder (`Dir:`), named `YYYYMMDD-HHMMSS-<VFO>-<freq>Hz-FAX.png`, and frees the cache before its end (and the older pictures).

### 15.5 Straightening (slant)
- Manual: F4/F5 step the clock correction (0.1 or 1 ppm, `s` switches, `0` resets) of the picture shown and of the pictures still to come; it is redrawn at once. A manual step turns Auto off.
- Auto (on by default): the slant of the newest picture that grew by 100 lines (from 200 lines on) is measured on a worker thread from its last 2000 lines. Until a result is found the view says `Slant: waiting (n of 200 lines)` / `Slant: measuring (n lines)` in the accent colour; then it applies it (`Slant: -58.90 ppm auto (2000 lines, confidence 3.4)`) and saves it in the profile. Early values are rough: the estimator works on 1024 columns, so at 200 lines one column of drift is about 5 ppm (the reference fax gave -53.8 at 200 lines, -58.4 at 900, -58.9 from 1700), still under about 3 px of drift over the lines seen; F6 back on re-applies the value found. New pictures start with the last value. Turning Auto off (F6) keeps it.

### 15.6 Work Area view (`ui::fax_view`)
- Status lines: the state (`stopped`, `waiting`, `receiving`, `START`, `phasing`, `STOP`), the picture (n/total, fax / aligned / no START), its start time, lines, LPM/IOC, follow or hold; then the slant state, the cache use and REC with the file and lines.
- The picture fills the rest at full width, newest lines at the bottom while following. Unicode half blocks (truecolor, or the 256-colour greys without `COLORTERM=truecolor`); on Kitty, WezTerm and Ghostty (from the environment, not inside tmux/screen) `Pixels`: a real picture placed over the area after the frame with the Kitty graphics protocol (PNG, replaced when the view changes, at most every 2 s while it grows; removed under popups, help and the menu).
- Keys: `1Help 2Save 3Pixels/Blocks 4-ppm 5+ppm 6Auto/Manual 7Older 8Newer 9Menu`; when focused: Up/Down/PgUp/PgDn/Home scroll (hold), End follows, Left/Right older/newer, `s` ppm step, `0` zero, `c` clear (0.5.7-b: the picture being received is dropped up to now and goes on as a fresh start: its slant measured anew from the new lines, a recording of it continued in a new file; the library frees the older pictures with it, so with any in memory `c` asks to be pressed again; on an older picture it says End shows the one received). The menu: Picture (save, clear, older, newer, follow, pixels), Slant (auto, ppm -/+, step, zero), Help (keys, about).

### 15.7 Scheduler and bookmarks
- A FAX job: `Record` with Native records the PNGs for its window; `Tune only` switches to FAX for good (14.7 rules).
- A FAX bookmark stores LPM and IOC.

### 15.8 Steps
- [x] 0.2.2-1: FAX: phasing fix, PNG writer + default, LiveDecoder + C API + shared library, tests, FAX 1.3.0.
- [x] 0.2.2-2: ShellSDR: the `libfax` binding (`fax::ffi`), the FAX type and processor, data to the UI.
- [x] 0.2.2-3: `FaxService`: cache cap, pictures, slant worker, save, record.
- [x] 0.2.2-4: The FAX Work Area view (half blocks, Kitty), F-keys, menu, help.
- [x] 0.2.2-5: Recording and scheduler integration.
- [x] 0.2.2-6: Packaging (`libfax.so.1` built in Docker for both targets, licence notice), README / HANDOVER, version 0.2.2.

## 16. Version 0.2.5: the Digital VFO type (MFSK, pictures, RSID) (DONE, CONFIRMED 2026-12-07)

Decided 2026-11-21 (the user's request after 0.2.4). Sources: fldigi 4.1.23, checked against a real reception: Shortwave Radiogram 475 (WRMI 15770 kHz, AM), (a 30 min minimized baseband at 15625 Hz, fldigi's hand-cleaned text and its 11 pictures).

### 16.1 Port, not a library
- fldigi's MFSK receiver is ported to Rust in `src/mfsk/`, not wrapped as a `.so` like FAX. Reasons: the modem is entangled with fldigi's globals and FLTK (configuration, waterfall, picture windows, the trx thread), so a C library would be a rewrite of the glue anyway; the core that matters is small (sliding FFT, FIR, Viterbi, interleaver, varicode, picture receiver, RSID detector: about 1500 lines); it has to change anyway to take IQ instead of audio and to combine sidebands; a Rust port needs no second toolchain in the Docker packages and is tested with `cargo test`.
- Ported for receiving only, plus a test-only transmitter (`mfsk::tx`: varicode, convolutional encoder, interleaver, tones, pictures, RSID tones) that generates the test signals.
- Licence: the port is a derived work of fldigi (GPL v3 or later), so ShellSDR's source becomes GPL v3 or later from 0.2.5 (versions up to 0.2.4 stay available under MIT). `Cargo.toml` `license = "GPL-3.0-or-later"`, a `COPYING` file, README credits: fldigi (Dave Freese W1HKJ, Stelios Bounanos M0GLD, John Douyere VK2ETA and contributors), gMFSK (Tomi Manninen OH2BNS), the MFSK varicode (Murray Greenman ZL1BPU, Nino Porcino IZ8BLY), RSID (Patrick Lindecker F6CTE).

### 16.2 One type for the RSID text modes
- One VFO type, `Digital`, with a `Mode` choice like Voice. 0.2.5 has the MFSK family: MFSK-4, MFSK-8, MFSK-11, MFSK-16, MFSK-22, MFSK-31, MFSK-32, MFSK-64, MFSK-128, MFSK-64L, MFSK-128L (fldigi's names and parameters). Later modes RSID knows (PSK, Olivia, THOR...) are added to the same choice.
- Tuning as in fldigi: the VFO frequency is the dial (the AM carrier for a broadcast, the USB dial for amateurs) and the modem sits at an audio offset, `Carrier` (default 1500 Hz, 200..3800). Snap 100 Hz.

### 16.3 Signal path: IQ, no audio
- DSP thread (`DigitalProcessor`): NCO to the VFO frequency, the power-of-two channelizer to the smallest rate >= 8 kHz (15.625 kHz at 2 MHz), handed to the UI as `DataItem::DigitalIq`. No audio is produced or played (the Audio and Mute rows are hidden).
- Worker thread (`mfsk::service`): the sideband, then complex resampling to 8000 Hz (the modem; 11025 Hz for MFSK-11/22) and 11025 Hz (RSID).
  - `Upper`: the positive frequencies of the IQ (the upper sideband; a USB signal).
  - `Lower`: the IQ conjugated (the lower sideband mirrored, so its tones read the same).
  - `Both`: an AM carrier PLL (second order, 10 Hz, its phase detector behind a 100 Hz low-pass) turns the IQ so the carrier is real; its positive frequencies are then the upper sideband and its negative ones the lower sideband mirrored. Needs the AM carrier, the VFO within a few tens of Hz of it (the Radiogram recording: +16 Hz, locked at once).
- As built, `Both` is diversity, not a coherent sum: the modem runs fldigi's front end (Hilbert, mixer, band-pass, sliding FFT) once per sideband (`Rx::new_diversity`) and decides on the summed tone magnitudes, AFC and picture frequency on the summed phase products; the RSID detector adds the power of each audio frequency and its mirror (`Detector::set_fold`). Measured on the Radiogram recording: the coherent sum (the real part, i.e. synchronous AM) lost the closing RSID (2 of 15 tones cancelled by a selective fade that either sideband alone had clean) and decoded no better than one sideband (mean metric 90 to 92); diversity found every RSID and all 11 pictures with a mean metric of 95 to 97.
- The modem's front end is fldigi's, with its Hilbert filter applied as a complex filter (`h_i + j h_q`) to the complex input: for a real input it is fldigi's analytic signal, for IQ it keeps the positive frequencies (the other sideband and stations below the dial are rejected).
- As built, no setting rebuilds the processor (`dsp_settings` is empty): it only shifts and decimates; sideband, mode, carrier, AFC, RSID and squelch all go to the worker without interrupting the stream.
- AFC: fldigi subtracts the averaged error itself every symbol, an integrator that overshoots and rings (a signal 4 Hz off ended 8 Hz off); here the carrier moves by 1/32 of each measured error, same smoothing, no overshoot.

### 16.4 RSID
- fldigi's detector (both code tables, ESCAPE to the second one, error tolerance "medium" = 1), on the 11025 Hz stream, searching the whole passband (200..3800 Hz).
- On a code of a mode this build decodes (and `RSID` on): the mode and carrier switch to it, as fldigi does, with the marks below. A code of another mode (BPSK31, Olivia...) or an unknown code: only a mark, nothing switches. `EOT` is ignored. With `RSID` off no RSID is searched (it saves the FFTs on a Pi).

### 16.5 Squelch (no garbage in noise)
- fldigi prints whatever the Viterbi decoder makes of noise unless its manual squelch is set. Here the squelch is on by default, with hysteresis: it opens when the Viterbi metric (0..100, fldigi's scale) reaches the `Squelch` level and closes 15 below it. Default 50 (closes at 35), measured on the Radiogram recording (diversity): in noise the metric never passed 41, in the programme it never fell below 38 once open; over the 30 minutes one noise character passes and no programme character is lost (a single threshold of 40 lost 3 and passed 7). 0 = off. Pictures are not squelched (they start from a header that was received). AFC works only while the metric is above the closing level.

### 16.6 Text, pictures and marks
- The decoder's bytes are UTF-8 (invalid sequences as Latin-1), CR LF and CR to a line end, control characters dropped.
- Pictures: fldigi's receiver (`Pic:WxH;` grey, `Pic:WxHC;` colour, `p4`/`p2` speeds). A picture ends after its sample count, as in fldigi, and is kept with its time.
- Marks, as fldigi's "Before RSID" / "New RSID" (UTC, the mode, `@ <VFO Hz>+<carrier Hz>`, `-` for Lower):
  `==🔵*Before RSID: <<2026-11-18T18:51Z MFSK-32 @ 15770000+1496>>*==`, `==🔵*New RSID: <<2026-11-18T18:56Z MFSK-64 @ 15770000+1496>>*==` (the new carrier), `==🔵*RSID: BPSK31 (not decoded here) @ 15770000+1000*==`, `==🔵*RSID: unknown code 1234 @ ...*==`. Each is a paragraph of its own (Obsidian: blue highlight, italics). The time is the wall clock, or during file playback the file's start time plus the play position (as DSC).

### 16.7 Saving and recording
- The Digital type's recordings folder (`Dir:`) is the root: Markdown files there, pictures in its `pictures/` subfolder, named `pic_` + the recording template expanded at the picture's time (`$t` = `digital`, `_2`... if taken; since 0.2.7, see section 18), linked from the Markdown as `![Pic:199x145C](pictures/pic_20261118-190031_digital_15770000Hz.png)` in the paragraph after the `Sending Pic:199x145C;` line.
- Text is written verbatim except what Markdown would misread (a leading `#`, `>`, `-`/`*`/`+` list marker or `|`, and `<`, `*`, `` ` ``, `==`, `[`, `]` inside a line are escaped with `\`). Line ends are kept (Obsidian shows them).
- Tune only (scheduler) or the VFO without [Record]: text and pictures are decoded and shown, nothing is written. F2 Save writes the session so far (text, marks, pictures) to `YYYYMMDD-HHMMSS-<VFO>-<freq>Hz-Digital.md` in `Dir:` (with its pictures).
- [Record] with Native: a Markdown file named by the recording template (`$t` = `digital`, `.md`) grows as text arrives (flushed at least every second); each picture is written when it is complete. Baseband can be recorded at the same time.

### 16.8 Settings (`[vfo.Master.types.Digital]`)
- Schema: `mode` (bookmark), `sideband` (`Upper`, `Lower`, `Both`; bookmark), `carrier_hz` (bookmark), `afc` (on), `rsid` (on: switch on RSID), `squelch` (0..100).
- The worker reports the carrier found by AFC or RSID and a mode switched by RSID; they are written back into the settings (so a bookmark [Add] stores them).

### 16.9 Work Area view (`ui::digital_view`)
- Status line: mode, carrier, sideband, AFC, RSID, squelch, S/N, the metric bar, REC with the file.
- Waterfall of 0..4000 Hz (from the RSID detector's FFT, no extra cost) with the modem's tone band marked; a click sets the carrier.
- The received text, wrapped, newest at the bottom (follows; Up/PgUp hold, End follows); marks in the accent colour. The current or selected picture beside the text (or above it on a narrow view) in half blocks (truecolor, or the 256 colours).
- Keys: `1Help 2Save 3Mode 4Side 5AFC 6RSID 7Sql- 8Sql+ 9Menu`; focused: Up/Down/PgUp/PgDn/Home/End scroll, Left/Right older/newer picture, `c` clears the text. F9 menu: Text (save, clear, follow), Modem (mode..., sideband, AFC, RSID, squelch), Help (keys, about with the credits).

### 16.10 Scheduler and bookmarks
- A Digital job: `Record` with Native writes the Markdown for its window; `Tune only` switches Master to Digital for good (14.7 rules). A bookmark stores mode, sideband and carrier.

### 16.11 As built
- Code: `src/mfsk/` (`filters`, `viterbi`, `interleave`, `varicode`, `modes`, `rx`, `rsid`, `tx` for tests, `frontend`, `decoder`, `markdown`), `src/digital/service.rs` (worker thread, session lines, recording, save), `src/vfo/types/digital.rs` (type, `DigitalProcessor`, `DataItem::DigitalIq`), `src/digital_app.rs`, `src/ui/digital_view.rs`. New dependency `png` (pure Rust).
- Tests: loopback of every mode (text), the other sideband rejected, AFC, the noise metric, colour pictures in the four picture modes, RSID codes of both tables, the sidebands and the PLL, RSID switching, notes for other modes, squelch on noise, the Markdown, the service and its worker. `cargo test --release --test digital_radiogram -- --ignored` decodes the whole Radiogram 475 recording (43 s on the dev PC for 30 min): the three RSIDs, key lines of the text, the 11 pictures against fldigi's (no brightness bias, median difference at most 16 where noise streaks differ; ours have fewer).
- `examples/mfsk_file.rs` prints a recording's text with the metric per line (for squelch work): `cargo run --release --example mfsk_file -- <baseband.wav> Both`.
- The view's waterfall comes from the RSID detector's FFT (21 per second), so it needs RSID on to move.

### 16.12 Steps
- [x] 0.2.5-1: Port: filters, sliding FFT, Viterbi + encoder, interleaver, varicode, modes, the MFSK receiver with pictures, the RSID detector; test transmitter; loopback tests for every mode, a picture, RSID codes of both tables.
- [x] 0.2.5-2: Front end: the Digital type and processor, sidebands (Upper, Lower, Both with the PLL), resampling, the worker; IQ tests (each sideband, a congested sideband).
- [x] 0.2.5-3: Squelch, text model, Markdown, marks, pictures, saving and recording; the Radiogram recording as an ignored integration test (text compared with fldigi's, 11 pictures).
- [x] 0.2.5-4: The view, keys, menu, mouse, help; app glue, scheduler and bookmarks.
- [x] 0.2.5-5: Licence (`COPYING`, `GPL-3.0-or-later`), README (0.2.5, credits) / HANDOVER, version 0.2.5. Packages not built yet (on request).

## 17. Version 0.2.6: [Max] playback of a baseband file (DONE, CONFIRMED 2026-12-07)
User request: decode a recorded baseband as soon as possible (weather fax, DSC, Digital), not in real time.

### 17.1 Behaviour
- The File source's transport row is `[Start] [Max] [Rewind]`. [Max] starts a stopped playback at Max, or switches a running one to Max; while at Max the button reads `[1×]` and returns to real time (the real-time clock restarts at the current position). Stop and the end of the file end Max: the next Start plays in real time. It is not saved in the profile.
- At Max the file is read without pacing, in 100 ms blocks (20 of SDR++'s 5 ms blocks).
- The position line shows the speed reached, `▶▶45×` (play position over wall time, measured over 2 s windows; `▶▶` until the first window closes).
- Nothing is sent to the audio output at Max (it would only fill its buffer); a native audio recording still gets every sample.
- Spectrum, waterfall and the VFO view: the analyzers are fed only once the UI has taken their last frame, so they show every so many frames at the UI's pace instead of scrolling faster, and skipped frames cost no FFTs.
- Decoded data is dated by the file position it was published at (`Engine::take_data_at`: batches with their position); the UI sets the play position to each batch's before handing it on, so DSC call times and Digital marks and picture names are as in real time even though the file moves seconds ahead between two UI frames.

### 17.2 Back pressure
- The UI loop carries decoded data from the engine to the decoders (FAX decodes on the UI thread, Digital on its worker), so a decoder slower than the reader would let a queue grow. At Max the reader waits (5 ms steps) while 256 data batches (25.6 s of file) are not taken, or while the Digital worker has more than 100 blocks (10 s) to decode (`Engine::set_file_hold`, `DigitalService::backlog`: blocks sent and not fully answered). In real time nothing waits.
- At the end of the file after Max, the stop (which ends the recording) waits until the Digital worker has answered every block, and takes its last results first, so the Markdown gets the tail.

### 17.3 As built
- Code: `engine` (`Shared::{file_fast, file_hold}`, data with positions, `must_wait`, `batches`, `FAST_BLOCKS`, `MAX_PENDING_DATA`), `source::model` (`FileButton::Max`, `FileView::{fast, speed}`, `SpeedMeter`), `app` (`press_file_button`, Stop clears Max), `ui::run` (hands `fast`/`hold` to the engine, measures the speed, dated batches, the end-of-file wait), `ui::render` (button, speed), `digital::service` (`backlog`).
- Tried in tmux: Radiogram 475 (15.6 kHz minimized baseband, Digital Both, [Record] Native): 30 min in about 40 s (the Digital worker is the limit, as the standalone decode's 43 s); all three RSIDs with the file's times, the 11 pictures, every line of the hand-cleaned reference text verbatim, the recording complete to the end. A 250 kHz Longwave baseband with Voice: 8 to 9× (the DSP thread is the limit); [1×] went back to real time at once.
- Not tested: FAX at Max (it decodes on the UI thread: the back pressure bounds the queue, but the UI may be slow to answer keys meanwhile), a Pi 3.

## 18. Version 0.2.7: Digital picture names (DONE, CONFIRMED 2026-12-07)
User request: two Digital recordings at the same time could write over each other's pictures, as both used fldigi's time-only names (`pic_2026-11-18_190031z.png`).

- A picture is named `pic_` + the VFO's recording template expanded at the time the picture was complete (the same fields as the Markdown file: `$t` = `digital`, `$f` the VFO frequency, `$n`, `$r`...), e.g. `pic_20261122-225707_digital_3955kHz.png`, still in the `pictures/` subfolder and still `_2`... if taken. [Save] (F2) names the pictures it writes the same way.
- Code: `digital::service::RecNaming::{name, picture_stem}`; `write_picture` and `DigitalService::save` take the naming; `AppState::digital_naming` (`digital_app.rs`) builds it for both [Record] and [Save]; fldigi's `mfsk::markdown::picture_stem` is gone.

## 19. Version 0.3.0: Work Area pages and simpler side modules (DONE, REVIEWED)
User request (2026-11-24): the Work Area should serve any side module, not only the active VFO. Bookmarks and Schedule get a manager page there and their side panels shrink to choosing and activating; a new Report module (section 20) gets its statistics and log page there. The mockups were reviewed on 2026-11-24 (decisions in 19.7 and 20.7); the version becomes 0.3.0 (agreed).

### 19.1 Decisions
- The VFO owns the Work Area by default. A module takes it only when the user opens its page; focus moving to a module never switches the Work Area (decided: no switch on focus).
- `Esc` in a focused module page gives the Work Area back to the active VFO (decided). An `Esc` that has something to cancel first (an edit, a search, a menu, a form) only cancels that, as today; only an `Esc` with nothing left to cancel hands the Work Area back.
- Source has no page (simple enough). Radio has no button: its page is the VFO view, which `Esc` brings back.
- Side modules lose their add, edit and management controls; those move to the module's page (decided).

### 19.2 Opening a page
- Each module with a page shows a button on its first row: Bookmarks `[Manager]`, Schedule `[Manager]`, Report `[Report]`. ENTER or a click opens the page in the Work Area and moves focus to it; when the page is already open, it only moves focus there.
- Accelerator `o` ("open"): with a module focused, opens its page (6.1: the button is the visible control). Since 0.6.11-b also on a VFO block: the active VFO's view in the Work Area (its tab, `[Master: Voice]`, is the visible control), focused when the view takes keys (`AppState::open_vfo_view`).
- Opening a page also shows it: in Tabs the second tab switches to it; in Split it takes the half where the VFO view was. The Spectrum tab or half is unchanged.
- The Work Area joins the Tab cycle after the last module, as the DSC view does now (14.6). The page's frame title names the owner, so it is always clear what is shown.
- The Work Area follows the focus (0.5.11-b, user request 2026-12-09): a VFO block taking the focus (a click, `v`, Tab) shows that VFO's view in place of a page; the page stays open, and focusing its module again (Bookmarks, Schedule, Report, Stations) shows it again. A page is closed only with Esc; a closed page does not come back. A module without a page (Source, Bandplan, Global) or whose page is closed leaves the Work Area as it is. The tab (Tabs layout) is not changed and the focus stays where it went (`AppState::follow_focus`, after every key and click).
- A click anywhere in the Work Area's view slot, also on a blank part of a page or its frame, focuses the Work Area when it takes keys (`HitTarget::WorkAreaBody`, under the view's own targets), so Esc and the page's keys reach it. Before 0.5.11-b a click on a page's blank part did nothing, and with a VFO block focused Esc could not leave the page.
- The owner is not persisted: a start always shows the VFO view.
- F-keys (reserved for Work Area views, 14.6) act on the page while it is shown, and every page has a cli youckable function-key bar like the VFO views.

### 19.3 Layout mockups
Tabs layout, Bookmarks page open (terminal 160 columns; the tab row hint gains `Esc: back to Master`):
```
┌Global Controls - ShellSDR v0.3.0──────────────────────────────────────────────────────────────────────────────────────────────────────────────────────┐
│[Stop] Vol[####----] [ ] Mute [Spectrum:ON] [Waterfall:ON] [Tabs]                                                                                   │
│Center: 0 004 207 500 Hz [Center] Theme:[Candy] Panel:[◂ 32 ▸] [?] Help                                                                              │
└────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────┘
┌[-] Source────────────────────┐ [Spectrum] [Bookmarks]                                          w: switch, l: Split, Esc: back to Master
│...                           │┌Bookmarks: manager─────────────────────────────────────────────────────────────────────────────────────────────────────┐
┌[-] Radio─────────────────────┐│ (page, 19.4)                                                                                                         │
│...                           ││                                                                                                                      │
┌[-] Bookmarks─────────────────┐│                                                                                                                      │
│[Manager]                     ││                                                                                                                      │
│...                           ││                                                                                                                      │
```
Split layout, Schedule page open: the page takes the VFO view's half, the spectrum and waterfall stay on the right:
```
┌[-] Schedule──────────────────┐┌Schedule: manager──────────────────────────────┐┌Bookmarks  UTC 18:04───────────────────────────┐
│[Manager]                     ││ (page, 19.5)                                  ││                                               │
│...                           ││                                               │┌Spectrum───────────────────────────────────────┐
```

### 19.4 Bookmarks: panel and Manager page
Panel (32 columns): choosing a list, finding, tuning, and `[Quick Add]` (decided): the active VFO into the list shown, named "New Bookmark" (as 9) without opening the editor. Gone from the panel: `[New] [Rename] [Del] [Hide]`, `[Add] [Edit] [Remove] [Tune]`, `Strip rows:`, `Sort:`.
```
┌[-] Bookmarks [x]─────────────┐
│[x] On [Manager] [Quick Add]  │
│List: Laivyba                 │
│Find(/):                      │
│› 2187.5 DSC 1                │
│  4207.5 DSC 2                │
│  6312   DSC 3                │
│  8414.5 DSC 4                │
│ 12577   DSC 5                │
│ 16804.5 DSC 6                │
│DSC  all day                  │
└──────────────────────────────┘
```
- Keys stay as in section 9: Left/Right switch the list, Up/Down move, ENTER tunes, `/` finds. `Delete` moves to the page.
- Bookmarks on and off (0.4.46, section 53): the `[x]` in the frame's title (a click) and `[x] On` on the first row (ENTER or a click).

Page (Tabs, full width):
```
 [Spectrum] [Bookmarks]                                                                      w: switch, l: Split, Esc: back to Master
┌Bookmarks: manager────────────────────────────────────────────────────────────────────────────────────────────────────────────────────┐
│ Lists              Strip │ Laivyba: 6 of 6       Sort: [Frequency]   Find(/):                                                       │
│ › Laivyba        6   ◉   │      kHz  Name                  Type     Settings              UTC        Days            Jobs          │
│   General       12   ◉   │ ›  2187.5 DSC 1                 DSC                            all day    every day       1             │
│   Radiogram      4   ○   │    4207.5 DSC 2                 DSC                            all day    every day       1             │
│   Weather fax    3   ◉   │    6312   DSC 3                 DSC                            all day    every day                     │
│                          │    8414.5 DSC 4                 DSC                            all day    every day       1             │
│ [New] [Rename]           │   12577   DSC 5                 DSC                            all day    every day       1             │
│ [Delete] [Hide]          │   16804.5 DSC 6                 DSC                            all day    every day                     │
│ Strip rows: [◂ 3 ▸]      │                                                                                                         │
│                          ├─────────────────────────────────────────────────────────────────────────────────────────────────────────│
│                          │ DSC 2  4 207 500 Hz  DSC  all day, every day                                                            │
│                          │ Geo: -                                                                                                  │
│                          │ Notes: -                                                                                                │
│                          │ Jobs: 1600 T DSC 2                                                                                      │
└──────────────────────────┴─────────────────────────────────────────────────────────────────────────────────────────────────────────┘
 1Help 2Add 3Edit 4Copy 5Move 6Tune 7Find 8Delete 9Menu
```
- Left column: the lists (bookmark count, `◉` shown on the strip, `○` hidden) and the list controls; Right: the selected list as a table, then the selected bookmark in full (geo info, notes, the jobs that use it).
- F2 Add captures the active VFO into the selected list (as 9), F3 edits, F4 copies into another list, F5 moves, F6 tunes, F8 deletes (asks first). The editor form (9, 13.7) is drawn inside the page in place of the details below the table; no editing popups (decided). Confirmations (delete) stay small prompts.
- Narrow page (Split, about 60 columns): the table keeps kHz, Name and Type; the lists column becomes a `List:` row on top.

### 19.5 Schedule: panel and Manager page
Panel: the summary, the master switch and the job list. Gone from the panel: `Auto start/stop:`, `Local time:`, `[Add] [Edit] [Remove] [Off]/[On]`. ENTER on a job opens the page with that job selected.
```
┌[-] Schedule──────────────────┐
│[Manager]                     │
│REC Hamburg DDH3 until 18:20  │
│Scheduler: [On]               │
│ x 1330-1400 NB m Radiogram   │
│ x 1400      T    DSC 4       │
│›● 1800-1820 NB   Hamburg DDH3│
│ x 1820      T    DSC 1       │
│ x 2200-2300 NB   Pop Shop    │
│ x 2300      T    DSC 1       │
└──────────────────────────────┘
```
Page:
```
┌Schedule: manager─────────────────────────────────────────────────────────────────────────────────────────────────────────────────────┐
│ Scheduler: [On]   Auto start/stop: [x]   Local time: [ ]                                                   UTC 18:04   Local 20:04   │
│     Start End   Days       Repeat  Action  Bookmark              kHz      Type     State                                             │
│   x 1330  1400  Su         Weekly  NB m    Shortwave Radiogram   15770    Digital  Next Su 13:30                                     │
│   x 1400        every day  Weekly  T       DSC 4                 8414.5   DSC      Next 14:00 tomorrow                               │
│ › ● 1800  1820  every day  Weekly  NB      Hamburg DDH3          3855     FAX      REC until 18:20                                   │
│   x 1820        every day  Weekly  T       DSC 1                 2187.5   DSC      Next 18:20                                        │
│   x 2200  2300  Su         Weekly  NB      Pop Shop Radio        3955     Digital  Next Su 22:00                                     │
│   x 2300        every day  Weekly  T       DSC 1                 2187.5   DSC      Next 23:00                                        │
├──────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────│
│ Today (UTC)  00    02    04    06    08    10    12    14    16    18    20    22    24                                              │
│              ·····························································│···█···············│··················                   │
│ Hamburg DDH3: 3 855 000 Hz FAX, Record Native + Baseband, every day 1800-1820                                                        │
│ Last runs: today 18:00 running (1 picture so far); yesterday 18:00-18:20 OK, 1 picture, 41 MB  (more in Report)                      │
└──────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────┘
 1Help 2Add 3Edit 4Copy 5On/Off 7Find 8Delete 9Menu
```
- The table is the job list of 9b with every column spelled out; the editor form (with the bookmark picker as a list in the page) is drawn in the lower part of the page, no popups.
- New on the page, built with the Report (decided, 20.4): a day timeline (Record windows as blocks, Tune jobs as ticks, now as `│`) and the selected job's last runs.

### 19.6 Code shape
- `ui::work_area`: `WorkOwner { Vfo, Bookmarks, Schedule, Report }` in `AppState` (not persisted); the layout keeps its Tabs/Split rules and asks the owner's page to render in the VFO slot.
- A small `Page` trait (render into a rect with hit areas, key, mouse, F-key bar, `wants_escape`) implemented by the three module pages; the VFO type views stay as they are and are wrapped as the `Vfo` page.
- The bookmark and job editors move from popups into page panes; their form models (`bookmarks::editor`, the schedule editor) are kept.

### 19.7 Review decisions (2026-11-24)
- The Schedule panel keeps the master switch `Scheduler: [On]`.
- The Bookmarks panel gets `[Quick Add]`.
- Editors are drawn inside the page; no editing popups.
- The Schedule timeline and last runs come with the Report (same version, built after it).

### 19.8 Schedule lists (amendment, 2026-11-24)
User request: like bookmarks, schedules come in lists, and only the active list runs, so different kinds of schedules can be planned and switched (a day of faxes only, then back to DSC tracking).

- Jobs belong to named lists; exactly one list is active and only its jobs are run by the scheduler (the master switch still stops everything). Job ids stay unique across lists.
- File: `<profile>.schedule.v3.json` with `min_version` 0.3.0 (`active`: the active list's name, `lists`: `[{name, jobs}]`). When it does not exist, the 0.2.x `<profile>.schedule.v2.json` (itself migrated from the 0.1.x file when need be) is read once: its switches carry over and its jobs become the list "Default", which is active. The v2 file is never written again, so a 0.2.x build keeps its own schedule. A v3 file from a newer build is read-only (13.9).
- Panel: a `List: <name>` row under `Scheduler:`, `●` when it is the active list, `(not active)` otherwise; Left/Right switch the list shown, ENTER or a click opens a list picker. The jobs shown are that list's; the summary line is always about the active list.
- Page: a lists column (`●` the active list, the job count) with `[New] [Rename]` and `[Delete] [Activate]`, beside the table from 120 columns, above it otherwise. The page field order is the switches row, the lists, the list buttons, the table. F6 Move moves the selected job to another list (a picker; it gets a fresh id and stays selected there).
- Activate makes the list shown the active one. When a job of the old list is recording, a confirmation names it; activating ends that occurrence (the planner no longer finds the job). With the scheduler on, the new list's current job is restored at once, as when the scheduler is switched on (9b). The active list cannot be deleted; deleting another asks first.
- A job of a list that is not active shows `List not active (active: <name>)` as its state (or `Off`), never a recording or overlap mark.

## 20. Version 0.3.0: Report module, statistics and the event log (DONE, REVIEWED)
User request (2026-11-24): a Report module with simple stats on the panel and daily, monthly and lifetime stats plus a log in its page, for mostly unattended operation.

### 20.1 Panel
```
┌[-] Report────────────────────┐
│[Report]                      │
│Up 3d 04:12  Source 2d 22:40  │
│Master: DSC 4207.5 for 1:12:33│
│Today                         │
│ DSC     412 msgs (2 distress)│
│ FAX       6 pictures         │
│ Digital  14 kB, 3 pictures   │
│ Rec       4 files, 1.2 GB    │
│Disk 112 GB free (~19 days)   │
│! 17:58 RSPduo lost (1 min)   │
└──────────────────────────────┘
```
- `Up`: since ShellSDR started; `Source`: the source's running time in this run.
- `Master: DSC 4207.5 for 1:12:33`: the active VFO, its type and frequency, and how long it has had that type and frequency.
- Today: only the types that did work today, plus recordings.
- Disk: free space in the recordings folders' file system and how long it lasts at today's recording rate.
- The last line: the newest warning or error of the log (20.4), `dim` once older than an hour; nothing when there is none.

### 20.2 Page
Tabs `[Today] [Month] [Lifetime] [Log]` on the page's first row (Left/Right, a click, or F3 to cycle); `◂ ▸` (or `,`/`.`) step to the previous or next day or month.

Today:
```
┌Report──────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────┐
│ [Today] [Month] [Lifetime] [Log]                                               ◂ Mon 2026-11-24 (local) ▸                          │
│ Running   ShellSDR 23:59   Source 21:12 (88%)   Recording 3:40   Starts 1   Unclean exits 0   Source failures 1                    │
│                                                                                                                                    │
│ Work done                        Live      File                                                                                    │
│   DSC messages                    412         0   distress 2, urgency 5, safety 380, routine 25; garbled 31                        │
│   FAX pictures                      6         2   12 400 lines; saved 1                                                            │
│   Digital text                  14 kB         0   3 pictures; RSID 4 (2 switches)                                                  │
│   Recordings                  4 files    1.2 GB   native 2 (0.1 GB), baseband 2 (1.1 GB)                                           │
│   Schedule                   9 jobs run           1 skipped (source stopped by user), 0 missed, 0 failed                           │
│                                                                                                                                    │
│ By station                   Tuned     Output                                                                                      │
│   DSC 2         4207.5 kHz   12:04     380 msgs                                                                                    │
│   Hamburg DDH3  3855 kHz      0:20     1 picture, 41 MB                                                                            │
│   (manual)      3955 kHz      1:10     2 kB, 1 picture                                                                             │
│                                                                                                                                    │
│ Activity by hour   00  02  04  06  08  10  12  14  16  18  20  22                                                                  │
│   DSC              ▁▁▁▂▂▃▅▆▇█▇▆▅▅▆▇▇▆▅▃▂▂▁▁                                                                                         │
│                                                                                                                                    │
│ Health    DSP 19% (max 43%)   Drops 0   CPU 58°C (max 71°C)   Throttled no   Memory 412 MB                                         │
└────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────┘
 1Help 2Save 3Tab 4Prev 5Next 7Find 9Menu
```
Month: one row per day with the same counters, totals at the bottom:
```
│ [Today] [Month] [Lifetime] [Log]                                               ◂ 2026-11 ▸                                         │
│   Day     Up      Source   DSC    FAX   Digital      Rec           Jobs   Warnings                                                 │
│   11-01   24:00   23:58    1204   12    -            8 / 2.4 GB    18     0                                                        │
│   11-02   24:00   22:10     980   11    31 kB / 5    9 / 3.1 GB    19     2                                                        │
│   ...                                                                                                                              │
│   Total   23d     21d      ...                                                                                                     │
```
Lifetime: the same with one row per month, then totals since the first start (date shown).

Log:
```
│ [Today] [Month] [Lifetime] [Log]          Show: [All]   Local time: [x]   Find(/):             ◂ Mon 2026-11-24 ▸                  │
│ 18:20:01        SCHED    Ended Hamburg DDH3: 20 min, 1 picture, 41 MB                                                              │
│ 18:04:12  !     DSC      DISTRESS from 314001102 SITHONIA II at 4207.5 kHz                                                         │
│ 18:00:00        SCHED    Started Hamburg DDH3 (Record Native + Baseband, FAX)                                                      │
│ 17:59:11        SOURCE   RSPduo running again                                                                                      │
│ 17:58:30  !!    SOURCE   RSPduo lost (read error), retry in 10 s                                                                   │
│ 17:40:02        USER     Tuned bookmark DSC 2 (Laivyba)                                                                            │
│ 17:12:55        FAX      Picture done: 1810 lines, slant +7.19 ppm, Hamburg DDH3                                                   │
│ 16:30:00        DIGITAL  RSID: MFSK-32 -> MFSK-64 at 15770 kHz +1500                                                               │
```
- `Show:` All / Warnings / Errors / one category; `/` finds; Enter on an entry with a file (a recording, a picture, a saved message) shows its path.

### 20.3 What is counted
- Time: ShellSDR running, source running, recording (per output), each VFO type active, each station tuned (bookmark name, or `(manual)` + frequency).
- DSC: messages by category and format, garbled; FAX: pictures (complete or cut), lines, saved; Digital: text bytes, pictures, RSID detections and switches; Voice: nothing but time and recordings.
- Recordings: files and bytes per output kind; Schedule: runs, skips (with the reason), misses, failures.
- Live and File: decoding from a baseband file (including [Max], 17) is counted apart, so a fast replay does not inflate the day.
- Health samples once a minute: DSP load, drops/overflows, CPU temperature and the Pi's throttling flags (`/sys/class/thermal`, `get_throttled` when present), memory, free disk.

### 20.4 Event log
- One line per event: time (UTC or local, 20.5), level (info, `!` warning, `!!` error), category (`APP`, `SOURCE`, `USER`, `SCHED`, `REC`, `DSC`, `HFDL`, `NAVTEX`, `FAX`, `DIGITAL`, `HEALTH`), text.
- Events:
  - APP: started (version, profile), quit, unclean exit found at start, config or bookmarks read-only.
  - SOURCE: start, stop, failure, retry, back; file played (name, speed reached at [Max]).
  - USER: bookmark tuned (panel, strip or page), VFO type changed, manual recording started/stopped. Plain frequency tuning is not logged (too many events); the station time in 20.3 covers it.
  - SCHED: job started, ended (with its output), waiting, skipped (reason), missed, failed, Once job done, scheduler switched on/off.
  - REC: file opened, closed (length, size), write error.
  - DSC: distress and urgency messages (each), the rest only counted.
  - FAX: picture started, done or cut (lines, slant), saved. DIGITAL: RSID found or switched, picture done.
  - HEALTH: thresholds crossed (disk below 2 GB or 1 day, CPU over 80°C, throttling, DSP over 90% for a minute, drops), and back to normal.
- Kept in memory for the page (today) and appended to a daily text file.

### 20.5 Storage
- Per instance (two RSPduo instances each have their own), in the report folder: `<profile>_report.v1.json` (counters per day and per month; written every minute and at quit, atomically), `<profile>_log_YYYY-MM-DD.log` (plain text, one event per line) and `<profile>_report_YYYY-MM-DD.md` (the midnight report, 20.6).
- Only the folder is configured; the file names are fixed and prefixed by the profile (decided 2026-11-24): `<profile>` is the `--config` name (`default` without it, so `default_report.v1.json`), or the file stem of `--config-path`. Several profiles can share one folder (e.g. on a NAS) without clashing; Move (below) moves only this profile's files.
- Report folder (decided): a `Dir:` setting on the Report page (Menu, Settings), default `~/.local/state/ShellSDR/`, so reports and logs can live on a NAS instead of the Pi's SD card. Changing it asks: `Move the existing reports and logs to the new folder?` with `[Move] [Start fresh] [Cancel]`. Move copies every report and log file of this profile, checks it and then deletes the old ones; Start fresh leaves the old folder alone and starts empty counters (lifetime included) in the new one. An unreachable folder (NAS down) keeps counting in memory, logs a warning, retries every minute and writes the backlog when it comes back.
- Retention (decided: configurable, on the same Settings): daily counters 400 days, logs 90 days, monthly counters forever, by default; 0 keeps forever.
- Local time (decided: selectable like the Schedule's, default on): one `Local time: [x]` checkbox, on the Log tab row and in the Settings, persisted per profile. It sets both the day boundary (which day an event or a count belongs to) and the times shown in the log, the Today and Month pages and the midnight report. Local follows the system's UTC offset (as the DSC day files, 14.5 and the Schedule, 9b); a DST change moves the shown times, not the events.
- The log file lines carry the time in the chosen zone with its offset (`2026-11-24T20:04:12+02:00`, or `...Z` in UTC), so a file stays unambiguous across a switch or a DST change; the page reads either form. `SHELLSDR_TIME` for the hook (20.6) uses the same form.
- An unclean exit is found by a `running` flag in the report file that a clean quit clears.

### 20.6 Unattended operation (decided 2026-11-24: all in 0.3.0)
- Midnight report: at the day boundary (20.5), the finished day's Today page as Markdown, `<profile>_report_YYYY-MM-DD.md` in the report folder, with links to the day's pictures and recordings.
- Event hook: a user command run on chosen events, the event given as arguments and environment variables (`SHELLSDR_LEVEL`, `SHELLSDR_CATEGORY`, `SHELLSDR_TEXT`, `SHELLSDR_TIME`, `SHELLSDR_FILE`). Chosen per category and level on the Settings (default: distress and urgency, errors, disk low, job failed, watchdog). Run detached with a 10 s timeout, at most one per event and a rate limit (default 10 a minute; the rest summarised); a failing hook is logged, never retried. Example for Simplepush: `curl -s --data-urlencode "key=XXXXXX" --data-urlencode "title=ShellSDR $SHELLSDR_CATEGORY" --data-urlencode "msg=$SHELLSDR_TEXT" https://api.simplepush.io/send`.
- Watchdog: no samples for 10 s while the source runs counts as a source failure: logged, the source restarted (the retry rules of 9b), and a hook event.
- Nothing decoded: a warning when a job of a decoding type (DSC, FAX, Digital) ends without output (`Hamburg DDH3: no picture in 20 min`); also for a manual station tuned for an hour with nothing decoded.
- Noise floor: the median spectrum level in the VFO's channel while a station is tuned, per station per day; the Month tab shows it per station as a trend (sparkline), and a drop or rise of 6 dB against the 7-day median is a warning.
- Clock check: at start and every hour, the system clock's sync state (`adjtimex` status; `timedatectl` is not needed); unsynchronised is a warning (schedules and DSC times depend on it), synchronised again is logged.
- Today's pictures: a gallery row on the Today tab (fax and Digital pictures as thumbnails, half blocks or Kitty), ENTER shows the file's path and opens the picture in the type's view when it is still in memory.

### 20.7 Review decisions (2026-11-24)
- All of 20.6 is in 0.3.0.
- Local time or UTC selectable for the day boundary and the log times (one checkbox, as in the Schedule), default Local; retention configurable (20.5).
- Report folder settable, with move or start fresh (20.5).

### 20.8 Steps for sections 19 and 20 (strict TDD, each reviewed before the next)
- [x] 0.3-1: Work Area owner: `WorkOwner` in `AppState`, the owner's page in the VFO slot (Tabs and Split), the tab row and titles, `[Manager]`/`[Report]` buttons, `o`, `Esc` back to the VFO, the Tab cycle, F-keys to the page; version `0.3.0`. DONE. As built: `ui::page` (`WorkOwner`, `render_page`, a placeholder body until 0.3-2/0.3-3), `page_app.rs` (`open_page`, `close_page`, `page_key`, `page_fkey`, `set_work_slot_visible`: the VFO view counts as hidden under a page, so its spectra and Kitty pictures stop); `[Manager]` is the first row of Bookmarks and Schedule (`BookmarkField::Manager`, `SchedField::Manager`, ENTER or a click); `Esc` returns the focus to the page's module; `[Report]` comes with the module (0.3-5).
- [x] 0.3-2: Bookmarks Manager page: lists pane, table, details, F-key bar, in-page editor; the panel without the management rows, `[Quick Add]`. DONE. As built: `ui::bookmark_page` (wide: the lists column; under 90 columns: up to 4 list rows, the buttons and the strip stepper above the table, whose columns drop from the right down to kHz, Name, Type); `BookmarkManager` gains the page's field cursor (`PageField`: lists, list buttons, strip rows, sort, find, table; Up/Down walk them, the table wraps to the lists), `PanelButton`, `transfer` (copy/move, renamed `Name (1)`... on a clash; a move follows the bookmark), `Request::{QuickAdd, Copy, Move}`; the editor is drawn under the table (the table keeps at least two rows), the list picker for Copy/Move and the name prompts stay small popups; Quick Add shows no notice (the new row is selected); F1 is the help; no F9 menu (nothing left for it). The panel's Delete key is gone (F8 / Delete on the page).
- [x] 0.3-3: Schedule Manager page: table, settings row, in-page editor and bookmark picker; the panel without the management rows. DONE. As built: `ui::schedule_page` (the switches row with the UTC and local clocks; the table with Start, End, Days, Repeat, Do (the action letters with `m` and `!`), Bookmark, kHz, Type, State; under 100 columns Start, End, Do, Bookmark, State; three details lines: tuning, action, days and window; bookmark and repeat; state); `ScheduleModule` keeps `[Manager]`, the master switch and the jobs on the panel (`SchedField`), the page has `PageField` (switches row, table) and `SchedSetting`; ENTER on a panel job opens the page on it; F-keys 1 Help, 2 Add, 3 Edit, 4 Copy (the editor on a copy, Apply adds a new job), 5 On/Off, 8 Delete (no Find: job lists are short); the panel keeps one line, the selected job's state, under the jobs; any popup (the bookmark picker, a confirmation) opens centred on the page while a page is shown. Then schedule lists (19.8): `ScheduleModule` holds the lists (the active list's jobs live in `scheduler.jobs`, so the planner is unchanged), `view`/`active`, `activate_view`, `move_job`, the list requests and prompts; `store::{ScheduleDoc (v3), ScheduleDocV2, load, load_v2, v2_schedule_path}`.
- [x] 0.3-4: Report core: counters (20.3) per day and month, the event log (20.4), storage in the report folder with the profile prefix (20.5), Local time, retention, unclean exit; events from the app, the scheduler, the source, the recorder and the decoders. DONE. As built: `report::model` (named counters per `Period` (day `YYYY-MM-DD`, month `YYYY-MM`) with per-station counters and hourly rows for DSC messages, fax pictures and Digital bytes; `Clock` (local or UTC, stamps with the offset), `Event` lines `<stamp> <-|!|!!> <CATEGORY> <text>[ | <file>]` that read back), `report::store` (`<profile>_report.v1.json`, `<profile>_log_YYYY-MM-DD.log`, `<profile>_report_YYYY-MM-DD.md`; pruning, the profile's files), `report::Report` (counts time each tick, ignoring gaps over 2 min; saves every minute and at quit; today's log read back at start; `running` flag for an unclean exit; a folder that cannot be written keeps counts and lines in memory, logs the outage once and its end, and a folder unreadable at start is merged into, never overwritten, when it comes back), `report_app` (open/close, `report_event`, `report_count`, `report_output` (decoder output; `file.` + the key during a file playback, else also to the station), the tick: source, recording, VFO type, scheduler switch, active list changes, scheduled recordings ended or stopped early (skipped), DSC calls (distress and urgency logged), finished fax pictures, Digital text, pictures and RSIDs). `[report]` in the profile TOML: `dir` (default `~/.local/state/ShellSDR`), `local_time`, `keep_days` 400, `keep_log_days` 90, `keep_months` 0 (forever). Events from the run loop (source started, failed, stopped, a file played to its end), recordings closed (size, dropped frames), bookmarks tuned by the user, scheduler starts, fax pictures saved. Station = the bookmark with the VFO's frequency and type, else `(manual) <kHz> kHz`. Not yet: missed jobs, health and the watchdog (0.3-7).
- [x] 0.3-5: Report panel and page: Today, Month, Lifetime, Log (Show, Find, Local time). DONE, REVIEWED. As built: the Report module after Schedule (`Focus::Report`, folded title `Report [Up …]`): `[Report]`, `Up … Source …` (this run), `<VFO>: <type> <kHz> for h:mm:ss`, Today's work lines (only what did work, else `nothing decoded yet`), the newest warning or error (accent for an hour, then dim); `ui::report_page`: the tab row with the period and `◂ ▸` (clickable), Today (running times, starts, unclean exits, source failures; work done live and from files with the DSC severities, fax lines and saves, Digital pictures and RSIDs, recordings, schedule runs and skips; time per VFO type; stations by time with their output; activity by hour as bars), Month (a row per day and the total), Lifetime (a row per month and the total, since the first start), Log (newest first, `Show:` filter, `Local time:`; earlier days read from their files); keys F3 tab, F4/F5 or Left/Right older/newer, Up/Down/PgUp/PgDn scroll, F6 Show, F7 Local time / UTC (persisted). Durations `h:mm:ss`, `3d 04:12` from a day. Not yet: the Log's Find, the disk line (0.3-7), the Settings (0.3-6).
- [x] 0.3-6: Report settings: folder (Move / Start fresh / Cancel, NAS down), retention. DONE. As built: a fifth tab `[Settings]` on the Report page (rows Folder, Local time, Daily counters, Logs, Monthly counters; Up/Down, ENTER, Left/Right steps of 30 days, 10 days, 12 months, 0 = forever; below them the files' paths, the number of logs and whether the folder is writable). A new folder (a small prompt) asks `Cancel / Move / Start fresh`: Move saves everything, copies this profile's files, checks their sizes, then deletes the old ones (a failed or incomplete copy undoes the copies and changes nothing; a folder that already holds this profile's reports is refused with a hint to use Start fresh); Start fresh leaves the old folder alone and counts from zero in the new one, or carries on (merges into) this profile's report already there; a new folder that cannot be reached counts in memory until it can (0.3-4). Retention changes prune at once. `Report::{relocate, set_retention}`.
- [x] 0.3-7: Health and watchdog: DSP load, drops, CPU temperature, throttling, memory, disk with days left, clock sync, the source watchdog, nothing decoded, noise floor per station. DONE. As built: `report::health` (readers: `/sys/class/thermal/thermal_zone0/temp`, the Pi firmware's `get_throttled` (bits 0..3: now), `statvfs` of the active type's recordings folder, `adjtimex` (`TIME_ERROR` = not synchronised), `/proc/self/statm`; `HealthMonitor` logs each change once: disk under 2 GB or under a day at today's recording rate, CPU over 80°C (back under 75°C), throttling, DSP over 90% for a minute, IQ blocks dropped in a minute, the clock not synchronised (at the first sample, then hourly), and each return to normal). A health sample once a minute; the day and month keep the DSP, temperature and memory maxima (`Period::maxima`) and count drops; the panel shows `Disk <free> (~<days> days)`, Today a Health line. Watchdog: a SoapySDR source with no samples for 10 s (`Engine::samples`) is logged as an error and restarted (counted as a source failure and a watchdog restart); a file is not watched (it may pause at [Max]). Nothing decoded: a scheduled job of a decoding type (DSC, FAX, Digital) that ends without output, and a decoding station tuned for an hour without output (once per stay), are warnings. Noise floor: every 10 s, the median of the spectrum frame (the whole span, not only the channel: a busy channel's median is the signal) is added to the station's day (mean shown on Today by station, a bar per day on Month); a day 6 dB or more off the median of the station's last 7 days (each with 5 minutes of readings, at least 3 days) is a warning, once per station and day. Only while the spectrum is on screen (it has no frames otherwise).
- [x] 0.3-8: Event hook, midnight report, today's pictures. DONE. As built: `report::hook` (`sh -c <command> shellsdr-hook <level> <CATEGORY> <text>`, environment `SHELLSDR_LEVEL`, `SHELLSDR_CATEGORY`, `SHELLSDR_TEXT`, `SHELLSDR_TIME` (the log's stamp), `SHELLSDR_FILE`, `SHELLSDR_PROFILE`; detached, killed after 10 s; at most 10 a minute, the rest counted and logged; a failure (exit status and the last line of stderr) is logged as a warning and never sent through the hook); `[report]` gains `hook`, `hook_errors` (on), `hook_warnings` (off), `hook_dsc` (distress and urgency, on), `hook_health` (on); the Settings tab gains the command (a prompt), the four switches and `[Test the hook]`. `report::markdown`: at the day change the finished day is written as `<profile>_report_YYYY-MM-DD.md` (running times, work done live and from files, stations with output and noise floor, health, the pictures as Markdown images, recordings, warnings and errors); a day missed (ShellSDR not running at midnight) is written at the next start. Today's pictures: fax pictures recorded to a file (`FaxService::recorded_file`) and Digital pictures written (`DigitalService::take_new_files`) are logged with their file; the Today tab lists the day's pictures (time, type, path), as a list for now, not thumbnails.
- [x] 0.3-9: Schedule timeline and last runs. DONE. As built: under the job table, `Today (UTC|local)` with hour labels and one bar row (1, 2 or 4 cells an hour as the width allows): Record windows `█` (the selected job's in the accent colour), Tune job starts `╷`, free time `·`, now reversed; it shows the list shown, active or not (for planning). The details gain `Last runs: today 18:00 running; 11-23 18:00-18:20; 11-22 18:00-18:05 skipped nothing decoded` (newest first, up to 4), paired from the Report's log: `Started <job> (`, `Ended <job> (`, `<job> stopped before its end`, `<job>: nothing decoded`; today's events from memory, the 7 days before from their log files, read once a day (`report_app::{job_runs, sched_last_runs}`).
- [x] 0.3-10: Help, README, HANDOVER; packages on request. Done: README `What is new in 0.3.0`, HANDOVER (module map, resume point), the help's page sections; the arm64 package built.

## 21. Network remote and a graphical window (21.1, 21.2: DONE in 0.4.0; 21.3: replaced by 22; CONFIRMED 2026-12-07)
Evaluated 2026-11-23. Order: section 19 and 20 first (the pages are what both of these render), then 21.1, 21.2, 21.3.

### 21.1 Commands and state
- Every UI action becomes a `Command` value applied to the application state, and the state splits into the model (radio, VFOs, bookmarks, schedule, report) and what one screen shows (focus, scroll, popups). Needed by the remote, and it makes the GUI cleaner.
- As built (0.4.0): done at the engine seam, which is what the remote needs (the server runs the engine, the client keeps the whole application). `engine::Command` is plain data (serde) and covers every control the UI gives the engine (tuning, the VFO's type and settings, gains, AGC, antenna, analog bandwidth, decimation, seek, volume, the VFO view and FFT switches, the file's Max and hold); recording taps hold local writers and go through `EngineHandle::record`. The engine answers with `engine::Event`s (Spectrum, View, Data, Meter, Stats, Repaint, Failed, Notice) from `EngineHandle::poll`. The run loop drives a `Box<dyn EngineHandle>`, the local engine or a remote one, and `engine_app::EnginePush` turns state changes into commands. The split of the UI actions themselves into commands on a model is left for the egui window (21.3), where a second front end needs it.

### 21.2 Network remote
- A server ShellSDR runs the SDR, the DSP, the decoders and the recordings; a client ShellSDR shows it (like SDRconnect's compressed-audio mode).
- Streams: audio (compressed, bitrate chosen by the user), spectrum rows (dB quantized to 8 bits, delta coded and compressed; the client asks for the bin count and span, so a graphical client can ask for 2048 bins or more), decoder output as events (DSC messages, fax lines, Digital text and pictures), state changes; client to server: commands.
- Codec: Opus (decided 2026-11-24) instead of AAC: libopus is BSD and packaged on Debian and Raspberry Pi OS; the usual AAC encoder, FDK-AAC, is not GPL compatible.
- Recordings and file playback stay on the server; security: localhost by default, a token or an SSH tunnel for remote use.
- As built (0.4.0):
  - The server is headless: `shellsdr --serve [ADDR]` (default `127.0.0.1:7373`), `--token SECRET`, `--serve-file WAV` (repeatable: a baseband offered as an input with a fixed center, looped; for testing and for sharing a recording). One client at a time (another is refused as busy); `Ctrl+C` / SIGTERM stop the engine and release the device. A warning is printed when it listens beyond the machine without a token.
  - The client is the Source module's third kind, **Network**: Server (`host:port`), its status line (the server's host, version and codec, or the error), Token, Audio (Opus 16/24/32/48/64/96 kb/s or PCM), Device (the server's inputs), then the device's rows as for SoapySDR (rate, decimation, bandwidth, antenna, gains, AGC). The local and the server's device lists swap in and out of the same fields. Settings are saved per input under `net:<addr>|<args>`; a profile with the Network kind selected is saved with `min_version` 0.4.0.
  - Divergence from the plan: the decoders' products are made on the client. The server runs the source, the DSP and the VFO's processor (the DSC decoder, the FAX audio, the Digital channel IQ); the client receives the decoded data (`DataItem`) and runs the DSC service, the fax and Digital decoders, recordings, bookmarks, the schedule and the Report as with a local radio. So the client's schedule drives the remote receiver; a server that records on its own while no client is connected is a later step (it needs the application state on the server).
  - Recordings: the native (audio) recording is written from the received audio (Opus at the chosen rate, or PCM); a baseband recording is not offered over the network (the IQ stays on the server).
  - Wire: TCP frames `[u32 length][u8 kind][payload]`; control messages are JSON (`Hello`/`Welcome`/`Refused`, `ListInputs`/`Inputs`, `Probe`/`Caps`, `Start`/`Started`, `Cmd`, `Stats`, `Meter`, `Notice`, `Stop`/`Stopped`); spectrum rows are dB in a byte (0.5 dB steps, wider when a row spans more than 127 dB), delta coded along the frequency and deflated (flate2, already a dependency, instead of zstd), reduced to the 1024 bins the client asks for with the peak of each group kept; the VFO view and the decoded data are binary. Audio: 20 ms packets; the client holds 100 ms before playing (and again after running dry) and drops audio when more than 0.5 s waits. Volume is applied on the client.
  - Opus is the system libopus loaded at run time (`remote::opus`, like libfax): no build dependency; without it on either end the audio is 16-bit PCM.
  - Not done: TLS (use an SSH tunnel), several clients at once, reconnecting automatically after a lost connection (the client stops and reports it; the Report counts a source failure).

- Raspberry Pi hardware (checked 2026-11-24, Pi 3: BCM2837, Cortex-A53; Pi 4: BCM2711, Cortex-A72):
  - No audio encoder or general compression engine in hardware; Opus and zstd run on the CPU with NEON (a mono Opus stream costs a few percent of one core, to be measured).
  - The VideoCore H.264 encoder (`bcm2835-codec`, V4L2 `/dev/video11`) is usable from 64-bit on the Pi 4 under Bookworm, and should be on the Pi 3 (not verified; Trixie not verified; the Pi 5 has no H.264 encoder). Not used: the waterfall rows are bytes of dB values that delta + zstd shrink to a few kB/s, and a lossy video would smear exactly the weak signals the waterfall is for, add latency, and tie the remote to one board.
  - Neither SoC has the ARMv8 crypto extensions (no AES instructions), so TLS should prefer ChaCha20-Poly1305 (rustls does this when the client asks), or the remote should run over an SSH tunnel with the same cipher.
  - The FFTs already use NEON (`rustfft` on aarch64); the server's spectrum work is the same as today's.
  - The Pi 4's gigabit Ethernet and USB 3 make it a comfortable server; the Pi 3's 100 Mbit (shared with USB 2) is ample for these streams (well under 1 Mbit/s).

### 21.2.1 Steps (0.4.0)
- [x] 0.4-1 The engine's commands and events (`EngineHandle`, `Command` as data, `Event`, `engine_app::EnginePush`).
- [x] 0.4-2 The wire format and the codecs (`remote::wire`, `remote::opus`).
- [x] 0.4-3 The server and the remote engine (`remote::server`, `remote::client::RemoteEngine`), with a loopback test of a served file heard through Opus.
- [x] 0.4-4 The Network source (Source module, persistence, help, README), tried between two instances.

### 21.3 Graphical window (egui)
- Replaced by section 22: the egui window is a viewer of a sharing ShellSDR (22.6), painting the shared cell grid itself (no `egui_ratatui`: its 2.x needs ratatui 0.30 / egui 0.34, ShellSDR is on ratatui 0.29) with the spectrum, waterfall and pictures drawn at pixel resolution over their rectangles.

## 22. Version 0.4.1: a remote window into a running ShellSDR (DONE, CONFIRMED 2026-12-07)
Decided 2026-11-24. A ShellSDR running with its TUI (e.g. on the Pi in tmux) can be shared: another ShellSDR, in a terminal or as an egui window, shows its screen and works it like a remote desktop, and hears its audio. Everything keeps running on the sharing machine (source, DSP, decoders, recordings, schedule, Report, files); the viewer is only a window. The headless server and the Network source of 0.4.0 stay as built (21.2): they are for "this machine is the radio, the antenna is elsewhere".

### 22.1 Principles
- Everything is switched in the UI and saved in the profile; command-line switches only start a mode without a TUI: `--serve` (headless, 21.2, keeps its switches) and `--gui` (the egui viewer). No `--share` or `--attach` switch.
- One protocol for both viewers: a neutral cell grid (no ratatui types on the wire) plus overlays, tagged rectangles of the grid that a graphical viewer draws at pixel resolution; a terminal viewer ignores the overlays.
- Like a remote desktop: one focus, one cursor, one set of popups and pages; a key or click from either side acts on the same UI. Each side's screen is laid out for its own size.
- One viewer at a time (a second is refused as busy); the sharing side always stays usable.

### 22.2 Sharing (the sharing machine, Source module)
- New rows at the end of the Source module, for every kind (SoapySDR, File, Network): `Share: [Off]/[On]`, `Listen: 127.0.0.1:7373` (ENTER: prompt, `0.0.0.0` for every interface), `Token: (none)/••••••` (ENTER: prompt), and a status line (`waiting`, `viewer 192.168.1.20 (terminal, 120x40)`, or the error, e.g. the port in use). A `[Disconnect]` button while a viewer is connected.
- Saved in the profile (`[share]`: on, listen, token); a profile with Share on starts sharing at startup.
- On without a token on an address beyond the machine: a warning in the status line (as the headless server prints).
- `Mute while viewed: [ ]` (shown while a viewer is connected, saved in the profile): the sharing side's own audio output is muted while a viewer is connected; the viewer hears it either way (decided 2026-11-24).
- The Report logs viewers connecting, leaving and refused (category APP), and counts them.
- The status bar shows `Shared: viewer <ip>` while connected.
- A sharing ShellSDR does not serve its engine to a Network source (its own UI drives it); a Network source that connects to it is offered the window instead (22.3).

### 22.3 Viewing from the TUI (the Network source)
- The Network source's query learns what the server is: a headless engine server (21.2, as now) or a sharing ShellSDR. For a sharing ShellSDR the Network view shows its host and version, the Token, Audio, and `[Open window]` instead of the device rows.
- `[Open window]` turns the local screen into the remote's window: the local application keeps running underneath (its own engine stops being shown, the local radio is left as it is; Stop it first to free the device if needed), every key and mouse event goes to the sharing side, the remote screen is drawn at the local terminal's size.
- Leaving the window: `Ctrl+]` (like telnet; shown in a one-line hint at the top for the first seconds and in the help; 0.4.3: a permanent bar with `[Back]` and `F12`, see 24) or the sharing side's `[Disconnect]`, or the connection lost (then a notice). Back in the local UI, nothing changed.
- The window's audio is played by the viewer with its own volume (`Ctrl+Up/Down` in the window, as they cannot go to the sharing side's Global bar; 0 % is mute); the Network view's Audio row sets the Opus rate. The sharing side keeps playing its own audio.

### 22.4 The protocol (on the 21.2 framing)
- Handshake: `Hello` gains `want: "engine" | "window"`; `Welcome` gains `kind: "engine" | "window"`. Window session: the viewer sends `Window { cols, rows, overlays: bool, bins, codec, bitrate }`, and `Resize { cols, rows }` when its size changes.
- Screen: `Cells` frames: the cells that changed since the last frame (row, column run, then per cell the symbol, foreground, background and modifiers as RGB / indexed colours), deflated; a full frame on start and after a resize. At most 20 frames a second, only when something changed. Kitty picture placements are not sent: pictures go as overlays.
- Overlays (only when the viewer asked for them): `Overlays` frames list the rectangles of the frame: `Spectrum { rect, center_hz, span_hz, db_min, db_max }`, `Waterfall { rect, center_hz, span_hz, db_min, db_max, gradient }`, `VfoView { rect, ... }`, `Picture { rect, id, crop }`; the data come as the 21.2 spectrum rows (at the viewer's bin count, every FFT frame, so the waterfall scrolls at the FFT rate) and `Picture { id, png }` once per picture (again when it grows, at most every 2 s).
- Input: `Key { code, modifiers }` and `Mouse { kind, button, col, row, modifiers }` in cell coordinates, applied on the sharing side exactly as local input (`translate_key`, the viewer screen's own hit map).
- Audio: the active VFO's audio before the volume, Opus or PCM as in 21.2.

### 22.5 The sharing side inside
- The application state renders a second time per loop for the viewer, into an off-screen ratatui buffer of the viewer's size, with its own hit map (`render_with_hits` already takes a frame; the parts of the state that depend on the screen size (`screen_width`, scroll reconciliation, the Work Area regions, the FAX visible lines) are computed per screen, so the two sizes do not fight).
- The diff of that buffer against the previous one becomes the `Cells` frame; overlays are recorded by the widgets that draw the spectrum, waterfall, VFO view and pictures (like the hit map).
- The engine gets an audio tap beside its output (the local audio plays on), feeding the session's encoder.
- Input from the viewer goes into the same queue as local input; a popup or prompt opened by either side is on both screens.

### 22.6 The egui viewer (`shellsdr --gui`)
- A cargo feature `gui` (off by default; `tools/dev build` turns it on for both packages). The window loads X11 / Wayland and EGL / GL only when it opens (no link-time libraries), so the package runs without a desktop; `--gui` first checks for a display and those libraries and, if missing, says what to install and exits (the release build aborts on a panic, so nothing is left to fail deep inside winit). Decided 2026-11-24: arm64 too.
- `--gui` opens a window with a connect screen: server, token, audio rate, recent servers (saved in the profile's `[network]` like the Network source; `--config` selects the profile as usual). Then the shared screen fills the window.
- The cell grid painted by the viewer in a monospace font (cell size from the font and a zoom setting, `Ctrl+=`/`Ctrl+-`); the window size gives the cols and rows sent to the server.
- Overlays: the spectrum as a line, the waterfall as a texture scrolling at the FFT rate (rows at the window's pixel width, e.g. 2048 bins), the VFO view's spectra, pictures as textures; all exactly over their rectangles. A click or wheel inside the spectrum / waterfall is sent as the cell under it (the sharing side tunes as for a terminal click); a sub-cell precise click-to-tune is planned (59.8).
- Keys and mouse mapped to the same key and mouse events as a terminal; the audio as in 22.3.

### 22.7 Not in this version
- Several viewers, per-viewer focus (a state split, 21.1), viewing a headless server (it has no UI), encryption (SSH tunnel as in 21.2), Kitty pictures in a terminal viewer (half blocks are drawn).

### 22.8 Steps
- [x] 0.4.1-1 Per-screen rendering: the size-dependent state per screen, render into an off-screen buffer with its own hit map; the cell diff and its encoding (tests: a diff applies to give the same buffer). As built: `ui::screen` (`ScreenLocal` swapped into the state around a screen's `prepare`, render and input: width, the left panel's scroll and viewport, what is visible, the FAX and Digital views' rows, Kitty off remotely; `render_offscreen` into a `TestBackend` buffer with its own hit map; `handle_event` the one input path), `remote::cells` (`Grid`, `CellDiff` in runs ending after 4 unchanged cells, deflated; to and from ratatui buffers).
- [x] 0.4.1-2 Sharing in the Source module (rows, profile, status, Report), the window session server (handshake, cells, input, resize, audio tap). As built: `remote::share::ShareServer` (listener thread, one viewer, `Started { codec }` answers the `Window` request, cells only when the viewer took the last ones), `ui::share_loop::ShareLoop` (follows the Share rows, applies the viewer's input on its `ScreenLocal`, renders at most every 50 ms, a viewer cannot quit the program), `EngineHandle::set_audio_tee` (local and remote engines), `AppState::remote_shows` (the engine runs the spectrum and the VFO view for either screen), `[share]` in the profile, `Shared: viewer <ip>` in the status bar, APP events in the Report.
- [x] 0.4.1-3 The Network source's `[Open window]`: the terminal viewer, `Ctrl+]`, audio; tried between two instances. As built: `remote::viewer::Viewer` (shared by the egui viewer), `ui::viewer_loop::TermViewer`; the window's volume is `Ctrl+Up`/`Ctrl+Down` in 10 % steps (a `Ctrl+M` cannot be told from ENTER in a terminal); a hint line for 4 s. `Ctrl+]` also arrives as `Ctrl+5` from most terminals. Tried in tmux: the sharer (File source, Share on from the profile) and a viewer at 120x40 then 150x45: the screen at the viewer's size, colours identical, `w` from the viewer switched both screens, the resize reached the sharer, `Ctrl+]` back, the Report's APP events; a PCM probe received 2.98 s of audio in 3 s and 13 frames a second.
- [x] 0.4.1-4 Overlays: recorded by the widgets, sent with the spectrum rows and pictures. As built for the spectrum and the waterfall: `wire::Overlay::{Spectrum, Waterfall}` (the plot rectangles right of the dB labels, the span, the dB window, the trace / center / marker colours and the waterfall gradient) recorded in the frame's `HitMap`, sent as `Msg::Overlays` when they change and empty while a popup, prompt, help, editor or menu is open; every FFT frame goes to a graphical viewer at its bin count (`ShareLoop::on_spectrum`, dropped when the viewer is behind). The VFO view's spectra and the FAX / Digital pictures as overlays came in 0.4.8 (section 28).
- [x] 0.4.1-5 The egui viewer (`--gui`, feature `gui`): connect screen, grid, overlays, pixel waterfall, input, audio. As built: `gui/` with eframe 0.37 (glow renderer, no wgpu), DejaVu Sans Mono when installed; `--gui [SERVER]` connects at once (still the GUI mode); recent servers, the audio rate, the text size and the volume in `gui.toml` beside the profiles (not in a profile, which a TUI instance owns); braille cells drawn as dots (fonts lack them or misalign them); the cells painted in runs of one colour per row; a top bar with the server, Volume, Mute, Text size and Disconnect; keys and text from egui mapped to terminal keys, clicks and the wheel to cells. Tried on the desktop with screenshots: the shared screen, the pixel spectrum trace with the center and VFO lines, the waterfall texture growing at the FFT rate, the VFO view's braille trace.
- [x] 0.4.1-6 Help, README, HANDOVER; x64 and arm64 packages. As built: `shellsdr-0.4.1-x64.tar.gz` (6.4 MB) and `shellsdr-0.4.1-arm64.tar.gz` (5.5 MB), both with the window; no new libraries needed (the window loads GL and X11 or Wayland at run time); both cross-built, not run. `--gui` without a display, and with an unreachable one, ends with a message (tried here).

### 22.9 Decisions (review 2026-11-24)
1. `Ctrl+]` leaves the window (may change later).
2. `[Open window]` in the Network source; the window replaces the local screen until `Ctrl+]`.
3. The sharing side plays its audio while viewed, with a `Mute while viewed` switch (22.2).
4. Version 0.4.1.

## 23. Version 0.4.2: ShellSDR in a graphical window (DONE, CONFIRMED 2026-12-07)
Decided 2026-11-24: the GUI is the same ShellSDR as in a terminal, not only a viewer.
- `--gui` runs the normal application (profile, schedule, Report, devices, sharing, the Network source and its `[Open window]`) on a thread; `ui::front::Front` is the run loop's front end (`TermFront`: crossterm; `gui::GuiFront`: input from the window, frames into a `TestBackend` of the window's size, overlays and spectrum rows handed over). The window paints the cells (braille as dots) and the overlays at pixel resolution, and sends keys (text and IME commits as characters), clicks (a release goes to the cell of its press) and the wheel. Closing the window is a quit request (`q`); `Ctrl+=` / `Ctrl+-` / `Ctrl+0` set the text size; `gui.toml` keeps the window size and the text size. The connect screen of 0.4.1 is gone.
- Overlay streams: `STREAM_MAIN` (the wideband spectrum and waterfall), `STREAM_CHANNEL` (the Voice view's channel spectrum and waterfall, with the filter edges dashed) and `STREAM_AUDIO` (the audio waterfall); `Overlay::{Spectrum, Waterfall}` carry `stream` and `edges_hz`, rows travel as `Frame::Rows { stream, row }` (also to a remote graphical viewer); a waterfall whose span changes (a new zoom) starts over.
- While a popup or dialog is open, no overlays are drawn (the cells show the plots); covering only the dialog's area was considered and left out (user, 2026-11-24).
- Both packages have it; without a display or its libraries `--gui` says so and exits.
- Also fixed: the headless server refused a client as busy right after that client's query (the Network source's query then Start); a new connection now waits up to 1 s for the previous session to end.
- Tried: the user with a real keyboard (Space, `w`, `?`, Esc, Tab, arrows, clicks, the wheel, the text size, Stop and `q`, closing the window while running), the Voice view in pixels.

## 24. Version 0.4.3: the remote window's bar and the compression (DONE, CONFIRMED 2026-12-07)
Asked 2026-11-25 after trying 0.4.2: leaving a window, the audio here, Start on a sharing server, and the compression neither visible nor changeable once connected.
- The window's bar (user, 2026-11-25): `Ctrl+]` did not leave a window in `--gui` (egui names the key `CloseBracket`; the mapping now uses its symbol), and a keyboard without `]` (Lithuanian) has no such key. A window now has one bar row of its own above the shared screen (the server gets one row less; clicks and overlays shift by a row): `[Back]` and `F12` leave, `Ctrl+]` still does; `[Mute]` / `Alt+M` and `[-]` / `[+]` / `Ctrl+Up` / `Ctrl+Down` are the audio heard here (the shared audio is taken before the server's volume, so the server's Mute and volume are its own speakers only). In `--gui` the text of an Alt+letter is dropped (it came as a key). Start (Space, `[Start]`) on a Network source pointing at a sharing ShellSDR opens its window instead of running. Tried in tmux between two instances: Space opened the window, `Alt+M` and `Ctrl+Down` changed only the bar (the server's Mute unchanged), `F12` and `Ctrl+]` came back.
- The compression (the Network source's row, renamed from `Audio` to `Compression`; `Off (PCM)` for 0) is shown as it actually travels, on both ends: `wire::audio_label` gives "Opus 32 kb/s", "PCM 768 kb/s", or PCM with why when Opus was asked for ("no libopus here", "no libopus on the server", "Opus failed on the server"). The window's bar shows it (`Audio [..]`); a running headless stream shows `Network: ..` in the status bar (`EngineHandle::net_audio`, kept in `NetworkView::link`); the sharing side shows it in the viewer line (`10.0.0.2 (window, 120x40, Opus 32 kb/s)`), its status bar (`Shared: viewer 10.0.0.2, Opus 32 kb/s`) and the Report, so a window sees it on the shared screen as well.
- Changed while connected, without reconnecting: `Msg::SetAudio { codec, bitrate }` (client) and `Msg::AudioIs { codec, bitrate }` (server; audio packets after it use the new codec, so the client swaps its decoder in order). `Msg::Started` carries `bitrate` too (`serde(default)`: older peers interoperate). Only sent to a server of 0.4.3 or newer (`wire::changes_audio`; an older one would drop the connection on an unknown message): the window bar then says the server changes it only on a new connection, and a headless stream reconnects (the bit rate stays in the stream key). Both servers build the audio with `opus::Packer` (Opus at a bit rate, or PCM in 20 ms packets).
- Keys and clicks: the bar's `[Opus 32 kb/s]` steps through `NET_BITRATES` (a right click back), `Alt+C` steps on; the window's choice is kept in the Network source's row. On a headless stream the row itself (Enter list, Left/Right) applies at once.
- Tried in tmux between two instances: Space opened the window; both the bar and the sharer's viewer line and status bar showed `Opus 48 kb/s`; `Alt+C` stepped to 64 kb/s, then two steps on to PCM, shown on both ends within a second. Loopback tests change it on a headless stream and on a window and check the tone still decodes.

## 25. Version 0.4.4: the application icon (DONE, CONFIRMED 2026-12-07)
- `assets/icon/shell-sdr-icon.svg` (the user's) is compiled into a build with the GUI (`gui::icon`, `include_bytes!`) and drawn at 256x256 with `resvg` (optional, with the `gui` feature) when the window opens: `ViewportBuilder::with_icon`, app id `shellsdr`. If it cannot be drawn the window opens without it.
- A Linux executable carries no icon a desktop reads, so a build without the GUI gets it from the package: `tools/dev build` installs `share/icons/hicolor/scalable/apps/shellsdr.svg`, `share/applications/shellsdr-terminal.desktop` (every build, `Terminal=true`) and `shellsdr.desktop` (`shellsdr --gui`, only when built with the GUI); both entries pass `desktop-file-validate`.
- Tried: the user saw the icon on the window.


## 26. Version 0.4.5: the HFDL-ACARS VFO type (DONE, CONFIRMED 2026-12-07)
Asked 2026-11-25: an HFDL decoder as a VFO type, like DSC, built from the HFDL-ACARS seed (`../HFDL-ACARS-Decoder-Seed`: requirements, algorithms, data formats and conformance vectors) and the approved mockups. The user's choices: full ACARS decoding ported to Rust; hexdb and adsbdb lookups, each switched on separately; alerts on emergency content; everything stored, the noise hidden by default; the user's location a program setting; distances; all channels of a band in one VFO with band centers as bookmarks; an aircraft view; channels with their states and tabbed views.

### 26.1 The type
- `vfo::types::hfdl::HfdlType`, token `hfdl`, label `HFDL`. Settings: `span_khz` (default 280, 10 to 2000, bookmarkable) and `message_dir` (default: the recordings folder). The VFO's bandwidth is the span; snap 500 Hz; minimum rate span / 0.9; native recording always on (the messages); no audio.
- The engine passes the VFO and source center to the processor (`_vfo_hz`, `_center_hz` in the settings, `engine::build_processor`). The channels are every ground-station frequency (`hfdl::stations`) inside the span (`types::hfdl::channels`).
- `HfdlProcessor` runs `hfdl::rx::Receiver` (one overlap-save FFT channelizer for all channels, per channel: preamble search, M1 and rate, sync, equalizer, deinterleaver, Viterbi, descrambler) and emits `DataItem::HfdlFrame { freq_khz, m1, octets, age_s, level_db, noise_db, ferr_hz }` and every 0.5 s `DataItem::HfdlStatus { channels }`; both travel over the network remote (wire tags 3 and 4).
- The channelizer's per-block rotation is reduced exactly (integer `k0 * block * hop mod n`): a float angle lost all precision after minutes at 250 kHz, and decoding stopped (found by playing the whole 37 min recording; test `a_channel_stays_coherent_after_hours`).

### 26.2 Messages and storage
- `hfdl::pdu` (MPDU, SPDU, LPDU, HFNPDU), `hfdl::acars` (blocks, reassembly), `hfdl::apps` (ARINC 622, ADS-C, CPDLC FANS-1/A, MIAM, media advisory, OHMA): trees with the dumphfdl / libacars JSON names.
- `hfdl::msg`: classification (class, severity: emergency, caution, routine, link; keywords as whole words), subject, search terms, watch list, alerts remembered 30 min, the aircraft table (ICAO address, else registration), records.
- Day files `YYYY-MM-DD.ndjson` by local date (seed `spec/05-data`): one line per message with the PDU in hex and the stored context (`icao`/`icao_src`, `reasm`, `joined`, `systable`), the user's location (`rx`), distances, the ground station (`gs_st`), enrichment (`acft`, `route`); a reader parses `pdu` again with the stored context. Written by a writer thread; lines written by others are followed live.

### 26.3 The view (Work Area)
- `hfdl_app` (state, commands, prompts) and `ui::hfdl_view`: menu bar (View, Filter, Aircraft, Tools, Help; `F9`), status line, the channels box (state: silent, activity, decoding; frames, errors, last), tabs Messages / Aircraft / Ground stations, the alert banner, the list with the detail beside or below, the function-key bar `1Help 2Save 3View 4Watch 5Copy 6Detail 7Search 8Follow 9Menu`. Mouse: rows, tabs, menus, keys, wheel.
- Times of a recording follow the recording (the file's start time plus the frame's position); channel states use the reception clock.
- Alerts: banner, status bar `HFDL EMERGENCY` / `CAUTION`, bell (`b`), desktop notification (menu), acknowledge `a`.
- The location is a program setting (`[location]` in the profile; `AppState::location`), shared with DSC; a DSC table location of an older profile is taken over once.
- Tools > `Add HFDL band bookmarks`: the list `HFDL` with the 13 band centers (`hfdl::stations::BANDS`), each with a span covering all its channels; existing names are kept.

### 26.4 Enrichment and lookups (seed group `enrich`, `lookup`)
- `hfdl::enrich`: the aircraft, airlines and airports CSV files named in the Aircraft menu (`aircraft_file`, `airlines_file`, `airports_file` in the VFO's `HFDL` table), columns by header name, read on a worker thread. A message gets `acft` (registration, type code, type, operator from the file, else the lookup cache; the airline from the flight ID: 3 letters ICAO, else 2 characters IATA) and `route` (lookup cache, else CPDLC departure and destination airports, completed from the airports file).
- `hfdl::lookup`: hexdb.io and adsbdb.com, off by default (`lookup_hexdb`, `lookup_adsbdb`), endpoints in `hexdb_aircraft_url`, `hexdb_route_url`, `adsbdb_aircraft_url`, `adsbdb_route_url` (`{icao}`, `{callsign}`). Only downlinks; a key without an answer younger than 24 h (aircraft, not found) or 6 h (route); one request per key at a time, 1 per second per service, hexdb first, the next service after "not found" or a failure. Answers in `lookup-cache.ndjson` next to the day files, for display only (never exported).
- The message shows at once and is written after its lookups with their results; a failure is told once per message and is not cached; quitting writes waiting records without results.
- The center of a recording comes from its RIFF comment, else the first `digits[.digits]` + `Hz` / `kHz` / `MHz` in its name (`source::file::center_from_name`, vector `time/center.json`).

### 26.5 Verification
- `tests/hfdl_conformance.rs` runs the seed's vectors (frame decode, parse sequence, ACARS, applications, classify, alerts, search, aircraft, NDJSON write and read, file center, synthetic and real I/Q). Real recordings: 53 of 57 required frames (the weak 300 bit/s frames are the known gap). An ignored test, `long_recording` (`HFDL_REC`, `HFDL_REC_CENTER`, `HFDL_REC_SECONDS`, `HFDL_REC_SKIP`), plays a whole recording: on the 37 min 8.9 MHz recording 701 good frames against dumphfdl's 708 (610 shared); on 10 MHz 94 against 104.
- Tried here: the release binary on the 8.9 MHz recording (scratch profile in tmux): messages, aircraft and channels fill during playback; 63 messages by 5:36.
- Not tried: a live SDR; the online lookups against the real services (only with a fake GET in the tests); the large OpenSky file's load time on the Pi.

### 26.6 Receiver sensitivity (0.4.6)
- Measured first: a trace (`hfdl::rx::set_trace`, `HFDL_TRACE` in `long_recording`) tells where each frame search ended (second A, M1, or a frame), and the frames dumphfdl decoded but ShellSDR did not were sorted by that stage. On three new recordings (6.6, 8.9 and 13.3 MHz, 37 min together): 37 such frames, all 300 bit/s; 17 decoded but failing the FCS, 13 with no first A, 5 lost at the second A, 2 at M1.
- Tried and dropped (no gain on the full recordings, 204 good frames before): soft bits scaled by each data segment's noise from the training blocks, unclipped or with the repeated bits added before rounding (198 to 204); clipped and only weighted down (204). HF noise is impulsive: clipping each symbol's soft value at a nominal point is what holds. Faster or slower gain control (0.01, 0.005) and a smaller equaliser step (0.1) alone: 198 to 203.
- Found: those settings decide the frames near the noise either way, so two demodulators per channel with different settings decode more than either. As built: `TUNINGS` (gain control 0.01 with equaliser step 0.2; 0.002 with 0.1), both fed the same channel samples; a frame from both (same channel, start within 0.5 s) is held 0.25 s and the copy with more FCS-valid parts kept (`pdu::frame_quality`). The status line shows the first demodulator's level and noise.
- Result, good frames against dumphfdl 1.7.0 on the same channels:

| Recording | Before | Two demodulators | dumphfdl |
|---|---|---|---|
| 6.6 MHz (16 min) | 72 | 75 | 79 |
| 8.9 MHz (10 min) | 44 | 47 | 46 |
| 13.3 MHz (11 min) | 88 | 96 | 103 |
| 8.9 MHz (37 min) | 701 | 728 | 708 |
| 10.06 MHz (37 min) | 94 | 112 | 104 |
| Total | 999 | 1058 | 1040 |

- The real excerpts: 54 of 57 required frames (53 before). No frame came out twice.
- Cost: the demodulators are most of the receiver's work, so about twice the CPU (here about 3 s per 120 s of a 15-channel band, from 1.5 s). The matched filter now reads one slice and the A / M1 search correlates 127-bit registers by XOR and popcount (the same frames, a little faster). Not measured on the Pi.

## 27. Version 0.4.7: HFDL in the Report (DONE, CONFIRMED 2026-12-07)
The Report (section 20) counts and logs the HFDL VFO's work as it does DSC, FAX and Digital.

### 27.1 Counted
- `hfdl.messages` and per severity `hfdl.emergency`, `hfdl.caution`, `hfdl.routine`, `hfdl.link`; `hfdl.bad_frames` (frames failing their FCS). Live and from files (`file.` prefix) as the other decoders; per station (the band bookmark); `hfdl.messages` by hour.
- **Planes seen** (`hfdl.aircraft`): distinct aircraft heard, from downlinks only (an uplink to an aircraft does not mean it was heard), by ICAO address, else registration. **Stations received** (`hfdl.stations`): distinct ground stations heard, from uplinks and squitters.
- Distinct counts are not sums, so they are kept apart: `<profile>_seen_YYYY-MM.json` in the report folder, each aircraft or station with a mask of the days of the month it was heard on. A day's count is the entries with its bit, a month's its entries, the lifetime's the entries of all months. The counters file gets the day's and the month's counts as maxima (`Period::maxima`, they only grow); the lifetime total is the union (`Report::lifetime`). Saving merges with the file (masks OR-ed), so a folder outage or a second instance loses nothing; the files move with the folder and are pruned with `keep_months`.
- Live only: a recording played back is not counted as planes seen today.

### 27.2 Logged
- Category `HFDL` (also a `Show:` filter on the Log tab). Each HFDL alert as it is raised: emergency and caution messages as warnings (`EMERGENCY <aircraft> on 8977 kHz: <subject>`), watched aircraft as info.
- The hook: `[x] on HFDL alerts` (`hook_hfdl`, on by default) sends emergency and caution alerts.
- Nothing decoded: an HFDL job or station counts as a decoding type.

### 27.3 Shown
- Panel: `HFDL n msgs (k emergency)` and `n planes, k stations`.
- Today: rows HFDL messages (by severity, bad frames), HFDL planes seen, HFDL stations received; HFDL messages by station and by hour. Month and Lifetime: columns HFDL, Planes, GS.
- The midnight Markdown: HFDL messages (emergency, caution), planes seen and ground stations received.

## 28. Version 0.4.8: pictures at pixel resolution in the window (DONE, CONFIRMED 2026-12-07)
Section 22 promised the window (`--gui`) would paint pictures at pixel resolution as it does the spectrum and the waterfall; until 0.4.8 it painted the terminal's half blocks. Now the FAX picture, the MFSK picture and the MFSK (Digital) waterfall are painted as pixels, in the window itself and in a window into a sharing ShellSDR (the Network source's `[Open window]`).

### 28.1 How
- The views still draw the half blocks (a terminal, or a terminal viewer, sees them). When the screen is painted by a window (`AppState::pixel_pictures`, per screen), a view also records an overlay `Picture { rect, slot, fit }` and the picture's pixels (`remote::picture::Picture`, one per slot: FAX, MFSK picture, MFSK waterfall). The window paints the pixels over the rectangle (a texture, smoothed); until the first pixels come the half blocks show.
- FAX: the lines on screen, rendered at the rectangle's size in pixels (the window's cell size), at most the picture's own width and 2 megapixels. MFSK picture: the picture as received, as large as fits, at the top and centered. MFSK waterfall: every spectrum bin of 0..4 kHz across, the rows shown down.
- A picture is made once per change (`AppState::cached_picture`), not on every frame.

### 28.2 Over the network
- The overlay travels with the others (`Msg::Overlays`); the pixels in a binary frame of their own (`KIND_PICTURE` = 8: slot, key, size, grey or RGB, deflated), when they change and at most every 0.5 s per slot (a FAX picture follows its lines in steps).
- Only to a graphical viewer of 0.4.8 or newer (its `Hello` version): an older one would close the connection on the new frame and refuse an overlay list holding the new kind, so it gets neither and keeps the half blocks. A 0.4.8 window into an older ShellSDR shows half blocks too: both ends need 0.4.8.
- Hidden, as the other overlays, while a dialog or a view's menu is open over them.


## 29. Version 0.4.9: bandplans and split themes (DONE, CONFIRMED 2026-12-10)
Bandplans as in SDR++: the bands of a plan drawn at the bottom of the spectrum, colored by type. And the theme split in three parts chosen independently: the UI theme, the waterfall colors and the bandplan colors.

### 29.1 Bandplans
- A plan is SDR++'s bandplan JSON (`name`, `country_name`, `country_code`, `author_name`, `author_url`, `bands`: `name`, `type`, `start`, `end` in Hz), read unchanged: SDR++'s plans can be dropped in.
- Shipped: `assets/bandplans/mixed.json`, SDR++'s `viskas.json` with the name Mixed (92 bands, worldwide). It is also built into the program.
- Search path as for the themes, first of a name wins: `$SHELLSDR_RESOURCE_DIR/bandplans`, `~/.config/ShellSDR/bandplans`, `assets/bandplans`, `/usr/local/share/shellsdr/bandplans`, `/usr/share/shellsdr/bandplans`, then the built-in Mixed. A file that does not parse is reported at start and skipped.

### 29.2 The row on the spectrum
- One text row, just above the frequency ruler, over the plot columns; the trace keeps the rows above it. Not drawn while the spectrum is shorter than 6 rows. The window's (`--gui`) spectrum overlay ends above it.
- A band is a fill of its type's color; its visible edges are marked `▏` and `▕` in the full color (SDR++ draws edge lines); a band running off the screen has no mark there. A narrower band is drawn over a wider one.
- Names in the text color, centered on the band, cut with `…` when longer than the band, left out when the band has less than two columns.
- Overlapping bands (their frequencies overlap, touching is not overlapping) do not write over each other as in SDR++: their names are listed in a row in order of start, separated by `│`, centered on the group, each on its own band's fill.
- The terminal has no transparency: the fill is the type's color laid over the bandplan colors' `background` at their `opacity` (SDR++ draws it at alpha 100 over the spectrum).

### 29.3 The Bandplan module
- A sixth left-panel module, after Report, in the TAB order: `Show:[On]`, `Plan:[Mixed]`, `Colors:[System]` and a line with the plan's band count and country. Folded: `Bandplan [Mixed]` or `Bandplan [Off]`.
- Up/Down select; Left/Right, Enter or a click change: Show on/off, Plan the next/previous plan, Colors the bandplan colors (System, then each by name).
- Saved in the config: `[bandplan] on, plan, colors` (`colors` absent is System).

### 29.4 Split themes
- A UI theme may set `background`: `#RRGGBB`, or `default` / `none` / `transparent` for the terminal's own background (transparent when the terminal is). Absent is the terminal's own. The color is painted into every cell that sets none (empty space, cleared popups), and cells without a text color take `text`.
- Three kinds of file in the theme directories, by their name: `*.waterfall.json` waterfall colors (`name`, `waterfall` stops), `*.bandplan.json` bandplan colors (`name`, `text`, `background`, `opacity` 0..255 default 100, `other`, `types` by band type), any other `*.json` a UI theme (the roles as before, no waterfall).
- Shipped and built in: UI Default, Retro terminal, Candy, Iron, Light Blue; waterfall Default, Retro terminal, Candy, Iron, Light Blue; bandplan Default, Retro terminal, Candy, Iron, Light Blue. Light Blue is white throughout (`background` #FFFFFF), its waterfall runs from white through light blue to deep blue, and its accent and focused frames are magenta. Iron is a full theme: its UI roles and bandplan colors are drawn from the Iron waterfall's palette (indigo, purple, magenta, orange, yellow). Candy's bandplan colors are SDR++'s defaults (amateur red, aviation green, broadcast blue, marine cyan, military yellow, other white, opacity 100); Default's are softer, with satellite magenta; Retro's are greens, yellow and amber.
- The waterfall and the bandplan colors are each "System" or a name. System takes the part named as the UI theme; without one, the waterfall of an old theme file, else the first waterfall, and the bandplan colors Default.
- The UI theme stays `Theme:[...]` in the Global bar and `t`. The waterfall colors are chosen in the Waterfall frame's title, `Colors:[System]`: a click or `T` steps them. The bandplan colors in the Bandplan module. Saved: `theme`, `waterfall_theme` (absent is System), `[bandplan] colors`.
- A UI theme file of 0.4.8 or older (with `spectrum` and `waterfall`) still loads: its waterfall is also offered as waterfall colors of its name, and System uses it. `spectrum` was not used (the trace takes the top waterfall stop) and is dropped.
- The release package installs `share/shellsdr/bandplans/*.json` next to the themes.

## 30. Version 0.4.10: the DRM VFO type (DONE, CONFIRMED 2026-12-07)
Digital Radio Mondiale broadcasts in a VFO, live or from a baseband recording. ShellSDR stays pure Rust: the receiver is a C++ library built from its own project beside ShellSDR (`../DBL-DRM`), loaded at run time like `libfax.so.1` (13.10).

### 30.1 The library: DBL-DRM
- `libdbldrm.so.1`, C API `include/dbldrm.h`, API version 1. It contains Dream 2.2 with sdroxide's 18 fixes, faad2 2.11.2 (AAC with SBR and PS), a ring-buffer sound layer and an FFTW replacement; it exports only `dbldrm_*` and needs only the C and C++ runtime. xHE-AAC uses the system's `libfdk-aac.so.2` and Opus the system's `libopus` when installed (`dlopen`).
- One handle is one receiver on its own thread (Dream's state is per thread). `push` takes complex float samples at 24 or 48 kHz and returns the frames dropped; `pull_audio` gives stereo float audio at the asked rate; `get_status` a snapshot (refreshed every 200 ms); `select_service`, `restart`, `constellation`; errors are caught at the API boundary and reported, never thrown.
- ShellSDR checks the API version and both struct sizes (`dbldrm_config_size` 24, `dbldrm_status_size` 864) when loading; a mismatch is "unavailable", never misread. The Rust mirrors are checked field by field against offsets printed by a C program.
- Defaults that decode better than stock Dream (measured on KiwiSDR recordings with added noise, see LESSONS): 24 kHz input (same decode, a third less CPU); sticky lock (`acqwith` 50 frames, `acqwithout` 600 symbols, Dream's own were a few: twice the FAC frames on weak signals, none lost on good ones); the input brought to a constant level (RMS 0.05 of full scale) before Dream's 16-bit input; MLC iterations settable (1 to 3, +0.3 dB at 3). Tried without gain: the modified metric, linear channel interpolation, other time sync, the input filter, a narrow acquisition window.
- Built by `tools/dev libdbldrm [x64|arm64|all]` (CMake in the build image, cross for arm64, stripped) into `assets/lib/<arch>/`; `tools/dev build` builds it before ShellSDR when `$DRM_DIR` (default `../DBL-DRM`) has the source. The package has `lib/shellsdr/libdbldrm.so.1` and `share/doc/shellsdr/libdbldrm-NOTICE`, `GPL-2`, `FDK-AAC-NOTICE`.

### 30.2 The VFO type
- Id `DRM`, mode label `DRM`, bandwidth 10 kHz (the channel shown), snap 1 kHz, minimum baseband rate 24 kHz, native output Audio (recorded as WAV, token `drm`).
- Settings: `Service` (1 to 4, kept in bookmarks) and `Passes` (MLC iterations, 1 to 3). A Service change is taken by the running processor (`VfoProcessor::update_settings`, new in 0.4.10: the engine skips the rebuild when the type is unchanged and the processor accepts); a Passes change, a retune or another center rebuilds it (a new receiver, acquiring again in a few seconds).
- The processor: the channel mixed to DC, decimated by twos, resampled to exactly 24 kHz (I and Q alike), pushed to the receiver. The audio is taken paced to the input (as many samples at 48 kHz as the input lasted), mono (L+R)/2 (stereo since 0.6.12-b, 30.4), silence while none is decoded; more than 0.6 s decoded and not yet played is cut to 0.3 s. When the receiver has more than 2 s of input queued (a file played at Max), the DSP thread waits for it, at most 0.5 s per block.
- Status (`DataItem::DrmStatus`, wire tag 5 with a JSON body so either end may know more fields) every 0.5 s of signal. Without the library the type is unavailable; if the receiver cannot start, one status says why and the audio is silence.

### 30.3 The DRM view
- The zoomed channel spectrum and waterfall, as the Voice view (`ui::vfo_view::render_channel`, shared; click-to-tune until 0.4.14, since then a click there does nothing in DRM).
- Lines: the sync lights IO, Time, Frame, FAC, SDC, Audio (`●` ok, `×` CRC error, `◐` data error, `○` none), SNR and MER; mode, bandwidth, interleaving, SDC and MSC QAM, delay and Doppler; the services as buttons `[1 label]` (`(data)` for data services; a click selects it, the chosen one highlighted); the decoded service's label, codec, bit rate, mono/stereo, country/language and the broadcast's clock, with a hint when the codec cannot be decoded (`install libfdk-aac2` for xHE-AAC); the decoded counts (audio, FAC, SDC, with the audio percentage); a stopped decoder's reason.
- Text messages heard, newest first, with the time (UTC), at most 50; a new frequency starts the list afresh. Then this session's recordings.
- Not done: data services (Journaline, slideshow) are listed but not shown; the constellation is in the API but not drawn.

### 30.4 Stereo (0.6.12-b)
User request (2026-12-11), after WFM stereo (65.1): DRM in stereo too.
- A service whose audio mode is stereo or parametric stereo (HE-AAC v2, the usual kind on short wave; the library's `is_stereo` counts only true stereo, so the status's `audio_mode` 1 or 2 is read too) plays as L, R; a mono one is sent as mono (L+R)/2, so the network uses the doubled Opus rate only for a stereo service (65.1). The processor's `stereo()` is asked after every block (it says how that block is laid out); the status line shows `stereo` / `mono` as before.
- The native recording is a 2-channel WAV (`native_channels` 2), as for WFM: a recording never changes its format, a mono service is written with L = R.
- xHE-AAC is not decoded by the library's faad2 (it needs the system's libfdk-aac), so it is not concerned. Checked with the KiwiSDR samples (mono services stay mono, the audio is paced as before); no stereo DRM recording was at hand.

## 31. Version 0.4.11: the scheduler's "Then" and the tuning in effect (DONE, CONFIRMED 2026-12-07)
User request (2026-11-28): a scheduler entry may set the next entry: after a recording, go back to the previous Tune only entry or to a chosen one; mark the Tune only entry in effect, and mark what "Then" set.

### 31.1 Then
- The field's name: the user asked for a better one than "Set after:". Chosen: `Then` (it reads as "Then: Previous Tune", "Then: 1400 DSC 4"); alternatives were "Afterwards", "After end", "Return to".
- A Record job's setting `after` (`schedule::job::After`): `None` (default; older files lack it), `PrevTune` or `Job(id)`. A Tune only job has no end, so no Then (disabled in the editor, `tune only: it stays tuned`; saved as None).
- Editor: a `Then` row after `Mute`: `◂ None: stay ▸`, `◂ ▲ Previous Tune ▸`, `◂ ↴ 1400 DSC 4 ▸` (the list's other jobs, time in the module's clock). Left/Right cycle, ENTER or a click opens a picker (`Then, when it ends`). A target deleted or moved to another list (it gets a new id) reads `↴ (job gone)` and does nothing.
- When the job's window ends (not when the user stopped it, the scheduler was switched off or its list deactivated), the planner emits `Effect::Then(target, name)`: the target's bookmark is tuned as a Tune only job tunes (type, settings, frequency; its action and mute are not used, nothing is recorded), the VFO's mute and recorder choice come back, and the source keeps running and becomes the user's. Not when another job starts at that tick: a Tune only job of the same minute or a Record job whose window opens wins.
- `PrevTune`: the enabled Tune only job whose last start at or before the ending occurrence's start is latest (within a week, any weekday). `Job(id)`: that job of the active list (not itself; its type in this build), whether it is switched on or not.
- Resume (switching on, activating a list, 9b): the latest of the last Tune only fire and the end of a Record job with a Then (its target) is restored; a Tune only job wins a tie. The Report logs `Resumed <job> (after <job>, from <time>)`.
- Report: `Then <job> (after <job>, <type>)` in the SCHED category.

### 31.2 The tuning in effect
- The app remembers the job whose tuning the scheduler set last (`AppState::sched_tuned`: a Tune only fire, a Then, a resume) with the VFO's frequency and type then. It is in effect while the scheduler is on, no Record job runs and the VFO is still on that frequency and type; a retune, another type or a recording job ends it.
- Panel and page: that job's `●` in the `text` role (a recording job's `●` stays `accent`); its state reads `Tuned since <time>`, with ` (after <job>)` when a Then set it.
- The page details show the Then: `Then: ▲ Previous Tune (now DSC 1)` (the target its next or open occurrence would go to), `Then: ↴ DSC 4`.

## 32. Roadmap: more small packet services (NAVTEX DONE in 0.4.13; 2G ALE moved to 0.6.0, section 60; HF Selcall and the rest stay ideas; REVIEWED 2026-12-08)
User request (2026-11-28): the short, structured, machine-made messages that, like DSC and HFDL, come out as one log line each. Priority: NAVTEX first, in the same spirit as DSC and HFDL and with the distance from the transmitting station; then 2G ALE and HF Selcall. VHF and up is out of scope for now. The same list is in DSQrust's `PLAN.md` (section 8); each service is built once and shared, as HFDL was (built here in 0.4.5, moved to DSQrust 0.2.0). Facts below are from memory and are checked against the standards when a service is started.

### 32.1 The candidates (HF and MF)
| Service | What it is | Signal | Fit |
|---|---|---|---|
| NAVTEX | Maritime safety broadcasts: navigational warnings, weather, SAR | SITOR-B: 100 Bd FSK, 170 Hz shift, CCIR 476 7-bit code with time-diversity FEC. 518 kHz international, 490 kHz national, 4209.5 kHz HF | Very close: GMDSS like DSC, a structured header (station letter, subject, number), busy in Europe |
| HF NBDP / SITOR-B MSI | The same SITOR-B on the HF maritime safety channels | 4210, 6314, 8416.5, 12579, 16806.5, 19680.5, 22376, 26100.5 kHz | The NAVTEX decoder on more channels |
| HF Selcall (CCIR 493-4) | Selective calling of Codan, Barrett and similar HF transceivers (NGOs, aid and outback networks) | 100 Bd FSK, 170 Hz shift, the format family of HF DSC (ITU-R M.493) | Reuses most of the DSC demodulator and framing |
| 2G ALE (MIL-STD-188-141) | Automatic Link Establishment of military, government and aid networks | 8-FSK, 125 Bd, tones 750 to 2500 Hz, 24-bit words with Golay and triple redundancy; TO / TIS / TWAS with station addresses | Many sounding stations, clear structure, multi-channel like HFDL |
| FT8 / WSPR / JS8 (amateur) | Weak-signal beacons and QSO messages in 15 s or 2 min slots | 8-FSK or 4-FSK with LDPC or convolutional coding | Similar in structure; WSJT-X already covers it, so not planned |
| HF APRS | Position and status packets | 300 Bd AFSK AX.25, around 10.1476 MHz | Sparse traffic; not planned |

Out of scope (VHF and up), kept for reference: AIS (161.975 / 162.025 MHz, GMSK 9600 Bd; the MMSIs link to the DSC log), VHF DSC (channel 70, 156.525 MHz, 1200 Bd FSK on FM), VHF ACARS (2400 bps MSK on AM, 131.525 / 131.725 MHz in Europe), VDL Mode 2 (D8PSK 31.5 kbps, 136.975 MHz and others), APRS (144.800 MHz in Europe), POCSAG / FLEX paging, and the L-band satellite links (Inmarsat-C EGC SafetyNET, Inmarsat Aero ACARS, Iridium ACARS).

### 32.2 What "in the spirit of DSC and HFDL" means for each
- A VFO type with its processor (NCO, channelizer, AGC, decoder), a decoder meter and calls out through `take_data`.
- NDJSON day files in the message folder, one record per message, today's view following the file, midnight, other days.
- A Work Area view: the list with severity as letter and colour, a detail box, search and filters, the F9 menu; alerts and desktop notifications where the service has distress or safety traffic.
- Enrichment from built-in station tables plus the user's CSVs in `<message_dir>/stations/`, and the distance from the user's location (the program setting since 0.4.5) wherever a position is known.
- The Report: counters, a log category, "nothing decoded" warnings and a hook switch, as for DSC and HFDL (section 27); the scheduler tunes it like any type.
- A conformance set of hand-checked vectors and real recordings first, as the DSC and HFDL seeds had, so the decoder is built test-first.

### 32.3 NAVTEX (priority 1)
- Decoder: SITOR-B (CCIR 476 / ITU-R M.625 mode B): 100 Bd FSK at 170 Hz shift, the 7-bit code with four marks and three spaces, every character sent twice (DX and RX, the repeat 280 ms later); a character takes whichever copy is valid, an unresolved one is shown as `*` and counted. Phasing, then `ZCZC B1B2B3B4`, the text, `NNNN`.
- Header: B1 the transmitter letter (A to X), B2 the subject (A navigational warnings, B meteorological warnings, C ice, D search and rescue and piracy, E weather forecasts, L more navigational warnings, and the others of the NAVTEX Manual), B3B4 the serial number (00 means always print). A, B, D and L cannot be refused on a ship's receiver; here D raises an alert as DSC distress does, and A, B, L count as safety.
- Record: time of `ZCZC`, frequency, B1 to B4, the text, the count of unresolved characters (the error rate), the station resolved from the letter.
- Repeats: each message is broadcast again in later slots; a repeat with the same B1B2B3B4 is kept once, with "received N times" and the best copy (fewest unresolved characters) shown.
- The station and the distance: the letter alone is not unique (it is reused in every NAVAREA, and 490 and 518 kHz have their own letters). A built-in table of NAVTEX stations (NAVAREA, frequency, letter, name, country, latitude and longitude, its 10-minute slots every 4 hours) from the public IMO / ITU lists resolves a received letter to the station nearest the user that has that letter on that frequency, checked against the slot it was heard in. The detail and the list show the station's name and the distance from the user's location; an unresolved letter shows the letter only. A user CSV can add or override stations.
- View: like DSC's, with a subject filter (D only, safety only, weather) and the message text in the detail box.
- Report: messages by subject, stations heard with their distance, characters unresolved, the `NAVTEX` log category, `on NAVTEX D` in the hook switches.
- Channels: 518, 490 and 4209.5 kHz, and the HF MSI channels of 32.1 with the same decoder. Several in one VFO when the source's span covers them (the HFDL way), otherwise one VFO each.

### 32.4 2G ALE (priority 2; moved up to 0.6.0 on 2026-12-08: section 60 is its plan and replaces this one)
- Decoder: 8-FSK, 125 Bd (375 bit/s), tones 750 to 2500 Hz in 250 Hz steps; 24-bit words (3-bit preamble, three 7-bit characters from the 64-character set), each half Golay (24,12) coded, interleaved and sent three times (majority vote). Words: TO, TIS, TWAS, THRU, FROM, CMD, DATA, REP; a call or a sounding is a sequence of them.
- Record: time, frequency, the call type (individual, net, sounding, AMD text, LQA), the addresses (to, from), AMD text, the link quality reported, the error count.
- Channels: ALE networks scan a set of channels; the user lists channel sets (a name and frequencies), several decoded at once within the span.
- Stations and distance: addresses have no position in the signal; a user CSV (address, name, network, latitude, longitude) gives the name and the distance; stations heard often are listed by address and sounding rate.
- Report: calls and soundings per network and per channel (a propagation picture by frequency and hour).

### 32.5 HF Selcall (priority 3)
- Decoder: the HF DSC demodulator (100 Bd, 170 Hz shift) and the CCIR 493-4 framing with the selcall formats: 4 and 6 digit addresses, selective call, beacon and revertive, telcall, emergency, status, the short text message and the GPS position call and request of Codan and Barrett radios (their extensions are checked against recordings).
- Record: time, frequency, call type, from and to addresses, text or position, errors.
- Stations and distance: the position from a GPS call when one is received (kept per address, as DSC keeps positions), otherwise from a user CSV; the distance from the user's location.
- Emergency calls raise an alert as DSC distress does.
- Channels are network specific; the user keeps them as bookmarks. Recordings are needed before work starts, since traffic heard in Europe is sparse.

## 33. Version 0.4.12: the DSC list's KM column (DONE, CONFIRMED 2026-12-07)
User request (2026-11-28, with DSQrust 0.3.1): the calling station's distance ("From at") in the DSC message list, read from the record and not from text.
- The value is the record's `from_st.km` (written at reception when the station's position was known, schema version 2), via `dsc::presentation::from_km` and `ListRow::km` (whole km). The NDJSON format does not change; a record without it shows nothing.
- The list (`ui::dsc_view`): a `KM` column after SUBJECT, right-aligned, 5 wide; shown when the view is at least 54 columns wide, so it comes before SRC (65 and up).
- Not in ShellSDR (DSQrust only): sorting by time or km.
- Older day files: DSQrust's `tools/add-from-km.py` adds `from_st` positions and distances from what is known now (the station CSVs, the position cache nearest in time, the built-in coast stations); `--missing` lists the callers still without a position as a station CSV to complete.
- Tested: `dsc::presentation::tests` (a line as the script writes it, and one without), `ui::dsc_view` column widths.

## 34. Version 0.4.13: the NAVTEX / SITOR-B VFO type (DONE, CONFIRMED 2026-12-07)
User request (2026-11-28): NAVTEX decoding in the spirit of DSC and HFDL, with the distance from the station, as a pure Rust decoder inside ShellSDR first (DSQrust has NAVTEX too now, 2026-12-07). NAVTEX and SITOR-B are the same VFO type: one decoder for the NAVTEX channels and for the other SITOR-B broadcasts. Messages are separated where the transmission frames them (`ZCZC` ... `NNNN`); a station that sends long free text in SITOR-B (Olympia Radio SVO's "NW PRESS" news and "NW WX" weather, read here in 2022 and 2023 on 8424 and 12603.5 kHz) is saved as one long text record. Sources: fldigi 4.1.23 `src/navtex/navtex.cxx` (the demodulator, header rules, subjects, station lookup) and its `data/NAVTEX_Stations.csv` (the station table), fventuri's `navtex` library (fldigi's decoder as a library, and two real recordings at 11025 Hz used as test vectors), sdroxide's `sdroxide-dsp/src/navtex.rs` and `navtex_controller.rs` (GPL-3.0, Rust: the test signal generator, the framing and repeat handling). Section 32.3 is the plan this section builds.

### 34.1 The channels
Every NAVTEX and SITOR-B maritime safety channel, all in the bookmark list `NAVTEX` (Tools > Add NAVTEX bookmarks; the VFO sits on the assigned frequency, the center between the two tones):

| Frequency | Service | Notes |
|---|---|---|
| 518 kHz | International NAVTEX | English; every NAVAREA; the station letter A to X picks a 10 minute slot every 4 hours |
| 490 kHz | National NAVTEX | National languages; own letters and slots |
| 424 kHz | National NAVTEX (Japan) | Japanese coast stations |
| 4209.5 kHz | HF NAVTEX | Mostly tropical areas, where MF covers poorly |
| 4210 kHz | HF MSI (NBDP) | GMDSS maritime safety information by SITOR-B, ITU RR Appendix 15 |
| 6314 kHz | HF MSI (NBDP) | |
| 8416.5 kHz | HF MSI (NBDP) | Heard here: L2C Buenos Aires (2022-12-28) |
| 12579 kHz | HF MSI (NBDP) | Heard here: UAT Moscow (2022-12-07, 2023-02-10) |
| 16806.5 kHz | HF MSI (NBDP) | |
| 19680.5 kHz | HF MSI (NBDP) | |
| 22376 kHz | HF MSI (NBDP) | |
| 26100.5 kHz | HF MSI (NBDP) | |
| 8424 kHz | SITOR-B broadcast | Olympia Radio SVO: NW PRESS (news in Greek, Latin letters), NW WX (METAREA III weather); heard mornings about 06:00 to 07:30 UTC |
| 12603.5 kHz | SITOR-B broadcast | Olympia Radio SVO (2023-10-06) |

- One channel per VFO (as DSC). Several NAVTEX VFOs run side by side when the source covers them (490 and 518 kHz together need 28 kHz).
- The tuning snap is 100 Hz. The receiver's tone filters take a signal up to about 40 Hz off the VFO; once in phase, its AFC follows a drift up to 150 Hz (an SDR's frequency error grows with frequency).

### 34.2 The decoder (`navtex::sitor`)
- Input: the VFO's channel IQ (NCO to DC, `dsp::channelizer` to at least 8 kHz), the two tones at +85 Hz (mark, the B elements) and -85 Hz; `reverse` swaps them for a transmitter keyed the other way.
- fldigi's NAVTEX demodulator (Rik van Riel, AB1KW), ported from fventuri's C++ `navtex_rx.cpp`: a slow AGC to the 16-bit scale its soft values were tuned at, an anti-alias filter and decimation to about 2 kHz, each tone mixed to DC and low-passed by fldigi's raised-cosine filter (zero from 140 Hz), the W7AY automatic threshold correction against each tone's envelope and the common noise floor, the logarithm of the discriminator as each sample's soft value, the bit clock from early, prompt and late correlators, the character phase from the valid codes and their repeats in the last second (at least 3 repeats, a score over 8), and the soft time diversity: the leading copy, else its repeat, else their sum, else one of them with its least certain bit flipped (fldigi's `flip_smallest_bit` counted the marks from 1 and so never flipped a mark; fixed here). A character still unreadable is shown as `*`; more errors than good characters (net 5) drop the phase.
- Added here: an AFC that, while in phase, turns a mixer by the phase advance of the winning tone's filtered output (gain 0.02 per bit, limit 150 Hz).
- Tried first and dropped: sdroxide's `NavtexRx` (moving-average matched filters and per-tone references, Rust). It read the clean example but lost most of the Mondolfo recording, which has steady carriers 15 Hz from each tone; fldigi's reads both (`the_real_example_recordings_decode_their_headers`).
- Output: text in the CCIR 476 alphabet (letters and figures shift; the idle codes alpha, beta, rep and char 32 print nothing), whether a character phase is held, the AFC offset, the counts (direct, repaired, lost) and the tones' level.
- The processor (`vfo::types::navtex::NavtexProcessor`) hands the text to the app as `DataItem::NavtexText { text, age_s, afc_hz, sync }` (with new text, and about twice a second without), and the meter as the decoder meter (level, decoding = in phase). The item travels over the network remote (wire tag 6).

### 34.3 Messages and free text (`navtex::frame`)
- A message starts at `ZCZC` followed by the header B1 B2 B3 B4 (fldigi's rule: `ZCZC`, a space, two letters or digits, two digits, then the end of the line; a header with an unreadable character is still taken when B1 and B2 are letters: `*` stands for the unreadable B3 or B4). It ends at `NNNN` (complete), at the next `ZCZC`, when the signal has been gone 30 s (incomplete), or at 20000 characters.
- Free text: text while in phase and outside a message. A run of it is one record; it ends at a `ZCZC`, when the signal has been gone 60 s, or at 200000 characters. Fewer than 20 letters or digits (idle and noise fragments) are not kept. Its sender is read from the first `DE <call>` (Olympia's `CQ CQ CQ DE SVO SVO SVO NW PRESS`) and its title from what follows the call (`NW PRESS`).
- The subject (B2), from the NAVTEX Manual and fldigi: A navigational warnings, B meteorological warnings, C ice reports, D search and rescue information and piracy warnings, E meteorological forecasts, F pilot service, G AIS, H LORAN, I spare, J SATNAV, K other electronic navaids, L navigational warnings (additional to A), T test transmissions (UK), V notices to fishermen (US), W environmental (US), X and Y special services, Z no messages on hand. A, B, D and L cannot be refused by a ship's receiver: here they are "safety", and D raises an alert (banner, bell if on, desktop notification if on) as a DSC distress does.
- Serial 00 means "always print": such messages are never merged as repeats.

### 34.4 Records and day files (`navtex::record`, `navtex::service`)
- Day files `YYYY-MM-DD.ndjson` (local date) in the message folder (the VFO's `message_dir`, default the NAVTEX recordings folder), one line per message or free text as received, written by a writer thread; lines written by others are followed live; midnight opens the new day; other days are opened from the view (as HFDL).
- A record: `v` 1, `utc` (the start, ISO 8601), `end`, `khz` (the VFO frequency), `kind` (`msg` or `text`), `id` (B1 B2 B3 B4 as received), `b1`, `b2`, `nr` (null when unreadable), `complete`, `lost` (characters shown as `*`), `chars`, `text`, `de` and `title` (free text), `st` (the station: `name`, `country`, `call`, `lat`, `lon`, `km`, `how`: `letter`, `slot`, `call`), `rx` (the user's location), `src`, `file` and `time_source` (playback).
- Repeats: every reception is written; the view shows a message once per `khz` and `id` (not for serial 00), the copy with the fewest unreadable characters (a complete one first), with "received N times" in the detail. A filter shows every copy.
- Shared with DSQrust 0.3.2 (the same `navtex` module, only the paths of the helpers differ): `accept_frames` takes frames closed by a framer of the caller's, so several sources decode at once each with its own framer; `view_day` opens a day by its date and `day_dates` lists the days with a file (DSQrust's calendar). Opening a day reads its file from the start, so the lines this service wrote are read back with the rest (before, stepping to another day and back left today's own messages out of the list).

### 34.5 Stations and the distance (`navtex::stations`)
(0.4.44 replaced the table and the choice of a station: section 52. What follows is the first version.)
- The built-in table (`src/navtex/data/stations.csv`: `khz,letter,call,name,country,navarea,lat,lon,lang`): fldigi's 204 NAVTEX stations on 518, 490 and 4209.5 kHz with their positions, and the SITOR-B senders heard here by call (SVO Olympia Radio, UAT Moscow Radio, L2C Buenos Aires, XSG Shanghai Radio) with an empty letter.
- The user's `<message_dir>/stations/navtex_stations.csv` (the same columns) adds stations or replaces built-in ones (same `khz`, `letter` and `name`, or same `call` for an empty letter).
- A message's station: the stations with its letter on its frequency (within 1%, or every HF one above 3 MHz); one candidate is taken; with several, one whose name appears in the text (fldigi's rule: a word of the text within edit distance 1 of the name) is taken, else the one nearest the user's location, else none (the letter only). An unreadable B1 is taken from the slot the `ZCZC` came in (letter = A + minutes since the last 4 hour mark / 10; `how` = `slot`).
- A free text's station: the call after `DE`, matched against the table's calls.
- The distance from the user's location (the program setting, as for DSC and HFDL) is computed at reception and stored; the list and the detail show it.

### 34.6 The view (Work Area)
- `navtex_app` (state, commands, prompts) and `ui::navtex_view`, laid out as the DSC and HFDL views: the status line (phase held or hunting, AFC offset, level, messages of the day, unreadable characters), the list (time, ID, station, km, subject or title, the share of unreadable characters, the first line of the text), the detail with the whole text as sent (monospace, not reflowed) and its header, and the live text (the stream as it arrives, the last 4000 characters, titled with the message being received) above the list, switched with F3 or `v`.
- Function keys `1Help 2Save 3Live 5Copy 6Detail 7Search 8Follow 9Menu`; the F9 menu: View (Detail, Live text, Follow, Previous day, Next day), Filter (Search, Safety only, Search and rescue only, Hide free text, Every copy, Clear filters), Tools (Set my location, Reverse tones, Add NAVTEX bookmarks, Alert sound, Desktop notifications, Acknowledge alert), Help (Keys, About).
- Letters (only those ShellSDR leaves free): `f` follow, `v` live text, `p` / `n` previous / next day, `s` safety only, `d` search and rescue only, `x` hide free text, `e` every copy, `r` reverse tones, `b` alert sound, `a` acknowledge; Esc clears the search and the filters.
- Mouse: rows (a second click opens the message), menus, function keys, the banner (acknowledge), wheel (as HFDL).
- The status line of the program shows the search and rescue alert wherever the user looks; the bell rings once per new D message (a repeat does not alert again).
- A ShellSDR older than 0.4.13 shows the `NAVTEX` bookmarks as an unknown type (`?NAVTEX`, kept as they are). A viewer older than 0.4.13 cannot read data item 6 from a sharing 0.4.13 with a NAVTEX VFO (as for DRM's item 5 at 0.4.10).

### 34.7 The Report
- `NavtexService::take_reported` hands the Report what was accepted since it last asked, whatever day the view shows: new messages (a repeat counts once, serial 00 every time), of them safety (A, B, D, L) and search and rescue (D), free texts, repeats received again, the stations heard (the resolved name, else the `DE` call) and a log line per new D message. A service closed because the VFO left NAVTEX hands over its last output first.
- Counters `navtex.messages`, `navtex.safety`, `navtex.sar`, `navtex.texts`, `navtex.repeats` (a file playback under `file.`, live also per station); `navtex.messages` is kept by hour. NAVTEX stations heard are counted as distinct things (spec 27, live only) in the month's seen file (`navtex`, read as empty from older files) and shown as `navtex.stations`.
- Log category `NAVTEX`: each new search and rescue message as a warning (`SEARCH AND RESCUE UD05 Tallinn: PERSON OVERBOARD`). Hook switch `on NAVTEX D` (`hook_navtex`, on by default; an older profile without it gets the default).
- Shown on the Today and Month pages (a `NAVTEX messages` row with the classes, `NAVTEX stations`, the station output, the hourly row, a `NAVTEX` column in the Month and Lifetime tables), on the panel and in the midnight Markdown report.
- No silence warning for NAVTEX: a station sends a few minutes every four hours and an HF channel stays quiet for hours, so "nothing decoded in an hour" would be noise.
- A ShellSDR older than 0.4.13 reading this report file ignores the NAVTEX counters and the seen file's `navtex` map, and drops `NAVTEX` log lines it cannot place (as any unknown category).

### 34.8 Not in this version
- Several channels in one VFO (the HFDL way).
- DSQrust's NAVTEX view: done in DSQrust 0.3.2.

### 34.9 Steps (test-first)
1. [x] `navtex::sitor`: the receiver on synthetic signals (clean, noise, burst repaired from the repeats, figures, reverse, mistuned, a second transmission after a gap) and on the two real recordings of fventuri's `navtex` (their `ZCZC` headers decode).
2. [x] `navtex::frame`: messages, repeats, broken headers, free text with `DE`, the gaps.
3. [x] `navtex::stations`: the table, the user CSV, letter, slot and call resolution, the distance.
4. [x] `navtex::record` and `navtex::service`: the NDJSON line round trip, day files, follow, repeats, filters, alerts.
5. [x] `vfo::types::navtex`: the type, the processor from wideband IQ, `DataItem::NavtexText` and the wire.
6. [x] `navtex_app`, `ui::navtex_view`, the key and mouse routing, help; the bookmarks.
7. [x] Docs, version 0.4.13.
8. [x] The Report (34.7): the service's counts, the counters, seen stations, the log category, the hook switch, the pages and the Markdown.

## 35. Version 0.4.14: notches for Voice (DONE, CONFIRMED 2026-12-07)
User request (2026-11-29): notches in the Voice module, placed anywhere and of variable width, to suppress an unwanted sound or noise there; the effect visible in the Voice view's waterfall; kept across restarts, with an On/Off button for easy toggling; usable from the keyboard alone, with several notches easy to cycle through. Correction the same day: the notches belong on the incoming channel (the upper, channel waterfall), applied before the demodulator as SDRuno and SDRconnect do, not on the demodulated audio: an offending tone may sit on one sideband of an AM signal, and the notch is wanted there. And a click in the Voice view must not tune: only the main spectrum and waterfall tune.

### 35.1 The filter
- Each notch is a 4th-order Butterworth high-pass (two biquads, cutoff half the notch width) moved to the notch frequency by rotating its coefficients (`z^-1 -> z^-1 e^{jw}`), run on the complex channel IQ in f64 (`dsp::notch`). The width is the -3 dB width; the centre is a null (deeper than 50 dB in practice), the rest of the channel is untouched (under 0.3 dB). Being complex, a notch acts on its own frequency only: the mirror frequency (the other sideband) is not touched.
- The notches run in `VfoChain` on the channel IQ at the IF rate, right after the channelizer: before the channel filter and the demodulator, so the AGC and the AM carrier AGC never see a removed signal. The zoomed channel view is fed after them, so their effect is seen there. A notch beyond +/-0.45 x the IF rate is left out.
- A notch is stored as an offset from the dial frequency; the chain places it at `offset - channel centre offset` (USB: the channel is centred bw/2 above the dial).
- A change of only the notches is taken live (`VfoProcessor::update_settings`): when their number stays the filter state is kept, no click and no rebuild of the chain.

### 35.2 The settings
- Voice settings keys `notches` (a list of `{"offset_hz", "width_hz"}`) and `notch_on`. They are not schema fields: the Radio module does not list them, bookmarks and scheduled jobs do not carry them (applying a bookmark keeps the VFO's notches), the profile keeps them with the VFO's Voice settings, so they survive a restart and a change of mode or type. As offsets they follow the VFO when it is retuned.
- At most 8 notches; the offset within the channel view (the channel centre +/-1.5 x the bandwidth) on a 5 Hz grid; the width 20 Hz to 3 kHz, 100 Hz for a new one. Adding a notch switches the notches on.

### 35.3 The view
- The channel spectrum's title row: `Channel 8.4 kHz [Notch:ON]` (or `[Notch:OFF]`, a click switches), then the selected notch (`2/3 +1250 Hz, 120 Hz wide`), or, when the view has the focus and there is no notch, how to add one.
- A row of marks between the channel spectrum and the channel waterfall: each notch's width `━` and its centre `▼`, the selected one highlighted while the view has the focus, all dim while switched off.
- The audio waterfall has no notches (it shows the result).
- The channel spectrum is a 2048-point FFT (was 512: about 12 Hz bins in an SSB channel), the audio spectrum 4096 points of the 48 kHz audio (11.7 Hz bins). Every spectrum and waterfall gives each column its share of all the bins (`peak_decimate`; whole chunks from the left had left the last bins out, so a plot fell short of its span's upper edge); a waterfall with fewer bins than columns stretches them (`Waterfall::fit`, the channel and audio waterfalls), so the audio waterfall fills the view's width (about 44 columns before).

### 35.4 Keys and mouse
The Voice view takes part in the Tab cycle (the Work Area stop, as the DSC view). When it has the focus:
- `n`: a notch on the strongest signal in the passband of the newest channel spectrum, outside the existing notches and, in AM, not within 100 Hz of the carrier (the middle of the passband's upper half before the first spectrum).
- `Left` / `Right`: select the previous / next notch by frequency (wrapping).
- `Shift+Left` / `Shift+Right`: move it by 10 Hz; `PgDn` / `PgUp` by 100 Hz. The selection follows a notch moved past another.
- `Up` / `Down`, also `Alt+Right` / `Alt+Left`: wider / narrower by about 10% (at least 10 Hz). Alt may be taken by the terminal or the desktop, so Up/Down do the same.
- `Delete` (or `Backspace`): remove it. `Enter`: all notches on / off.
- Mouse: a click on the channel spectrum, the marks or the channel waterfall selects the notch there, or adds one there; the wheel over them changes the selected notch's width; a click on `[Notch:ON]` switches.
- A click in the channel view (Voice or DRM) does not tune any more (it fine-tuned the VFO before): only the main spectrum and waterfall tune.
- Elsewhere `Shift+Left/Right` and `Alt+Left/Right` act as `Left/Right`, as before.

### 35.5 Compatibility
- A ShellSDR older than 0.4.14 keeps the `notches` and `notch_on` keys in the VFO's Voice settings as unknown keys and does not apply them.
- A remote viewer older than 0.4.14 draws the channel and audio waterfalls from the finer rows as before.

### 35.6 Steps (test-first)
1. [x] `dsp::notch`: depth at the centre, -3 dB at the edges, the rest untouched, one side only, the WFM rate, several notches, notches outside the rate.
2. [x] `VfoChain::set_notches` on the channel IQ, the Voice settings keys, the processor taking them live; a whistle beside an AM carrier removed on its side only.
3. [x] `voice_app`: add, select, move, widen, remove, switch, click, `n` on the strongest signal (not the AM carrier); limits; the profile and bookmarks.
4. [x] `ui::vfo_view`: the channel title and switch, the marks, the finer and stretched spectra; the key and mouse routing (no tuning in the channel view), help.
5. [x] Docs, version 0.4.14.

## 36. Version 0.4.15: the link's speed in the viewer's bar (DONE, CONFIRMED 2026-12-07)
User request (2026-11-29): show the actual speed, in kbps or Mbps depending on the stream, in the client's (viewer's) top row.

- The viewer's bar (22.3, 0.4.3; the terminal viewer and the egui window alike) shows `Link <speed>` after the server's host and version: `Link 412 kbps`, `Link 1.24 Mbps` from 1 Mbps up, one decimal below 10 kbps, `Link ...` in the first second.
- The speed is everything received from the server (cells, overlays, spectrum rows, pictures, audio, control frames, with their frame headers), counted by `remote::viewer::Viewer`'s reader as it reads (`Counted`), over windows of at least 1 s (`LinkMeter`), the last speed kept until the next window closes. What the viewer sends (keys, clicks, resizes) is not counted: it is small.
- The bar keeps the speed it drew, so a click on the bar is hit-tested against what is on screen.
- Nothing changes on the wire: an older server works the same.

### 36.1 Steps
1. [x] `LinkMeter` (whole windows, the last speed kept) and `fmt_bps` (kbps / Mbps).
2. [x] The count in the viewer's reader and `Link ...` in the bar.
3. [x] Docs, version 0.4.15.

## 37. Multiple VFOs, and the scheduler on them (planned as 1.0.0; DONE, RELEASED AS 0.5.0, CONFIRMED 2026-12-07)
(2026-12-07: 1.0.0 has no set content now; versions go on as 0.5.x. Where this section says 1.0.0 or a 1.0 build, read 0.5.0.)
User request (2026-11-29): multiple VFOs (add, remove, enable and disable, and the like), integrated into the scheduler. Today a job tunes a bookmark onto the one VFO and puts the source center on the bookmark's frequency, so two VFOs that would fit in the span together cannot both be scheduled. A job gets a `Center: [x]` choice that enables a center frequency field, and names the bookmark and the VFO it acts on; jobs at the same time are allowed on different VFOs. Also to settle: how a bookmark is tuned, how the active VFO is chosen, and how its frequency is changed. This is the step to 1.0.0.

This section replaces Step 6 (section 12) and the notes on secondary VFOs in sections 8, 8.1, 8.3, 9b ("Deferred") and 13.1. Where it changes an earlier rule it says so. The user's answers to the questions of the first draft are in 37.14; points still marked DEFAULT are proposals the user may change at review.

### 37.1 What "a VFO" is from 1.0.0
- A VFO is a receiver inside the source's span: a name, a frequency, a type with its settings (13.2), its own audio output, volume and mute, its own recorder, its own Work Area view. Everything a VFO has today, each VFO has.
- `Master` always exists, keeps its fixed name and cannot be removed or renamed (8). It may be disabled.
- At most 12 VFOs, Master and a job's own VFOs (37.7) included (4 until 0.5.10-b; raised to 12 in 0.5.11-b, the user's decision 2026-12-09: four ran on the Pi 3 with room to spare, so twelve are safe to allow).
- Names: 1 to 16 characters, unique, case-insensitive, not `Master`. A VFO is shown with its number (its position, 1 = Master) and its name: `2 DSC 8M`.
- All enabled VFOs run at the same time: each has its own chain in the DSP thread, its own decoder, audio and recording. Only the Work Area view (and its view FFTs) follows the active VFO.
- Enabled / disabled: a disabled VFO has no chain, no decoder, no audio and no CPU cost (8). Disabling a VFO that records stops its recording.
- In span / out of span: a VFO whose channel does not fit the span runs nothing (no CPU, no audio, its decoder idle) and is marked `◂` (below the span) or `▸` (above). It runs again when the span covers it. Fit rule (shared with the scheduler): the channel's extent (the type's channel around the dial, e.g. USB `f .. f+bw`, AM `f-bw/2 .. f+bw/2`, HFDL its whole span) lies within `center +/- 0.45 x effective rate`.
- Each VFO is its own block in the left panel with its own `collapsed` flag (8, 37.3).

### 37.2 The active VFO and tuning
- Exactly one VFO is active (8.1). It is the one click-to-tune, the wheel over the plots, bookmark tuning and the Work Area view act on; each VFO's own block edits that VFO (37.3). It is persisted (`active_vfo` in the profile).
- Choosing the active VFO: anything done in its block (37.3: a click in it, Enter on its title row, editing one of its fields); a click on its name label on the spectrum (37.4); `v` / `V` from anywhere (next / previous VFO, enabled ones and disabled ones alike, in panel order; new accelerators, both free today). Tab passing over a VFO block only focuses it (DEFAULT: tabbing from Master to Bookmarks must not leave the last VFO active, so a bookmark would tune it). Choosing a disabled VFO as active is allowed (its view says `VFO disabled`).
- The active VFO's block has the highlighted frame (5, 8.1) and `●` in its title.
- A click in the spectrum or the waterfall tunes the active VFO, even inside another VFO's passband (decided, 37.14 Q6; SDR++ selects the VFO whose passband was clicked, which would make the passband of a wide HFDL VFO unclickable for tuning).
- Changing the source center (the Global bar's digits, a Center-mode click, a bookmark in Center mode, Free-mode normal tuning, a job): every VFO other than the one being tuned keeps its absolute frequency; those that leave the span go out of span (37.1) and come back when the span covers them again. This replaces the "keep the distance" rule of 6.3, 8.3 and Step 3.6d (VFOs moved with the center, keeping their offsets), which suits one VFO but would retune every watch channel at a center change (decided, 37.14 Q1).
- The active VFO always stays in span (as built in 1.0-2): a center change that would leave it out of span (the Global bar's digits, a file's center) moves it with the center, keeping its offset as before 1.0.0; every other tuning of the active VFO puts it in span anyway (Free mode's normal tuning, Center mode, bookmarks, jobs). So the one chain the engine runs until 1.0-4 never demodulates outside the span.
- Center / Free (6.3) apply to the active VFO as before. Free mode's normal tuning (SDR++ `normalTuning`) moves the center only when the active VFO's channel would leave the span.
- A notice names the VFOs a center change pushed out of span (`DSC 12M out of span`), once per change.
- The File source keeps its locked center (7.2): VFOs outside the file's span are simply out of span.

### 37.3 The VFO blocks in the left panel, and one-line folded modules
Decided (37.14 Q2): each VFO is a module of its own in the left panel, all of them one group from Master to just before Bookmarks. The Radio module as such goes: Master's block takes its place, the other VFOs follow in their order.

```
┌[-] Source────────────────────┐
│...                           │
└──────────────────────────────┘
┌[-] 1 Master ● [x]────── Voice┐
│Freq: 14 200 000 Hz           │
│Type: Voice                   │
│Mode: USB                     │
│...  (the type's rows, 13.3)  │
│Audio: default                │
│Volume: [◂ 80% ▸]             │
│[ ] Mute VFO                  │
│Rec: [x] Native (audio)       │
│...                           │
└──────────────────────────────┘
─[+] 2 DSC 8M [x] 8414.5 DSC───
─[+] 3 DSC 12M [x] 12577.0 DSC▸─
┌[-] 4 Fax [ ]─────────── FAX─┐
│[Rename] [Remove]             │
│Freq:  7 880 000 Hz           │
│...                           │
│[Add VFO]                     │
└──────────────────────────────┘
─[+] Bookmarks [General]────────
─[+] Schedule [On]──────────────
```
- Folded modules take one line (user request, for every module: Source, the VFOs, Bookmarks, Schedule, Report, Bandplan): `─[+] Bookmarks [General]────`, no frame below, the summary in brackets as today (6.2). Expanding brings the framed block back. The `[+]` / `[-]` glyph, the title and the summary stay click targets; a folded module still takes the focus (its line is highlighted as the frame is today).
- A VFO block's title: `[-]` / `[+]`, the number and the name, `●` when it is the active VFO, the enable checkbox `[x]` / `[ ]` (a click or Enter on it toggles; it is always in the title, folded or not, so enabled and disabled VFOs are told apart at a glance: a disabled VFO's title is drawn `dim`), then right-aligned the type (and the kHz when folded), flags `R` recording, `m` muted, `S` a job runs on it, `J` a job's own VFO (37.7), `◂`/`▸` out of span.
- A secondary VFO's first row: `[Rename] [Remove]` (Master has neither). The last VFO block's last row: `[Add VFO]` (dim at the limit, 4). Every button is a cursor stop and a click target (6.1); Insert in any VFO block adds, Delete on the buttons row removes (asks).
- The rows below are the VFO's settings exactly as today's Radio rows, plus a new `Volume:` stepper per VFO (8 listed per-VFO volume as still to do; with several VFOs it is needed): 0 to 100 % in 10 % steps, Left/Right, the wheel, a click on `◂`/`▸`. The global volume is applied on top (6.3).
- Tab and Shift+Tab visit every VFO block in order (Global, Source, the VFOs, Bookmarks, Schedule, Report, Bandplan, the Work Area); `+` / `-` fold the focused one.
- `[Add VFO]`: a prompt for the name (`VFO 2`, `VFO 3` ... proposed), then a new VFO with the active VFO's type and settings, 1.5 bandwidths above the active VFO (below when that is out of span; the span's center when neither fits), audio on the default output, enabled, expanded, made active, its block focused (DEFAULT). Refused at the limit with a notice.
- `[Rename]`: a prompt with the name. Renaming updates every scheduled job that names the VFO, in every schedule list of this profile (37.7).
- `[Remove]`: asks `Remove VFO DSC 8M?`, and names what it ends: `it records`, `3 jobs use it: they will not run until edited`. A removed active VFO hands the active role to Master.
- Persisted per VFO: `collapsed` (as 8 planned).

### 37.4 The spectrum, the waterfall and the status bar
- Every enabled VFO's marker is drawn as today's (its passband), the active one in `accent`, the others in `text`, out-of-span ones not at all. Disabled VFOs are not drawn.
- The VFO names are written at the plot's top at their markers' columns, the active one reversed, packed like the bookmark labels (9: greedy, one blank column between). A name that overlaps one before it goes down to the first row where it fits, in up to four rows (fewer when the plot is low: two rows of trace stay below), so only as many rows are used as the overlaps need (user request 2026-12-04). A name that fits in no row is replaced by the VFO's number, then skipped. A click on a name makes that VFO active.
- An out-of-span VFO gets a `◂2` / `3▸` mark at the plot's left or right edge in the top row (clickable: makes it active).
- The graphical window (0.4.1 overlays, 22.4) gets every marker too: `Overlay::Spectrum` gains `vfos: [{hz, lo, hi, active, name}]` (serde default empty, so an older viewer keeps drawing the active marker it is sent today).
- 0.5.11-b: the window draws the names in the rows the terminal gave them. Until then the overlay carried only the names and the window wrote every one in the plot's top row, over the terminal's labels (the overlay covers those cells), so close VFOs' names overlapped there while the terminal put them on separate rows. Each `OverlayVfo` now carries `label: (row, col, text)` from `vfo_labels` (the name, the number, or the `◂2` / `3▸` edge mark; none when it did not fit; serde default, so an older viewer ignores it). The window writes the text at that row, just right of the dial (at the given column when that is further right), and also writes the edge marks; from an older server (no labels at all) it keeps the top row. The labels then also sit on their click targets. Confirmed by the user (2026-12-10).
- The Work Area tab reads `[<name>: <type>]` of the active VFO (13.5); the tab row hint gains `v: VFO`.
- Status bar: the active VFO as today, then ` +3 VFOs` when there are more, and `REC 2` when several record (`SCHED REC <file>` stays for one).

### 37.5 The engine
- `EngineConfig` carries a list of VFOs instead of one: `vfos: [VfoSpec { name, frequency_hz, vfo_type, settings, audio_target, volume, muted, enabled }]` and `active: name`.
- Commands name their VFO: `SetVfo(name, hz)`, `SetVfoSettings(name, type, settings)`, `SetVfoVolume(name, f32)`, `AddVfo(VfoSpec)`, `RemoveVfo(name)`, `SetVfoEnabled(name, bool)`, `SetActive(name)` (the VFO view frame follows it). A VFO's change rebuilds only its own chain (11.1); a center change rebuilds or idles the chains whose fit changed.
- The DSP thread feeds every enabled in-span chain from the same decimated block. No shared pre-decimation in 1.0 (each chain has its own NCO and channelizer as today); measured on the Pi in 1.0-10.
- Audio: one output per audio target (device or PipeWire sink). The VFOs routed to the same target are mixed: each VFO's audio times its volume (0 when muted), summed, times the global volume, then the full-scale limit (as `engine::audio::output_sample` does today). A target nobody uses is closed. Opening one stream per VFO on the same device would fail on plain ALSA (exclusive hardware), so the mixer is per target (decided, 37.14 Q5).
- Decoded data and meters name their VFO: `Event::Data { vfo, pos, items }`, `Event::Meter(vfo, ..)`. `Event::View` is the active VFO's.
- Recording taps per VFO: `RecTaps` keyed by VFO. The native tap is each VFO's output before its volume (as today). A minimized baseband is per VFO (13.6). The whole-span baseband is the same IQ for every VFO, so only one runs at a time: a second request gets `Baseband already recorded by <VFO>` (a job records its native output alone and logs it).
- The audio tee for a viewer (0.4.1) and the network server (21.2) take the mix of the default target.

### 37.6 Decoders, views and the Report
- Message services (DSC, HFDL, NAVTEX) stay one per type: they write one day file per type and their records already carry the frequency. A service lives while any enabled VFO of its type exists (today: while the active VFO is of its type) and takes every such VFO's data. Its view shows all of them: the DSC status box gets one row per DSC VFO (as the ncurses decoder's channel rows, 14.6), the HFDL channels box lists the channels of every HFDL VFO, NAVTEX's live text marks the VFO it came from.
- Stream services (FAX, Digital, DRM, the Voice view's meters and recordings list) become one per VFO, keyed by its name: two FAX VFOs draw two pictures. Their views show the active VFO's.
- The view state that belongs to a VFO (the Voice view's selected notch, a FAX picture's scroll, a Digital view's position) is kept per VFO, so switching the active VFO and back finds it as it was.
- Report: the counters stay per type (20.3). Events name the VFO when there is more than one: `DSC 8M: distress from 211...`, `Started DSC 4 on 2 DSC 8M`.

### 37.7 The scheduler
Rules of 9b, 19.8 and 31 stay unless changed here.

The job gains:
- `vfo`: the VFO's name, or `(own)` (below; a VFO cannot be named so). Older files lack it: `Master`. Renaming a VFO renames it in the jobs (37.3). A job whose VFO does not exist never fires: `Never: VFO DSC 8M gone` (the job is kept for editing).
- `center` (bool) and `center_hz` (optional): `Center: [x]` sets the source center when the job starts; `center_hz` empty means the bookmark's own frequency (the rule before 1.0, so older files load as `center: true` without `center_hz` and behave as today); a value is a fixed center. `Center: [ ]` leaves the center alone: the VFO is tuned inside the current span, and the center moves only when the bookmark's channel does not fit (normal tuning, 6.3) and nothing holds the center (below).

A job's own VFO (decided, 37.14 Q4):
- `VFO: (own)`, for Record jobs only: when the job starts it creates a VFO for its run, named after the bookmark (` (2)` added when the name is taken), with the bookmark's type and settings, enabled, on the default audio output, at the end of the panel, folded, not made active; when the occurrence ends (window over, the user stopped it, the scheduler switched off, the list deactivated) it is removed again. A job never removes a VFO the user made.
- It counts towards the limit: when 12 VFOs exist, the job waits (`Waits: no free VFO (12 of 12)`) and starts when one is free, if still inside its window.
- Its block is marked `J` and its title reads `(job)`; it has no `[Rename]` and is not saved in the profile (a restart inside the window makes it again, as the job resumes in a new file, 9b). `[Remove]` asks `This VFO belongs to job 0600 DSC 4: stop the job?` and skips the occurrence (the user wins, 9b).
- Its type and settings are the bookmark's; no restore is needed, as the VFO goes. Then (31) is not offered (`own VFO: it goes when the job ends`), Mute applies to it.
- Tune only jobs cannot use it (they have no end).

Running:
- One Record job per VFO at a time (today: one at all). Jobs on different VFOs run together, at the same times or overlapping (the user's request). On one VFO the overlap rule of 9b holds: the earliest start wins and `!` marks the overlap.
- A Tune only job tunes its VFO (type, settings, frequency) and sets the center as above; it holds nothing (9b).
- The center is shared, so it is held: while a Record job runs, its VFO must stay in span. A job that wants another center (its fixed center, its bookmark, or normal tuning for a bookmark out of span) may move the center only when every running Record job's VFO, and every VFO the user records on, stays in span at the new center. Otherwise a Record job waits (`Waits: center held by 0600 Weather on 3 Fax`) and starts when the holder ends, if still inside its window; a Tune only job is missed in that minute (as a Tune job over a running recording today), logged `Missed DSC 4 on 2 DSC 8M: center held by ...`.
- Tune only watches (a VFO a Tune job set, 31.2) do not hold the center: a later job may push them out of span. They come back by themselves when the center returns (37.2). The editor and the page say so beforehand (`moves 2 DSC 8M out of span`).
- A job on a disabled VFO enables it for its run and disables it again afterwards (decided, 37.14 Q8); a Tune only job has no end (14.7), so it leaves the VFO enabled.
- The per-run restore state (type 13.8, mute 9b, recorder choice, `sched_prev_*` in `AppState`) is kept per VFO, so back-to-back jobs restore per VFO.
- Then (31): `Previous Tune` is the previous Tune only job of the same VFO; a chosen job is tuned on that job's own VFO. Resume (switching the scheduler on, activating a list) restores per VFO: each VFO gets its own last Tune only fire or Then, and every open Record job starts again (when the centers allow; the earliest start first).
- The tuning in effect (31.2) is kept per VFO.
- Source ownership (9b): the scheduler stops the source it started once no job on any VFO needs it.
- A manual recording on a VFO blocks jobs on that VFO only.
- A user retune of a job's VFO during the job is not undone (9b); a user center change during a job is not undone either, the VFOs it pushes out of span stop producing, and their recordings pause with a notice (`3 Fax out of span: its recording has a gap`).

The editor (the page's form, 19.5):
```
Bookmark:  [DSC / DSC 4 (8414.5 kHz)]  DSC
VFO:       ◂ 2 DSC 8M ▸
Center:    [x] at 8 650 000 Hz  [Fit] [Bookmark]
Start: 0600  End: 0630  Days: Su Mo Tu We Th Fr Sa
Repeat:    Weekly
( ) Tune only  (•) Record  [x] Native  [ ] Baseband
Mute:      [ ] while it runs
Then:      ◂ None: stay ▸
Span:      1 Master 14200.0 out of span; 3 DSC 12M ok
           [Apply] [Cancel]
```
- `VFO:` after Bookmark: Left/Right cycle the VFOs and `(own)` (Record jobs only), Enter or a click opens a picker (`number name (type)`, then `(own): a VFO of its own for the run`). A new job takes the active VFO (DEFAULT).
- `Center: [x]` enables `at <frequency>` (the shared digit editor; it reads `at the bookmark (8 414 500 Hz)` until digits are typed), `[Bookmark]` empties it again, `[Fit]` fills it (below). Unchecked, the row reads `Center: [ ] keep (moves only if the channel does not fit)` and the field and buttons are dim and skipped.
- `[Fit]`: a center that fits this job's channel and the channels of the jobs that overlap it on other VFOs (Record jobs whose windows overlap, and Tune only jobs whose tuning would be in effect then), the midpoint of their extremes, moved off any channel's extent so no VFO sits on the center's DC spike when there is room, rounded to 1 kHz. When they cannot all fit in `0.9 x span`, `[Fit]` fits this job alone and says which jobs are left out.
- `Span:` (read only): for each other VFO with a job overlapping this one, whether it stays in span at this job's center, at the span the source has now (sample rate and decimation).
- Apply refuses: no VFO; a fixed center at which the bookmark's own channel does not fit (`DSC 4 does not fit the span at 8 650 000 Hz`); Baseband on a job while another overlapping job on another VFO already records the whole-span baseband (37.5). It warns, without refusing, about overlapping jobs on other VFOs whose channels would not fit (`!`).

The panel and the page (19.5):
- Panel job row: the VFO's number after the action letters when there is more than one VFO: `›x 0600-0630 NB 2 DSC 4`. `!` marks an overlap on the same VFO or a center conflict.
- Page table: new columns `VFO` (number and name) and `Center` (`bookmark`, `8650.0`, or empty for keep). The selected job's details add `VFO 2 DSC 8M, center 8 650 000 Hz (Fit)` and the conflicts in words.
- The day timeline becomes one lane per VFO (Record windows as blocks, Tune jobs as ticks, now as `│`), so jobs at the same time on different VFOs and their gaps are seen at a glance:
```
 Today (UTC)  00    02    04    06    08    10    12    14    16    18    20    22    24
 1 Master     ······························│·····███·····························
 2 DSC 8M     ▏·····················▏·······│··········▏·························
 3 DSC 12M    ······▏·······················│·····███···································
```
- F4 Copy (19.5) asks for the VFO too, so a job is copied onto another VFO in one step.
- The Bookmarks page's `Jobs` column (19.4) shows the VFO number with each job time.

### 37.8 Bookmarks
- Tuning a bookmark (Enter in the panel, a click on its strip label, F6 on the page) applies it to the active VFO, as today (9, 13.7). Other VFOs keep their frequencies (37.2).
- New on the Bookmarks page menu (F9): `Tune on VFO...` (a picker of the VFOs: the bookmark goes to that VFO without making it active) and `Tune in a new VFO` (a VFO named after the bookmark, or with ` (2)` added, with its type and settings, made active; refused at the limit). Accelerators on the page: `F6` tunes the active VFO as before; `Shift+F6` is `Tune in a new VFO` (DEFAULT: the menu entry is the visible control).
- `[Quick Add]` and F2 Add capture the active VFO, as today.

### 37.9 Persistence and compatibility
- Profile TOML: each `[vfo.<name>]` table (13.4) gains `order` (its position) and `volume`; the top level gains `active_vfo`. A profile with only Master keeps `min_version = "0.2.0"` (a 0.4.x build can still use it); one with more VFOs is written with `min_version = "1.0.0"` (as built: `version::MULTI_VFO_MIN_VERSION`, the running build's version until 1.0.0 is released, since a literal 1.0.0 would make a 0.4.x development build open its own profile read-only; step 1.0-11 makes it "1.0.0"), so an older build reads it read-only and never saves it (13.9) instead of silently dropping the other VFOs.
- Schedule `<profile>.schedule.v3.json`: jobs gain `vfo`, `center` and `center_hz`; a file with any job off Master or with `center` false or a `center_hz` gets `min_version = "1.0.0"` (an older build would otherwise run those jobs on its only VFO and save them without the new fields). Older files load unchanged (37.7).
- Bookmarks are unchanged (`bookmarks.v2.json`).
- Network source (21.2): the protocol becomes `PROTO = 2`: `StartReq` gains `vfos` and `active`, the commands of 37.5 and the tagged events travel as they are, the audio is the mix (37.5). A 1.0 client with a 0.4.x server runs the active VFO only and says so in the Network view (`server 0.4.15: one VFO`); a 0.4.x client with a 1.0 server is served one VFO as today.
- A viewer's window (22) needs nothing new beyond the overlay's `vfos` (37.4).

### 37.10 Performance (Pi 3)
- Each enabled in-span VFO costs its channelizer at the full effective rate plus its decoder. The DSP load (`EngineStats::load`) is already shown; adding or enabling a VFO while the load is above 80 % gives a notice with the load. Measured in 1.0-10 with the RSPduo at 2 MHz: Voice SSB, DSC, HFDL and FAX VFOs, one to four, with and without the displays.
- If the measurements need it, a later step may share the first decimation stages between VFOs that are close to each other (not in 1.0).

### 37.11 What stays out of 1.0.0
- Moving a VFO by dragging its marker; the scrollbar drag (still open from 3.7).
- Several sources in one instance (two tuners stay two instances, 1).
- `--headless` (13.11).

### 37.12 Code map (where the work lands)
- `vfo::radio::RadioModule`: the collection (add, remove, rename, enable, order, active, limits, list cursor and buttons as `RadioField`s), `reproject_to_center` replaced by the absolute rule (37.2), `in_span`.
- `vfo::model::Vfo`: `volume`, `order`; `config::VfoEntry` (`order`, `volume`), `Config::active_vfo`, `min_version` rule; `AppState::apply_config` / `to_config` (today they read and write only `vfo.Master`, `app.rs` near the `cfg.vfo.get("Master")` line).
- About 240 call sites use `radio.active()` (54 in `app.rs`, 45 in `schedule/glue.rs`, 29 in `ui/mouse.rs`, 19 in `ui/run.rs`, 16 in `ui/render.rs`, the `*_app.rs` files): each is either about the active VFO (keep) or about "the" VFO (becomes a VFO by name). The service glue (`dsc_app::sync_dsc` and its siblings in `hfdl_app`, `navtex_app`, `fax_app`, `digital_app`, `drm_app`) changes from "the active VFO is of my type" to "these VFOs are of my type".
- `engine` (`EngineConfig`, `Command`, `Event`, `RecTaps`, `dsp_loop`, `engine::audio` mixer), `engine_app::EnginePush` (commands per VFO), `remote::wire` / `remote::client` / `remote::server` (37.9).
- `schedule::job` (`vfo`, `center`, `center_hz`), `schedule::planner` (per-VFO slots, the center hold; it stays pure: the glue gives it each job's resolved channel extent and a fit test), `schedule::glue` (per-VFO restore state, `start_job` on a named VFO), `schedule::editor` (rows `Vfo` with `own`, `Center`, `CenterAt`, `Fit`, `CenterBookmark`), `ui::schedule_page` / `ui::schedule_view` (columns, lanes, row number).
- `ui::nav::Focus` (`Radio` becomes `Vfo(index)`), `ui::nav` collapse flags (per VFO), `ui::panel::module_heights` and `ui::render::render_left_panel` (one-line folded modules, a block per VFO), `ui::render::render_radio_contents` (37.3), `ui::spectrum` / `ui::bookmark_strip` geometry for the name labels, `ui::mouse` (`HitTarget::VfoRow`, `VfoButton`, `VfoLabel`), `ui::run::translate_key` (`v` / `V`), `ui::help`.
- Tests first everywhere (section 12); every UI step checked for 6.1.

### 37.13 Steps (strict TDD, each reviewed before the next)
1. [x] 1.0-1 One-line folded modules (37.3), for the modules as they are: `ui::panel` heights, the left panel's render and hit map, focus highlight on a folded line. Independent of the VFOs, so it comes first and can be released alone. Released alone as 0.4.16 (section 38).
2. [x] 1.0-2 The VFO collection, no engine change yet (the engine still runs the active VFO): `RadioModule` add / remove / rename / enable / order / active / limit 4 / names, the absolute center rule and `in_span`, `volume`, `collapsed` per VFO, the profile (`order`, `volume`, `collapsed`, `active_vfo`, `min_version`), migration tests from a 0.4.15 profile. As built (2026-11-29, not released: no UI yet, so only a hand-edited profile has more than one VFO): `vfo::model::Vfo::{volume, channel_extent, in_span}`, `vfo::model::{SPAN_USE, fits_span}`; `vfo::radio::RadioModule::{center_moved, index_of, can_add, check_name, proposed_name, add_vfo, remove_vfo, rename_vfo, set_enabled, set_volume, set_collapsed, cycle_active, set_vfos}` and `MAX_VFOS`, `MAX_NAME`, `MASTER`; `reproject_to_center` and `set_active_from_entry` are gone; `config::VfoEntry::{volume, order}`, `Config::active_vfo`, `app::vfos_from_config` (Master first, then by order and name, at most 4, an unknown active name falls back to Master); `version::MULTI_VFO_MIN_VERSION`. The visible change for one VFO: editing the center in the Global bar keeps the VFO on its frequency while it stays in span (before, it moved with the center).
3. [x] 1.0-3 The VFO blocks in the left panel (37.3): titles with `●`, `[x]` and flags, `[Rename] [Remove]`, `[Add VFO]`, prompts and confirmations, the focus cycle (`Focus::Vfo`), what makes a VFO active, `v` / `V`, help; the spectrum's markers, name labels and edge marks (37.4), the status bar, the tab; mouse targets. As built (2026-11-29, with the first part of 1.0-4, not released): the focused VFO block is the active VFO, so `Focus::Radio` stays one focus and every existing active-VFO path (the rows, the editor, the recorder, the view, a spectrum click) is unchanged. TAB entering the group lands on the active VFO (passing by never changes it); TAB / Shift+TAB inside it go to the next / previous VFO and make it active; `+` / `-` fold the focused block (`Vfo::collapsed`; `nav::Collapsed::radio` is gone); `v` / `V` cycle from anywhere; a click on another VFO's block makes it active. (Until 1.0-6 a recording VFO kept the focus; with recording per VFO the lock is gone, and only renaming a VFO that records is refused, as it would split its files.) The enable checkbox is both in the title (click) and the first button of a `Manage` row shown when there are several VFOs (`[x] On [Rename] [Remove]`, Master `[x] On`; Left / Right move between the buttons, Enter presses, Delete removes, asks). The `VFO: <name>` row is gone (the name is in the title). Rows: `RadioField::{Manage, Volume, AddVfo}`; `RadioModule::{focus_vfo, viewed_as, manage_button(s), step_manage_button, step_volume}`; `AppState::{focus_vfo, cycle_vfo, open_add_vfo, press_vfo_manage, ask_remove_vfo, toggle_vfo_enabled}`, `PromptTarget::{AddVfo, RenameVfo}`, `PopupTarget::ConfirmRemoveVfo`; `ui::panel::vfo_block_heights`, `ui::render::{render_vfo_blocks, vfo_block, manage_line, volume_line}`; `HitTarget::{VfoBlock, VfoCollapse, VfoEnable, VfoManage, VfoVolumeStep}`. Spectrum: `SpectrumView::vfos` (`SpecVfo`), the other enabled VFOs as `┆`, every VFO's name in the top row (the active reversed), drawn only with several VFOs. Status bar: ` on <active>, +N VFOs`. Later (0.4.21-WIP work): `ui::spectrum::vfo_labels` places the top row's labels (names packed, the VFO's number when the name does not fit, `◂2` / `3▸` edge marks for out-of-span VFOs, `SpecVfo::index`), drawn by `render_spectrum` and made clickable by `render_spectrum_region` (`HitTarget::VfoBlock`: the VFO becomes active). Not yet: the `S`/`J` flags (1.0-7), the waterfall and the graphical window's markers, renaming in jobs (1.0-7).
4. [x] 1.0-4 The engine: one chain per enabled in-span VFO, keyed commands, the audio mixer per target, tagged data and meters, the view of the active VFO, recording taps per VFO, the one whole-span baseband. Tests: two tones in one block come out of two VFOs; a disabled or out-of-span VFO costs nothing; the mix and the volumes; data tagged. First part as built (2026-11-29): the active VFO's chain is as before (its view, data, meters, recording); `Command::SetMix { active_gain, others: [MixVfo { name, hz, vfo_type, settings, gain }] }` adds a chain per other VFO that is enabled, unmuted, tuned inside the received band (`Vfo::audible_in`: the dial within center +/- rate / 2, as the active VFO is played; the stricter 0.45 x rate fit of the whole channel left out an AM VFO 10 kHz off the center of a 31.25 kHz file, found in 0.4.17-WIP, so it stays for placing VFOs only) and of a type that plays audio (`engine_app::vfo_mix`; the title's `◂`/`▸` flag follows the same rule), fed the same decimated block; `engine::mix` adds their audio times their volume into the active VFO's output (per-chain queues absorb a sample more or less per block, at most 0.2 s ahead; a decoder as the active VFO lets the extras set the pace). A chain is kept when only its gain changes and rebuilt on a center or rate change. With one VFO nothing changes on the wire: its mute and volume go into `SetVolume` (`AppState::effective_volume`) and no `SetMix` is sent, so a 0.4.x server still serves it; with several, `SetVolume` is the global volume alone. Test `a_second_vfo_is_heard_mixed_with_the_active_one` plays a file with two carriers through `engine::start`. Outputs per target (0.4.19-WIP work, 2026-11-29): `SetMix` carries `active_audio` and each `MixVfo::audio` (the stored `AudioTarget`); `Engine::open_outputs` (on the UI thread, where cpal streams are opened) opens an output for every target the mix names besides the engine's first one (the active VFO's at start), closes the ones nobody uses, and hands the DSP thread their senders (`Ctl::Outputs`); `engine::mix` returns one buffer per output and each VFO is added into its own (`Outputs::route`; a target that did not open plays on the first output and the Report gets a notice). With several VFOs a VFO's Audio change is applied live; with one VFO it still restarts the engine as before. With an audio tap (a server for the Network source) everything stays one stream, played on the client's output. The viewer's tee hears all outputs summed. Decoders, data and taps per VFO (later 0.4.20-WIP work, 2026-11-29): the mix runs every other VFO that is enabled, inside the received band and of a type in this build, whatever the type; a muted VFO runs at gain 0 (its decoder and recording go on). `SetMix::active_name` (and `EngineConfig::vfo_name`) names the active chain; `Event::Data { pos, vfo, items }` carries the VFO the data came from, `EngineHandle::stop` returns `Vec<DataBatch>` (by VFO), and a chain replaced, dropped or left by the active role is flushed under its own name (a DSC call held back is not lost). `Ctl::Record(name, RecTaps)` / `EngineHandle::record(vfo, taps)` key the taps; each VFO's chain feeds its own native tap, and a minimized baseband has a minimizer per VFO. A server is started without a name: it drops the other VFOs' data (the wire's `Frame::Data` has no VFO yet) and sends the active VFO's, which the client gets as `vfo: None` (the active VFO). The app sends `SetMix` before the tuning commands, so a new active VFO's name goes with the old chain's flush. Meters (0.4.21-WIP work): the other VFOs' decoder meters come as `Event::Meters(Vec<(name, DecoderMeter)>)` on every poll (local engines only; a server keeps sending the active VFO's `Meter`), kept in `DscUi::vfo_meters`.
5. [x] 1.0-5 Services for every VFO: message services per type over all their VFOs (DSC rows, HFDL channels, NAVTEX marks), stream services per VFO (FAX, Digital, DRM, Voice), per-VFO view state, the Report's VFO names. As built (0.4.20-WIP work, 2026-11-29, `src/vfo_app.rs`): the active VFO's per-VFO state stays in `AppState`'s fields (`fax`, `digital`, `fax_ui`, `digital_ui`, `drm`, `rec_view`, `rec_error`), so the views and keys are unchanged; the other VFOs' are parked by name (`vfo_app::Parked`, `VfoSlots`). `AppState::sync_slots` swaps them when the active VFO changes; `AppState::with_vfo(i, f)` runs `f` as if VFO `i` were active (its slots in place, its index active, the focus restored after). Data goes to its VFO's state (`receive_vfo_data`, `receive_batches`), the stream services of the others are ticked in the background (`sync_background`). DSC, HFDL and NAVTEX stay one service per type, alive while the active VFO or any enabled VFO is of the type (`type_vfo`: settings from the active VFO when it is of the type, else the first enabled one), and every VFO of the type feeds it, as two programs writing the same day files would; each message keeps the frequency of the VFO it came from. Later (0.4.21-WIP work): the DSC status box has a row per DSC VFO (`dsc_app::dsc_channels`, `dsc_view::layout_n`, at most 4), each naming its VFO when there are several; the HFDL channels box already merges every HFDL VFO's channels by frequency, and they are forgotten when any HFDL VFO is retuned (`HfdlUi::vfo_hz` is the list); NAVTEX has a framer per VFO (`NavtexService::receive_from`), so two NAVTEX VFOs never mix characters, and with several the live text marks each run `[<VFO> 518.0] `; the NAVTEX status (in phase, AFC) is the last VFO's. The Report (0.4.22-WIP work): with several VFOs a recording's start and stop, a FAX or Digital picture and a DSC distress or urgency call name their VFO (`<name>: ...`; a DSC call by the DSC VFO tuned to its channel, `dsc_vfo_tag`); recordings are followed by VFO name, so switching the active VFO is neither a start nor a stop (`Seen::recording_vfos`); FAX and Digital are counted per VFO (`report_streams` inside `with_vfo`, their counters parked per VFO); the recording time counts while any VFO records. Not yet: HFDL and NAVTEX alerts naming the VFO (their records carry the frequency).
6. [x] 1.0-6 Recording per VFO in the UI: each VFO's `[Record]`, the status bar's `REC n`, the recordings list per VFO, the baseband refusal. As built (0.4.20-WIP work, 2026-11-29): `ui::run::reconcile_recording` keeps a session per VFO name (`RecSessions`) and reconciles each VFO inside `with_vfo`; switching the active VFO leaves every recording running, a removed VFO's files are closed. The whole span's baseband is one VFO's at a time (`Baseband already recorded by <name>`; minimized basebands are per VFO). Over the network only the active VFO records. A VFO's block shows its own status (parked `rec_view`); the status bar adds `+N REC` for the others. File names: when another recording VFO would give the same name at the same instant (same template, kind and frequency), the VFO's file-safe name (`vfo_app::file_safe`: letters, digits, `-`, `_`; others `_`) is put in front, `<name>_<file>`, for the WAV outputs, FAX pictures and Digital text; never for Master and never when the template has `$n` (`AppState::rec_clash_prefix`). `unique_path` still guards against an existing file. The Voice view's recordings list is per VFO (`rec_history` is parked with the other slots; a recording finished inside `with_vfo` lands in its VFO's list). Status bar (0.4.22-WIP work): `REC <file>` of the one VFO recording (whichever it is), `REC n` when several do.
7. [x] 1.0-7 The scheduler's model: `vfo` (with `own`), `center`, `center_hz` (with migration and `min_version`), the planner's per-VFO slots and the center hold, a job's own VFO (made, counted, removed, resumed), enabling a disabled VFO for a run, per-VFO restore, Then and resume per VFO, rename and removal of a VFO.
   As built, first part (0.4.22-WIP work, 2026-11-29): `Job::{vfo, center, center_hz}` (serde defaults Master, true, None; `Job::needs_multi_vfo` stamps the schedule file `MULTI_VFO_MIN_VERSION`; `Job::wanted_center`); the editor carries them (a new job takes the active VFO; its rows come with 1.0-8). The planner runs a lane per VFO: `Inputs { now, running, recording: [names], vfos: [names] }` (`Inputs::one` for one VFO), `current` one `Running` per VFO (`current_jobs`, `current_on`), `due_on` / `tune_due` per VFO, `Effect::StopJob(action, vfo)`, `JobState::VfoGone` (`Never: VFO <name> gone`), conflicts on the same VFO only, a manual recording blocks its VFO only, `then_target`'s Previous Tune is the same VFO's, `resume` returns one `Resumed` per VFO without an open Record job, `rename_vfo` (also `ScheduleModule::rename_vfo` over every list, called by the panel's rename). The center hold: `Scheduler::tick_with(inputs, held)` asks the app's fit test before a job starts, with the VFOs held (`Held`: the other VFOs' running jobs and the user's recordings); a Record job then waits (`Wait::CenterHeld`, `Waits: center held by job1 on 1 Master`), a Tune job is missed once (`Effect::Missed`, the Report's `Missed <job> on <n> <VFO>: center held by ...`). The glue: `sched_center_for` (the job's fixed center or bookmark frequency with `center` on; off, the bookmark frequency only when outside 0.45 x span; clamped; None when it does not move), the fit test uses `Vfo::in_span`; `start_job` sets the center (`center_moved`, the active VFO's rule) and tunes the job's VFO inside `with_vfo` (`start_job_on_vfo`), so the active VFO stays the user's; `sched_prev_*`, `sched_prev_disabled` and `sched_tuned` are parked per VFO (`VfoSlots`), restored per VFO when no job runs on it; a disabled VFO is enabled for a Record job's run and disabled after it (a Tune job leaves it enabled); `sched_tuned_on(vfo)`; the summary `REC <job> +n`; the Report follows every running job (`Seen::job` a list). Not yet: a job's own VFO (`(own)`), the source ownership across jobs beyond "no job runs", recordings paused by a user center change, `Span:` warnings (1.0-8).
8. [x] 1.0-8 The scheduler's UI: the editor rows (`VFO` with `(own)`, `Center`, `at`, `[Fit]`, `[Bookmark]`, `Span:`), validation and warnings, the page's columns, lanes and details, the panel's VFO number, F4 Copy with a VFO.
   As built, first part (0.4.23-WIP work, 2026-11-29): the editor rows `VFO` (`◂ 2 DSC 8M ▸`, Left/Right cycle, Enter or a click a picker `2 DSC 8M (DSC)`; a gone VFO reads `DSC 8M (gone)` and Apply refuses it), `Center` (`[x] set when it starts` / `[ ] keep (moves only if it does not fit)`; the shorter text fits the 60-column form), `at` (a digits field in Hz, empty reads `the bookmark (518 000 Hz)`; not the shared digit editor), `[Fit] [Bookmark]` (dim and skipped when unchecked), and the read-only `Span` line above the buttons (`1 Master 518 out of span; 3 DSC 12M ok`, `this channel out of span`, `no other VFO records then`; `AppState::sched_editor_span`). `[Fit]` (`sched_fit`, `fit_center`): the midpoint of the channels' extremes of this job and the overlapping Record jobs on other VFOs, moved 1 kHz off any channel when there is room, whole kHz; when they cannot all fit in 0.9 x span, this job alone and the form says `Fit this job alone: NAVTEX on 1 Master left out`. Apply (`sched_check`) refuses a fixed center at which the job's channel does not fit and Baseband when an overlapping job on another VFO records it, and saves with a notice `! Saved, but out of span while it runs: ...`. The panel row has the VFO number before the name with several VFOs; `!` (`sched_clash`) also marks a center conflict. The page: with several VFOs (or a job off Master) the table gets `VFO` and `Center` (`bookmark`, kHz, empty for keep) from 130 columns, below that the VFO number goes before the name; the details add `VFO: 2 Ship   Center: ...` and the conflicts in words (`sched_clash_words`); the timeline has a lane per VFO with jobs (gone VFOs as `? name`, at most 5). F4 Copy starts on the VFO row. The Bookmarks page's details list each job with ` on 2`. Not yet: `(own)`, Tune only jobs in `[Fit]` and `Span` (a Tune job's tuning in effect), `moves 2 DSC 8M out of span` for Tune watches.
   As built, second part of 1.0-7 and 1.0-8 (0.4.24-WIP work, 2026-11-29): a job's own VFO. `Job::vfo` is `(own)` (`job::OWN`; a VFO cannot be named so, `check_name` refuses names starting with it), each such job is a planner lane by itself (`Job::lane`, `(own) <id>`, `job::{own_lane, own_lane_job}`); `Inputs::free` counts the VFOs that may still be made, and a due job without one waits (`Wait::NoFreeVfo`, `Waits: no free VFO (4 of 4)`). The glue makes the VFO when the job starts (`RadioModule::add_job_vfo`: named after the bookmark, ` (2)` when taken, folded, enabled, at the end, not active; `Vfo::job` holds the job id, runtime only), reports it to the planner under its lane (`sched_inputs`, `sched_vfo_index`), keeps no restore state for it, and removes it once its job no longer runs (`sched_drop_own_vfos`: the window ended, the user stopped the recording, the scheduler switched off, the list deactivated). It is not saved in the profile. Its block's title reads `(job)` and carries `J`; a VFO a job runs on carries `S`; its `Manage` row has no `[Rename]` (`RadioModule::manage_kinds`); `[Remove]` asks `This VFO belongs to job 0600 NAVTEX: stop the job?` and skips the occurrence (`Scheduler::stop_job`, `AppState::remove_vfo_now`). The editor offers `(own)` after the VFOs for Record jobs only (`ScheduleEditor::vfo_options`, the picker's `(own): a VFO of its own for the run`), dims Then (`own VFO: it goes when the job ends`) and refuses `(own)` for Tune only. The panel shows `J` for its VFO number until it runs, the page `(own)`, the timeline one `(own)` lane for all such jobs, the Bookmarks page ` on (own)`. Tune only watches (`sched_watches`: per other lane without an overlapping Record job, the Tune only job that fired last before this job's next start, within a week) are taken in by `[Fit]` and named by `Span:` (`moves 1 Master out of span`) and the page's details (`sched_moves_words`); they hold nothing, so they are never a refusal or a `!`. A user center change (the Global bar, a bookmark or a spectrum click; `AppState::user_center_moved`) that takes a recording VFO out of the received band logs and shows `2 Fax out of span: its recording has a gap`; the recording goes on. 1.0-5's remainder: an HFDL or NAVTEX alert in the Report names the VFO of its type nearest to its frequency with several VFOs (`vfo_tag_near`; the services' `Reported::alerts` carry the frequency). Not done: the source ownership rule is still "the scheduler stops the source it started once no job runs" (it already counts every VFO's jobs).
9. [x] 1.0-9 Bookmarks: `Tune on VFO...`, `Tune in a new VFO`, the `Jobs` column's VFO numbers.
   As built (0.4.25-WIP work, 2026-11-29): the Bookmarks page has F9 `Menu` (`bookmark_page::FKEYS`), a small menu on the selected bookmark: `Tune` (F6), `Tune on VFO...` (a picker `2 Ship (Voice)`; the bookmark's type, settings and frequency go to that VFO inside `with_vfo`, the center moves as for the active VFO when the channel does not fit, the active VFO and the focus stay; the Report says `Tuned bookmark X (list) on Ship`), `Tune in a new VFO` (Shift+F6: `RadioModule::name_from` names it after the bookmark, ` (2)` when taken; it is added and made active as `[Add VFO]` does, then tuned; at the limit `At most 4 VFOs: remove one first`; a type not in this build is refused). `PopupTarget::{BookmarkMenu, BookmarkOnVfo}`, `AppState::{open_bookmark_menu, tune_bookmark_on_vfo, tune_bookmark_in_new_vfo}`. Shift+F1..F12 arrive as `Action::FKey(13..24)` (xterm's numbering). The `Jobs` column (7 wide) counts the jobs with one VFO and lists their VFO numbers with several (`1,3`, `J` for a job's own VFO, `?` for a gone VFO; `bookmark_page::jobs_cell`); the details already list ` on 2` per job. Help lists F9 and Shift+F6.
10. [x] 1.0-10 The network remote with several VFOs (`PROTO = 2`, the older-server fallback), the window's overlay markers.
   As built (0.4.26-WIP work, 2026-11-29): `PROTO` stays 1 and the peers' versions decide, as for the audio change (0.4.3) and the pictures (0.4.8): a hard protocol bump would refuse every older peer, which 37.9 wants served. `wire::multi_vfo(version)` is true from 0.4.26. To such a client the server starts its engine with the active VFO's name (`StartReq::vfo_name`, serde default empty), sends each VFO's data tagged (`Frame::DataVfo`, frame kind 9: the name, then the data as `Frame::Data`) and the other VFOs' decoder meters (`Msg::Meters`, when they change); the client turns them into `Event::Data { vfo: Some(name) }` and `Event::Meters`, so the DSC rows, HFDL channels, NAVTEX marks and the per-VFO FAX and Digital services work over the network as locally. The audio is the mix (one stream). An older client gets untagged data of the active VFO and no `Meters`, as before. With an older server the client drops `Command::SetMix` (the server would not know it), says once `Server 0.4.15: one VFO (the active one)` and the Network view's audio label adds `; server 0.4.15: one VFO`. Recording over the network stays the active VFO's (and its native recording is the audio as received: with other audible VFOs, the mix). The window: `Overlay::Spectrum::vfos` (`OverlayVfo { hz, lo, hi, name, active }`, serde default, not written when empty, so an older viewer sees nothing new) carries every enabled VFO with several; the egui viewer shades each channel, draws the other VFOs' dials thin and their names along the top. Tests: `remote::tests` sends a mix with a DSC VFO over loopback and gets its meters by name; `wire::tests::several_vfos_need_a_peer_that_knows_them`, the `DataVfo` round trip.
11. [x] 1.0-11 The Pi 3 budget (37.10) with four VFOs; README, HANDOVER, LESSONS; version 1.0.0.
   As built (0.4.27-b, 2026-11-29): the user asked for a beta under 0.4.x (`0.4.27-b`) for review and testing on real radios, not 1.0.0; so `version::MULTI_VFO_MIN_VERSION` stays `VERSION` (a literal "1.0.0" would make these builds open their own profiles read-only) and becomes "1.0.0" with the release. The load notice: adding or enabling a VFO (`[Add VFO]`, `[x]`, `Tune in a new VFO`) while the source runs and `EngineStats::load` is above 80 % shows `DSP load 85%: one more VFO may not keep up (Report: drops)` (`AppState::vfo_load_notice`, `VFO_LOAD_WARN`); a job's own VFO made at that load logs it instead (nobody may be at the radio). `examples/vfo_load.rs` measures the front end (decimation, FFT) and a processor per VFO on synthetic IQ for every prefix of a type list (default `Voice,DSC,HFDL,FAX`). On the development machine (i7-1165G7, one core, release build), 2 MHz: without decimation 1 VFO 16 %, 2 28 %, 3 38 %, 4 58 % of real time (Voice USB 16 to 21 %, DSC 12 to 16 %, FAX 19 %, HFDL about 1 % as its synthetic channels carry nothing); with decimation 8 (250 kHz) 10 %, 12 %, 12 %, 16 %. Each VFO's channelizer runs at the effective rate, so decimation is what makes four VFOs affordable. Not done here (no Pi and no radio on the development machine): the measurement on the Pi 3 with the RSPduo at 2 MHz, with and without the displays; the user's beta test covers it. The user's result (2026-12-07): four VFOs run on the Pi 3; at 2 MHz with DSC, NAVTEX, HFDL and FAX the FAX lost samples once and its picture was garbled (a second ShellSDR experimenting on the same Pi and a network client may have added to the load). HFDL is the heavy one: about 50 % of one core at 2 MHz; more than two HFDL VFOs are not advisable. `MULTI_VFO_MIN_VERSION` is fixed at "0.5.0" (it was this build's version, which made each newer build's files read-only for the builds between). README has the beta's section, LESSONS its entry, HANDOVER the resume point.

### 37.14 Decisions (user, 2026-11-29)
- Q1 Center changes: VFOs keep their absolute frequencies and go out of span when the center leaves them (37.2). Yes.
- Q2 The VFOs are blocks in the left panel, one group between Master and Bookmarks (37.3), not a list in one Radio module. With it: a folded module takes one line, `─[+] Bookmarks────`, for every module; a folded VFO's title shows whether it is enabled (`[x]` / `[ ]`, dim when disabled).
- Q3 New jobs start with `Center: [x]` on the bookmark's frequency (today's behavior). Yes.
- Q4 A job may have its own VFO, made for its run and removed afterwards; a VFO the user made is never removed by a job (37.7). Approved for 1.0.0.
- Q5 VFOs on the same output are mixed with their volumes (37.5). Yes.
- Q6 A click inside another VFO's passband tunes the active VFO (37.2). Yes.
- Q7 At most 4 VFOs (37.1).
- Q8 A job on a disabled VFO enables it for its run and disables it afterwards (37.7).

## 38. Version 0.4.16: one-line folded modules (DONE, CONFIRMED 2026-12-07)
User request (2026-11-29, decided with 37.14 Q2): a folded module in the left panel took two lines, its title in a frame and the frame's bottom; it now takes one, `─[+] Bookmarks [General]────`. Released ahead of 1.0.0 as step 1.0-1 (37.13).

- Every left-panel module (Source, Radio, Bookmarks, Schedule, Report, Bandplan): folded, it is its title line alone, drawn as a rule in the border style (focused: highlighted as the frame was), the title starting one column in (`─[+] ...`), the summary in brackets as before (6.2). No frame below; the next module starts on the next row.
- Unchanged: the `[+]` glyph (columns 1 to 3) folds and unfolds on a click, the title row focuses the module, `+` / `-` on the focused module, the persisted flags.
- As built: `ui::panel::COLLAPSED_HEIGHT` is 1; `ui::render::module_block` draws a folded module with the top border only and the title `─` + `[+] <title>`. Test: `ui::render::tests::a_folded_module_is_one_line`.

## 39. Version 0.4.29-b: the RTTY VFO type (DONE; messages 0.4.31-b; CONFIRMED 2026-12-07)
User request (2026-11-30): an RTTY decoder as another fully integrated VFO type, without external libraries, from fldigi 4.1.23 (`src/cw_rtty/rtty.cxx`) or sdroxide (`sdroxide-dsp/src/rtty.rs`), fldigi preferred. Its own type rather than modes of Digital (decided the same day): RSID covers only amateur RTTY (45.45/170, 50/170, 75/850, the ASCII 110/850 modes) and no commercial or utility station sends it, while a type of its own lets the user keep pairs of their own. Built in: 50/450 (DWD) and 75/850 (the military nets) among the common pairs; the user adds, keeps and removes pairs. Test recording: DWD Hamburg DDH7 on 7646 kHz, 50 Bd 450 Hz, 2026-11-30 09:53 UTC, a minimized baseband at 3906 Hz.

### 39.1 The decoder (`rtty::decoder`)
- fldigi's receiver, ported to channel IQ with the signal centred on DC: mark (-shift/2, the lower tone as ITU keys it and the weather, press and military services send it; `reverse` swaps, for the amateur sense, mark high) and space mixed to DC apart and low-pass filtered by fldigi's raised-cosine matched filter (cos² response out to 1.4 × the baud rate, fldigi's heuristic for the lowest error rate at -9 dB), here as its impulse response h(t) = B sinc(2Bt) / (1 - (2Bt)²) out to |2Bt| = 4 instead of fldigi's FFT filter.
- Each tone's envelope (fast attack, slow decay) and noise floor (fast down, slow up) at fldigi's time constants; the bit by fldigi's "optimal ATC" (each tone against its own level, so a selective fade of one tone does not decide the bit).
- Framing as fldigi: a bit buffer one symbol long finds the start bit's edge in its middle (within 3.5 % of a symbol), the five data bits are read at the bit centres, the character is kept only when its stop bit is a mark. Stop bits (1, 1.5, 2) matter only for sending: any is read.
- AFC as fldigi: the mark tone's phase step at the stop bit, smoothed, moves both tones (limit ± half the shift).
- Added: a signal-to-noise estimate for the squelch, the tones' power against two probes of the same filter just outside the signal (fldigi measures its noise on the waterfall between the tones, which a narrow shift does not leave free); the quieter probe is the noise, so a neighbour on one side does not shut the squelch. Characters below the squelch are dropped (default 5 dB, 0 = off).
- ITA2 / Baudot with the US figures (fldigi's table); unshift on space is a setting, off by default: DWD sends figures after a space without a new shift (`MO 30. 12Z` read as `QWZ` with it on).
- CR and LF are folded to line breaks (CR LF, CR CR LF and LF CR one break; a CR alone one; LF LF two).
- The channel rate: at least 64 samples a bit, and the tones, the probes and the AFC's room (`min_rate`); the processor rebuilds on another pair, the other settings change live (`update_settings`).
- Tried and not taken: sdroxide's `RttyRx` (integrate-and-dump filters, a bit clock, lock gating): a second port with more tuning constants, while fldigi's reads the DWD recording cleanly.

### 39.2 The type (`vfo::types::rtty`) and the pairs (`rtty::pairs`)
- Settings: `pair` (a choice, `50/450`; bookmark), `reverse` (bookmark), `afc`, `squelch_db`, `uos` (unshift on space; bookmark). The VFO sits on the centre between the tones; snap 10 Hz; bandwidth shift + 2 × baud.
- Built-in pairs: 45.45/170, 50/85, 50/170, 50/450, 50/850, 75/170, 75/850, 100/850. The user's pairs follow them in the Pair list and are kept in the profile (`rtty_pairs = ["110/850"]`). A pair from a bookmark that is in neither list is offered too, so the bookmark stays valid.
- The processor hands the app `DataItem::RttyText { text, afc_hz, snr_db, sync }` (with new text, and about twice a second without); over the network it is wire tag 7. A peer older than 0.4.29 cannot read it (as NAVTEX's tag 6 at 0.4.13).
- No audio; the native recording is the text (below), not a WAV.

### 39.3 The app and the view (`rtty_app`, `rtty::session`, `ui::rtty_view`)
- A text session per RTTY VFO (a VFO slot, as Digital): the lines (the last 50000), the receiver's last status, the characters counted.
- Recording (0.4.31, replaces the 0.4.29 `[Record]` text file): the type records all the time (`native_always_on`, as NAVTEX), so `[Record]` records the baseband only and a Tune only job records the text. Everything received goes into entries (`rtty::messages::Log`, one for every RTTY VFO, a NAVTEX `Framer` per VFO): a message from `ZCZC` to `NNNN` (incomplete when a new `ZCZC` or 30 s without characters ends it, or the VFO stops being RTTY), and the text between messages (the idle `RYRY`, `CQ DE ...`, unframed traffic; a run of under 20 letters or digits is dropped, as NAVTEX does). Each closed entry is a line of the day file `<Messages>/<YYYY-MM-DD>.ndjson` (0.4.33, as NAVTEX's: the local date of its start; `Messages` the `message_dir` setting, else the RTTY recordings folder): `{"v":1,"mode":"rtty","utc":"2026-11-30T06:00:12Z","end":"2026-11-30T06:12:40Z","khz":7646.0,"kind":"msg","id":"388","complete":true,"chars":412,"pair":"50/450","vfo":"Master","text":"..."}` (`kind` `text` has no `id` and `complete`; a played recording adds `file` and `time_source`; `text` a message's body without its `ZCZC` line and `NNNN`). `mode` keeps the lines apart from NAVTEX's in a shared folder: NAVTEX skips a line with a `mode`, RTTY takes only `rtty`. The list of a day is read back from its file; today's list follows it (0.4.35, as NAVTEX's): once a second the whole lines appended since the last read are taken, its own lines skipped, so what DSQrust or a second copy writes to the same folder shows; at midnight with no text it turns to the new day. 0.4.31 wrote a text file per entry in `rtty/<YYYY-MM-DD>/` (UTC); those are not read. During file playback the times are the file's. On quit the open entries are written.
- The view: the menu bar, the status line (pair, reverse, AFC offset, S/N meter, squelch open or shut, SYNC, UOS), a notice or the mode's line, then (0.4.31) Messages or Live (`v`). Messages: the day's entries (`06:00:12  Msg 388  ✓   7646.0  Master    FQEW77 EDZW 300600  WEATHER AND SEA BULLETIN ...`; `✓` closed by `NNNN`, `✗` cut off, `…` being received, a text titled by its `DE` call), up to a third of the height, a rule naming the selected entry, and its text below at full width; Tab moves the keys between the list and the text, Up / Down / PgUp / PgDn / Home / End move in the one with the keys (End in the list follows the newest; an entry being received is shown at its end); `p` / `n` the previous / next day; F2 saves the selected entry (0.4.33, as NAVTEX's: a prompt with `<Messages>/shellsdr-rtty_<YYYYMMDDTHHMMSS>Z_<kHz>_<id|DE call|text>.txt`; the file holds `RTTY 50/450, 7646.000 kHz, VFO Master`, `Message 388, 2026-11-30T06:00:12Z to 2026-11-30T06:12:40Z, complete`, the recording if any, a blank line and the text). Live: everything received since the VFO became RTTY (the last 50000 lines), the newest at the bottom, scrolled with the same keys, `c` clears it, F2 saves it. The keys `1Help 2Save 3Pair 4Rev 5AFC 6Add 7Sql- 8Sql+ 9Menu`; the F9 menu: Text (Messages / Live, Previous / Next day, Save, Follow, Clear the live text), Modem (Next / Previous pair, Reverse, AFC, Unshift on space, Squelch), Pairs (Add a pair..., Remove this pair), Help.
- Add a pair: a prompt `baud/shift` (baud 10 to 300, shift 20 to 1500 Hz); the pair joins the list and the VFO takes it. Remove: the VFO's pair leaves the list (a built-in one cannot); the VFO keeps it.
- The Report: `rtty.chars` (a file playback under `file.`, live also per station), shown on the Today page, per station and in the Markdown report when there are any. No silence warning (as NAVTEX). 0.4.31: `rtty.messages` (messages written) beside it.

### 39.4 Steps (test-first)
1. [x] `rtty::baudot`, `rtty::pairs`, `rtty::decoder`: every built-in pair, reverse, AFC from 40 Hz off, noise with the squelch, the matched filter.
2. [x] The DWD recording (`tests/rtty_dwd.rs`, ignored: needs the file): the broadcast reads as fldigi's, the other tone sense reads none of it; `examples/rtty_wav.rs` decodes any baseband WAV.
3. [x] `vfo::types::rtty`: the type, the processor from wideband IQ, the settings live and rebuilt, the wire.
4. [x] `rtty::session`, `rtty_app`, `ui::rtty_view`: lines, recording, keys, menu, pairs, the view; the Report.
5. [x] Docs, version 0.4.29-b.
6. [x] 0.4.31-b: `rtty::messages` (entries from the framer, the files and back, the days), the app and the view (Messages / Live, keys, F2), always recording, the Report's messages; the engine runs no processor for a VFO outside the received band (it decoded an alias: the user's VFO on 7290 kHz over a file at 7646 kHz printed garbage).
7. [x] 0.4.33-b (the user's review: the `rtty` subfolder, a day folder and a text file per entry deviated from NAVTEX's design): the day files `<YYYY-MM-DD>.ndjson` in the messages folder, `mode` on the line, F2 saves the selected entry by prompt.
8. [x] 0.4.35-b (the user's report: DSQrust's RTTY list did not show new entries until the day was opened again): today's list follows the day file as NAVTEX's does, here and in DSQrust 0.3.6.

## 40. Version 0.4.34-b: tuning as SDR++, the spectrum zoom, bookmark lines and list colors (DONE, CONFIRMED 2026-12-07)
(2026-12-07: the wheel over the spectrum will change with 59.5: the wheel moves the spectrum, Shift+wheel tunes the active VFO, and a third mode, Pan.)

### 40.1 Frequencies apply at once

- The center frequency (Global Controls) and a VFO's frequency tune as they are edited, as in SDR++: each `Up`/`Down`, digit typed, `z` or wheel notch on a digit applies at once. `ENTER` starts and ends the edit, `Esc` ends it (there is nothing pending to drop), a click elsewhere ends it. The digit cursor stays where the user left it across the retunes.
- How: the key and mouse handlers end with `AppState::apply_pending_freqs`, which applies a dirty center entry (`commit_center`) and a dirty VFO entry (`tune_active_to`, so a VFO edit follows the Center/Free mode as a click does: Center re-centers the source on the VFO, Free moves the source only when the channel leaves the span).
- In Center mode the active VFO always follows the center: a new center (typed, stepped or wheeled) puts the active VFO on it. Free mode keeps the VFO's frequency (spec 37.2).

### 40.2 The Step and the wheel over the spectrum

- Every VFO block has a `Step: [◂ 1 kHz ▸]` row after the type's own rows (Left/Right, the wheel or a click on an arrow step it through 1, 5, 10, 25, 50, 100, 250, 500 Hz, 1, 2.5, 5, 6.25, 8.33, 9, 10, 12.5, 25, 50, 100, 200 kHz).
- Voice keeps a step per mode, defaults SDR++'s (NFM 2.5 kHz, WFM 100 kHz, AM 1 kHz, DSB/USB/LSB 100 Hz, CW 10 Hz); a mode switched to brings its own step back. Every other type has one step (no subtypes), default 100 Hz.
- Stored in the VFO's per-type stash (`step_hz`, Voice `step_hz.<Mode>`), saved with the VFO in the profile; not a type setting, so neither bookmarks nor the DSP see it.
- The wheel over the spectrum or the waterfall moves the active VFO by its step, onto the step's grid (SDR++), per the Center/Free mode.
- Voice snaps clicks to its step (SDR++'s snap interval; the Voice `Snap` row is gone). The decoders keep their own channel grid for clicks (DSC 500 Hz, DRM 1 kHz, RTTY 10 Hz, ...).

### 40.3 The spectrum zoom

- `Ctrl`+wheel over the spectrum or the waterfall zooms in or out by 10% a notch (x1.1), from 100% (the whole span) to 10000%. The Spectrum title shows it after the dB range: `Spectrum  [-70..0 dB auto]  Zoom: 214%`.
- Zooming centers the view on the active VFO; the view then stays put while the VFO is in it, follows the VFO when it leaves, and never shows past the span's edges.
- The view is whole FFT bins (at least 16): `AppState::spectrum_window(n)` gives bins `a..b` and the center and span they cover, which the trace, the waterfall, the ruler, the VFO markers, the bookmark strip, the bandplan row and click-to-tune all use. Fewer bins than columns are stretched (each bin over its columns).
- The DC line stays on the source center; the zoomed ruler puts its ticks on round frequencies.
- A graphical viewer gets the zoomed bins and the zoomed span (its waterfall starts over at a new zoom).

### 40.4 Bookmarks in the spectrum

- Every bookmark on the strip has a dark grey dotted line (`┊`, #606060) down the spectrum plot at its frequency, under the DC and VFO lines.

### 40.5 List colors (as SDR++'s Bookmark Manager)

- A list can have a color: `[Color]` on the Manager page opens a palette (None, Red, Orange, Yellow, Green, Cyan, Blue, Purple, Pink, Brown, White). It is saved in the bookmarks file (`"color": "#50C050"`, left out when none; older versions ignore it) and shown as a swatch after the list's strip mark.
- `Colors: [Assigned]` / `[Theme]` on the Manager page (ENTER, Left/Right or a click): Assigned (the default) draws an on-air bookmark's strip label and tick in its list's color (the theme's text color when the list has none) and every off-air bookmark dark grey; Theme draws them in the theme's text and dim colors, as before. Saved in the profile (`list_colors`).

## 41. Version 0.4.36-b: the HFDL message list's KM column (DONE, CONFIRMED 2026-12-07)

User request (2026-12-01): a `KM` column in the HFDL message list, as DSQrust has.
- The value is the distance from the receiver to the position the message reports (`hfdl::msg::position`: performance or frequency data, else an ADS-C report; downlinks only), whole km; the receiver is the location at reception (`Msg::rx`), else the current one, as in the message details. Empty without a position or a location.
- The list (`ui::hfdl_view`): a `KM` column before SUBJECT, right-aligned, 5 wide; shown when the list is at least 57 columns wide (FLIGHT at 66 and up).
- Not in ShellSDR (DSQrust only): sorting by time or km.
- Tested: `ui::hfdl_view` column widths.

## 42. Version 0.4.37-b: the bookmark strip's rows stepper and longer names (DONE, CONFIRMED 2026-12-07)

User request (2026-12-03): bookmark names on the strip were cut at 20 characters; the strip's rows were set only on the Manager page.
- Strip labels are cut at 64 characters (`MAX_LABEL_CHARS`), or at the plot width, with `…`.
- The strip's top border has `Rows:[◂ n ▸]` two columns after the title's time (`render_strip_rows` in `ui::render`): a click on `◂` or `▸` steps the rows by one, the wheel over the stepper steps it too, clamped to 1..10; the same setting as the Manager page's `Strip rows` (`strip_rows`, saved in the profile). Left out when the border is too narrow for the title and the stepper.
- Tested: `ui::mouse` `the_strip_title_steps_its_rows`.

## 43. Version 0.4.38-b: the scheduler's Turn VFO off action (DONE, CONFIRMED 2026-12-07)

User request (2026-12-03): a Tune only job switches a disabled VFO on and leaves it on; only a Record job switches it off again, and holding the VFO with a Record job clashes with other Record jobs. A job that only switches its VFO off (user decisions: a third action; a VFO that records is left on).
- `JobAction::Off` (the editor's third Action row, `( ) Turn VFO off`, between Tune only and Record). It fires as a Tune only job does: once, in its start minute (stored as `0800-0801`), holding nothing (no slot, no overlap flag, no source ownership). It needs no bookmark: the job keeps none (empty `bookmark`, default `tuning`), its name is `Turn off`, its letter `O`. The editor disables Bookmark (`none: turns its VFO off`), Center (`not moved`), its `at` and tools, End (`none: turns off at Start`), the outputs, Mute and Then; it opens an edited one on the VFO row. `(own)` is not offered (an error if chosen).
- The planner (`schedule::planner`) emits `Effect::TurnOff(job)`; the glue (`sched_turn_off`) switches the VFO off and logs `Turned off <n> <VFO>`. It never moves the center (`sched_center_for` is None, no center hold), never starts the source, and does nothing while the VFO records (a job's or the user's) or is off already. Of several Tune only and Turn off jobs of a VFO in one minute the last in list order wins. Resuming (the scheduler switched on, a list activated) does not retune a VFO whose last scheduled event was a Turn off; `Then: Previous Tune` and the Then picker skip Turn off jobs.
- A Turn off job needs a 0.4.38 build: the schedule file's `min_version` becomes the multi-VFO one (`Job::needs_multi_vfo`).
- Tested: `schedule::planner` (fires once, a recording VFO left on, the last of a minute wins, not resumed, not a previous tune), `schedule::editor` (`turn_vfo_off_needs_no_bookmark_and_has_only_its_start`), `schedule::glue` (`a_turn_off_job_switches_its_vfo_off_unless_it_records`), `ui::mouse` (`a_turn_vfo_off_job_is_made_with_clicks`).

## 44. Version 0.4.39-b: DSP load (DONE, CONFIRMED 2026-12-07)

User report (2026-12-03): two HFDL VFOs and one AM Voice VFO hold the DSP thread at 95 to 99 % and drops are heard; a 2 MHz source loads it far more than the usual 0.25 MHz. Measured (`examples/vfo_load.rs`, development PC, one core): of the three, the AM chain at 2.4 MS/s took 22 % and each HFDL band about 4 % (its FFT channelizer was already cheap). The Voice chain's cost was its front end at the full rate: a sin and a cos per input sample in the NCO, and seven decimate-by-2 stages of 76 taps each.
- `dsp::channelizer`: only the last stage of the cascade is the full-band design (cutoff 0.45, transition 0.1 of its output rate). The earlier ones (`Decim2::keeping`) need only reject what would fold onto the final output's Nyquist band, from `in_rate/2 - out/2` up; they are designed for half that transition (the full width leaked -23 dB at the edge) and scaled to unity DC gain (their gains multiply). At 2.4 MS/s to 18 750 Hz the stages have 15, 15, 16, 17, 20, 30 and 76 taps; the folds are rejected as well as before (worst -48 dB in the test, the same as the old design's at that tone).
- `dsp::nco`: the oscillator is a phasor turned by one step per sample and set from the exact f64 phase every 256 samples (error under 1e-3 over 10 s at 2.4 MS/s).
- The engine (`dsp_loop`) runs every other VFO's chain (`process` and `take_data`) on a scoped thread of its own per block while the DSP thread runs the active one; their audio, data, meters and recording are handed on afterwards in panel order, as before. A chain that panics gives nothing for that block.
- Result (`vfo_load`, 2 MHz, no decimation, one core): Voice 11 %, DSC 4 %, HFDL 1.5 %, FAX 7 %, four VFOs 22 % (was 58 %); the AM chain alone 4.6 % at 2.4 MS/s (was 22 %). With the threads the DSP thread's load is the active VFO plus the front end, the others on other cores.
- Tested: `dsp::channelizer` (`a_wide_source_keeps_the_channel_flat_and_rejects_every_fold_cheaply`), `dsp::nco` (`the_phasor_stays_on_the_exact_oscillator_over_a_long_run`), the existing chain, minimizer and engine tests. Not tried here: a live source; the user's three-VFO case on their machine.
- 0.4.49-b (2026-12-06): `Decim2`'s filter sums `channelizer::dot` in eight independent sums, so the compiler vectorizes it (one running sum must add one tap at a time); four VFOs about 21 % instead of 23 % (`vfo_load`). The release profile (fat LTO, one codegen unit) already is the fastest; `target-cpu` x86-64-v2/v3 gave nothing measurable and is not set.

## 45. Version 0.4.40-b: the channel shaded with one VFO (DONE, CONFIRMED 2026-12-07)

User request (2026-12-03): with several VFOs the window shades each VFO's channel on the spectrum; with Master alone it shaded nothing, and how wide the filter is is worth seeing always.
- The spectrum overlay (`Overlay::Spectrum`'s `vfos`, drawn by `gui::paint`) is built by `ui::render::overlay_vfos`: the spectrum's VFOs as before when there are several, else the active VFO (when enabled) with its `channel_extent` and an empty name, so the window shades its channel and writes no name (the terminal's spectrum names VFOs only when there are several, spec 37.4). The terminal's spectrum is unchanged; a viewer of a sharing ShellSDR gets the overlay from it, so an older server still sends none with one VFO.
- Tested: `ui::render` (`a_window_shades_the_channel_of_master_alone_and_of_every_vfo`).

## 46. Version 0.4.41-b: bookmark lines in the window (DONE, CONFIRMED 2026-12-07)

User request (2026-12-03): in `--gui` the bookmarks' dotted lines down the spectrum (spec 40) are missing.
- The window paints its own spectrum over the cells (`Overlay::Spectrum`), so the terminal's `┊` lines were covered. The overlay now carries `bookmarks` (Hz, the strip's, as `SpectrumView::bookmarks`; omitted when empty, so an older viewer reads it as before), and `gui::paint` draws a dotted line in the terminal's grey (0x606060) at each one in span, under the DC line, the channels and the VFO markers. The VFO's own zoomed spectrum has none, as in the terminal. A window on an older server gets no lines.
- Tested: `ui::render` (`the_spectrum_draws_a_dotted_line_at_each_strip_bookmark` checks the overlay too), `remote::wire` (`several_vfos_need_a_peer_that_knows_them` round-trips it).

## 47. VFO types as loadable plugins (SPECIFIED 2026-12-10; IN PROGRESS for 0.7.0: step 1 DONE in 0.6.1-b, step 2 in 0.6.2-b, step 3 in 0.6.3-b, step 4 in 0.6.4-b)

User idea (2026-12-03): put a `.so` (a `.dll` on Windows) into a ShellSDR folder, and ShellSDR finds it, loads it and offers it as a VFO type. Specified on 2026-12-10 at the user's request ("specification only"); scheduled on 2026-12-10 as the feature of 0.7.0, built in betas `0.6.x-b` (each tagged `dev/v0.6.x-b`). The user's first plugin is a private decoder kept outside this repository (`../XMPP-HF`, its own specification): this section describes only what ShellSDR offers to any plugin. A demo plugin (`examples/plugins/tone`, and `beacon` in step 2) shows the interface to others. The SDK's licence (decided 2026-12-10): GPL-3.0-or-later, as ShellSDR.

### 47.1 What is ready

- A type is a `VfoType` (id, settings schema, bandwidth, snap, mode label, summary, `build_processor`) and its DSP a `VfoProcessor` (`process`, `take_data`, `meters`, `finish`, `update_settings`); the engine knows only these traits and finds a type by its id through `vfo::types::registry` / `lookup`.
- Settings are a JSON map described by a JSON `Schema` (serde); `ui::schema_form` draws the form from it, so a new type gets its settings UI without code.
- Bookmarks, the profile and scheduler jobs keep a type id and its JSON; settings of a type this build lacks are kept as they are (`normalized`).
- Libraries are opened at run time with `libloading` (`vfo/types/libs.rs`: `$SHELLSDR_LIB_DIR`, `<exe>/../lib/shellsdr`, the checkout's `assets/lib/<arch>`, `/usr/local/lib/shellsdr`, `/usr/lib/shellsdr`); a missing library makes a type `Availability::Unavailable` instead of stopping ShellSDR.
- Every VFO's processor runs on a thread of its own (0.4.39, spec 44), whatever its type.
- Channel extraction exists twice: `dsp::channelizer::Channelizer` (one channel, decimation by halving, the rate `source / 2^k` just above the target) and `dsp::band::Channelizer` (many channels from one forward FFT, a fixed output rate; HFDL and ALE pick their channels in the span with it).
- The decoder views share one shape (DSC, HFDL, NAVTEX, RTTY, ALE): a status line, tabs, a list and a detail, an F-key bar (`FKEYS`), an F9 menu bar (`MENUS`), the view's own letters ahead of the global ones (spec 62), a banner for alerts, the bell and desktop notifications, day files in a messages folder.
- The remote (spec 51) shares the terminal's cells and overlays (the spectrum, the pictures): a viewer draws what the sharing ShellSDR drew, so it needs no decoder code of its own.

### 47.2 What is missing

- The traits are Rust, and Rust has no stable binary interface: a `Box<dyn VfoProcessor>` from a `.so` is only safe when built with the same compiler and crates. A plugin needs a plain C interface.
- The output side is closed: `DataItem` is a fixed enum, and each type has its own app glue (`src/<type>_app.rs`: logs, day files, alerts), its own view (`src/ui/<type>_view.rs`) and Report handling (`report_app`). About a dozen files test for a type by its id (`app`, `engine_app`, `vfo_app`, `ui::render`, `ui::vfo_view`, `report_app`, `schedule::glue`, `schedule::editor`, `remote`).
- A plugin runs in ShellSDR's process: its crash stops ShellSDR, and its `process` is called from the per-VFO threads, so it must not share state between instances without locking.

### 47.3 Decisions

- **C ABI, Rust SDK.** The interface is plain C (`shellsdr_plugin.h`): any language can build a plugin. Rust plugins use the SDK crate (`plugin-sdk/`, 47.13), which turns it into safe traits; a plugin is a `cdylib` giving `lib<name>.so` (Linux) or `<name>.dll` (Windows).
- **In process.** A plugin is loaded into ShellSDR's process: no copies of the samples, no latency. Every call carries data as plain buffers and JSON, so a later version can run a plugin in a helper process over a pipe and shared memory without changing the plugin's side (47.14).
- **ShellSDR decimates.** A plugin asks for the channels it wants (where, how wide, at what rate) and gets them already cut out and decimated (47.6). Reasons: the two channelizers are tuned and measured on the Pi (spec 44, 60.3); the band channelizer serves many channels from one FFT, which a plugin doing its own would not share; the minimized baseband, the CPU budget and the DSP load figures stay in one place; a plugin is smaller and has no FFT code. A plugin that needs the raw band (its own channelizer, a wideband detector) asks for it (`wideband`), and the load figures charge it.
- **Two halves.** A plugin has a DSP half (`proc`: one per VFO, on that VFO's thread, as `VfoProcessor`) and a service half (`svc`: one per type, on the UI thread, as `hfdl::service` or `ale::service`): several VFOs of the type feed one service, one list and one set of day files, as DSC, HFDL and ALE do.
- **ShellSDR draws; the plugin describes.** The service does not draw. It gives a *view model* (tabs, tables, text, details, pictures, plots, the F-key bar, menus, letters, a status line, a banner) and takes *commands* (a key, an F-key, a menu item, a click on a row, a tab, a picture or a plot). ShellSDR draws the model with its own widgets in the terminal and the window, with the theme, the mouse targets, the scrollbars, Help and the remote, as it draws its built-in views. A plugin cannot draw outside its view, and it looks and behaves like the built-in types.
- **Records are ShellSDR's.** Most decoders are message based. A plugin may hand its records to ShellSDR (a `records` tab, 47.8): ShellSDR then keeps the day files (`<YYYY-MM-DD>.ndjson` in the type's messages folder; ShellSDR puts `"v"`, `"mode"` (the id in lower case) and `"utc"` first in each line, as RTTY's and ALE's lines start), the list, follow and hold, search, the filters on declared fields, other days, watch and the Report counts. A plugin with richer needs keeps its own tables (`table` tabs) and still writes through ShellSDR's file writer.

### 47.4 Architecture

```
           ┌──────────────── ShellSDR ─────────────────────────────────────────┐
 source ─▶ │ engine ─▶ channelizers (47.6) ─▶ VFO thread ──▶ proc_process()    │
           │                                     │   audio ─▶ mixer, WAV       │
           │                                     │   frames (47.7) ─┐          │
           │                                     ▼                  │          │
           │                      UI thread: svc_input() ◀──────────┘          │
           │                                 svc_tick(), svc_view(), svc_command()
           │       view model ─▶ generic view (terminal, window, remote cells) │
           │       keys, clicks ─▶ commands ─▶ svc_command() ─▶ effects        │
           │       host services: files, Report, notify, bell, clock, location │
           └────────────────────────────────────────────────────────────────────┘
```

- `vfo::types::plugin` wraps a loaded plugin as a `VfoType` (its description, `normalize`, `facts`) and its `proc` as a `VfoProcessor`: the engine, bookmarks, the profile, the scheduler and the type picker see an ordinary type.
- `plugin_app` (the app glue) owns each loaded plugin's service: created when a VFO of the type is enabled or has been active (as `sync_ale` keeps the ALE service), dropped at exit. It routes the processors' frames to the service, ticks it, asks for the view model when it changed, turns keys and clicks into commands and carries out the effects.
- `ui::plugin_view` draws a view model; `ui::plugin_page` is not needed (a plugin has no module page in v1).
- The registry lists built-in types first, then plugins by id. A plugin whose id clashes with a built-in or an earlier plugin is skipped with a warning.

### 47.5 Finding and loading

- Folders: a `plugins/` subfolder of each library folder (`$SHELLSDR_LIB_DIR/plugins`, `<exe>/../lib/shellsdr/plugins`, `~/.local/lib/shellsdr/plugins`, `/usr/local/lib/shellsdr/plugins`, `/usr/lib/shellsdr/plugins`; on Windows `<exe>\plugins` and `%APPDATA%\ShellSDR\plugins`). Not `/usr/share` (architecture independent data) and not the library folder itself, where helper libraries such as libfax live.
- A file is a plugin only if it exports `shellsdr_plugin_v1`; anything else is ignored. Files are read once at start; a new plugin needs a restart.
- The plugin states the ABI it was built for (`abi_major`, `abi_minor`). ShellSDR loads a plugin whose major equals its own and whose minor is not newer; any other is listed as unavailable with the reason (`built for plugin ABI 2.0, this ShellSDR has 1.3`).
- A plugin's VFOs, bookmarks and jobs keep their settings when the plugin is missing: the VFO says `Type BEACON not available: plugin not found` (its id), as a missing library does now.
- Help (`?`) gets a `Plugins` section: each plugin's name, id, version, author, file and state (loaded, or why not). `shellsdr --plugins` prints the same and exits.
- Plugins are native code with the user's rights. ShellSDR loads only from the folders above, never downloads one and says so in the README.

### 47.6 Input: the channels a plugin asks for

- After `normalize`, ShellSDR calls `plan(settings, vfo_hz, center_hz, source_rate_hz, band_hz)` whenever the VFO is built or retuned, or the center moves. The plugin answers what it wants:

```json
{
  "channels": [
    { "key": "2668.5", "hz": 2670300, "rate_hz": 9600, "min_rate_hz": 7200,
      "max_rate_hz": 16000, "bandwidth_hz": 3000, "exact": false }
  ],
  "wideband": false,
  "audio": false
}
```

  - `hz`: the channel's center (absolute; for a USB channel the dial plus the tones' center). `key`: the plugin's own name for it, given back with every block. One channel at the VFO is the common case (`hz` = the VFO's frequency plus an offset).
  - `rate_hz`: wanted; `min_rate_hz` / `max_rate_hz`: what the plugin accepts. ShellSDR grants a rate in that range: the single-channel decimator gives `source / 2^k`, the band channelizer its fixed rate. With `"exact": true` ShellSDR adds a rational resampler to give exactly `rate_hz` (costs a little more CPU).
  - Channels outside the span (90 % of the band, as HFDL and ALE) are not granted; more than 64 channels are not granted (`64 of 71 channels: ...`, as ALE's limit). The grant lists what was given and why the rest was not.
  - `wideband: true`: the whole band at the source rate instead of channels (the plugin channelizes itself). Shown in the VFO block as `wideband` and counted in the DSP load.
  - `audio: true`: the plugin's proc returns 48 kHz audio (a demodulator, or a decoder you can listen to): the Audio and Mute rows and WAV recording appear.
- ShellSDR builds the extraction: one decimating channelizer per channel for up to 4 channels, the band channelizer above that (the switch measured when the work is done, spec 44). The grant goes to `proc_create`; a retune that changes the grant rebuilds the proc (`proc_finish` first), one that does not keeps it.
- Each `proc_process` call carries one block per granted channel, all covering the same time span:

```c
typedef struct {
    const char *key;        /* the channel's key from the plan */
    double hz;              /* its center now (absolute) */
    double rate_hz;         /* the granted rate */
    const ssdr_cf32 *iq;    /* complex samples, DC at `hz` */
    size_t n;
    double t0;              /* UTC seconds of the first sample (47.10) */
    uint32_t flags;         /* SSDR_GAP: samples were lost before this block */
} ssdr_block;
```

- `SSDR_GAP` tells the plugin to resynchronize instead of joining across a hole (the source's drops; spec 59.10 has the same need for FAX).

### 47.7 Output of the DSP half

- `proc_process` returns 48 kHz mono audio when the plan asked for audio (empty otherwise). The level, AGC and decoder meters come from `proc_meters` (`level_db`, `agc_gain_db` or none, `decoder_level` 0..1 or none, `decoding`).
- `proc_take` returns frames decoded since the last call. A frame has a kind, an id and bytes:
  - `SSDR_FRAME_DATA`: opaque bytes for the plugin's own service (a burst's bits, a decoded frame); ShellSDR passes them to `svc_input` on the UI thread, tagged with the VFO (index, name, frequency) and the time.
  - `SSDR_FRAME_PLOT`: a row for a plot the description declares (47.9): `n` floats (dB) over a frequency or time axis, e.g. a channel's spectrum. ShellSDR feeds it straight to the plot's spectrum and waterfall without a trip through the service.
  - `SSDR_FRAME_STATUS`: the channels' live states (JSON: key, state `idle|sync|data|gap`, level, SNR), about twice a second, for the channels box (as HFDL's and ALE's).
- The channel IQ for the zoomed channel view comes from ShellSDR (it has the channel): a plugin does not hand it back.

### 47.8 The view model

The service's `svc_view(rev, viewport)` returns the model when its revision is newer than `rev` (else nothing). JSON; every widget has a stable `id` the commands name.

```json
{
  "rev": 42,
  "status": "3 channels  12 bursts  last 13:02:11",
  "banner": { "text": "WATCHED  X12 heard on 2668.5", "level": "alert" },
  "tabs": [
    { "id": "msgs", "title": "Messages", "kind": "records", "columns": "msg" },
    { "id": "links", "title": "Links", "kind": "table",
      "columns": [ { "id": "from", "title": "From", "width": 10 },
                   { "id": "n", "title": "N", "width": 5, "align": "right" } ],
      "rows": { "total": 37, "first": 0,
                "items": [ { "key": "X12>X7", "cells": ["X12", "14"] } ] } },
    { "id": "chan", "title": "Channels", "kind": "channels" },
    { "id": "pic", "title": "Picture", "kind": "picture", "picture": "p1" },
    { "id": "spec", "title": "Spectrum", "kind": "plot", "plot": "chan" }
  ],
  "tab": "msgs",
  "detail": { "title": "13:02:11  X12 to X7", "lines": [ ["From", "X12"], ["Text", "..."] ] },
  "fkeys": [ [1, "Help", "help"], [3, "View", "next_tab"], [4, "Watch", "watch"], [9, "Menu", "menu"] ],
  "menus": [ { "title": "View", "items": [ { "label": "Messages", "key": "", "cmd": "tab:msgs" } ] } ],
  "letters": [ ["f", "follow"], ["w", "watch"] ],
  "help": [ ["F4", "Watch / unwatch the selected address"] ]
}
```

- Tab kinds:
  - `records`: ShellSDR's own list of the type's records (47.3): the columns (`msg`) come from the description's record layout (key, title, width, alignment, the JSON field), the detail from the record's fields in the declared order, or from the service (`detail` in the model, when the plugin wants its own wording). ShellSDR does follow and hold, the cursor, search (F7 `/`), filters on declared fields, other days, and the day files.
  - `table`: the plugin's rows. Virtualized: `viewport` says which rows are visible (`first`, `count` per table) and the model carries only those, with the total for the scrollbar. Rows have stable keys; the cursor is ShellSDR's (it keeps the key across updates), the commands name the key.
  - `text`: lines of text (live text as RTTY's, a log), scrolled by ShellSDR, a tail that follows.
  - `channels`: the channels box from `SSDR_FRAME_STATUS` (no model data needed).
  - `picture`: one of the type's pictures (47.9), with ShellSDR's picture view (Pixels/Blocks, scroll, save PNG).
  - `plot`: one of the declared plots (47.9), as the zoomed view of a Voice VFO: a spectrum, a waterfall under it, markers.
- `detail` is shown beside or under the list as the built-in views do (by the window's size); F6 toggles it as in HFDL.
- `banner`: one line over the view (`info`, `alert`); with `alert` ShellSDR also rings the bell and sends a desktop notification when the type's settings allow (the Alerts settings every decoder has: `Bell`, `Notify`).
- ShellSDR asks for the model only while the view is on screen (or shared), at most at the UI's frame rate.

### 47.9 Pictures and plots

- A picture is declared by the service at run time (`host->picture_begin(id, width, format, title)`, `picture_rows(id, rows, count)`, `picture_end(id)`; formats `gray8` and `rgb24`). ShellSDR keeps it, draws it in the terminal as blocks or pixels and in the window as an image overlay (as FAX and Digital), saves it as PNG in the type's pictures folder (the native recording of a picture type) and shares it over the remote.
- A plot is declared in the description: `{ "id": "chan", "source": "channel" | "audio" | "plugin", "channel": "<key>", "span_hz": ..., "db": [-120, 0], "markers": true }`.
  - `channel`: ShellSDR draws the granted channel's spectrum and waterfall itself (as the Voice zoom view), from the IQ it already has.
  - `audio`: the spectrum of the plugin's audio (as the Voice view's audio spectrum).
  - `plugin`: the rows the proc sends as `SSDR_FRAME_PLOT` (a decoder's own picture of a signal: an eye, a constellation as a heat map, a tone grid).
- Markers come in the view model (`"markers": { "chan": [ { "id": "n1", "hz": 1200, "width_hz": 50, "label": "notch", "drag": true } ] }`). A click on a plot sends `plot_click` with the frequency (or the x value) and the row's time; a marker the plugin made draggable sends `marker_moved` (the Voice notches' behavior).

### 47.10 Commands, effects and the host

- Commands go to `svc_command(json)`: `{ "cmd": "<id>", "tab": "msgs", "row": "<key>", "record": "<record id>", "x": ..., "text": "..." }`. Sources: an F-key or menu item (its `cmd`), a declared letter, Enter on a row (`enter`), a click on a row (`select`; a second click `activate`), a tab click (`tab:<id>`, handled by ShellSDR), a plot click, a prompt's answer.
- Keys ShellSDR keeps: Tab / Shift+Tab (focus), arrows, PgUp/PgDn, Home/End in lists and tables, F1 (Help: the plugin's `help` rows appear in a section of its own), F9 (the menu bar from `menus`), F7 `/` on a `records` tab (search), Esc (to the plugin first; when it does not take it, ShellSDR closes the detail, clears the search, leaves the view). The view's letters come before the global ones (spec 62), as the built-in views'.
- Effects (the answer of `svc_command`, JSON list): `tune` (`hz`, and the type's settings, as a bookmark tunes: the active VFO), `notice` (the status bar notice), `prompt` (a text input with a title; the answer comes back as `{cmd, text}`), `choose` (a list popup), `file` (the file browser for a file or folder), `copy` (to the clipboard: the remote's and the terminal's), `bookmark` (opens the bookmark editor filled in), `redraw`.
- Host services (the `ssdr_host` table, valid while the plugin is loaded; callable from the service's calls on the UI thread, `log` from any thread):
  - `append_line(file, line)`: a line to a file in the type's messages folder, written on ShellSDR's writer thread (the order kept, the day file shared with other programs as DSC's and ALE's).
  - `emit_record(json)`: a record for a `records` tab (ShellSDR writes it to today's day file and lists it).
  - `report(level, text)` and `count(counter, n)`: the Report's event log and the type's counters (the Report shows a section per plugin type: its counters by hour, as the decoders' message counts).
  - `notify(title, body, urgent)`, `bell()`.
  - `clock()`: the time to stamp records with. In playback it is the recording's time (from its name or ICMT, spec 7.2), not the wall clock, so records from a file get the file's times (the rule every built-in decoder follows); `t0` of each block is on the same clock.
  - `location()`: the user's position (the DSC, HFDL and NAVTEX settings' location), or none.
  - `dirs()`: the type's folders: messages, pictures, its own data (`~/ShellSDR/plugins/<id>/`, for lists and caches), and the configuration file `<config>/plugins/<id>.json` the service may keep its preferences in.
- A plugin's settings for a VFO are its schema's JSON, as any type's (bookmarks, jobs, the profile). Preferences of the whole type (lists, alerts) are the service's, in its configuration file, edited through its own menus and prompts.

### 47.11 Scheduler, status page, remote

- The scheduler needs nothing new: a job's bookmark carries the plugin's type id and settings, as any type's. A job whose plugin is missing waits with `Type not available`.
- The status page (spec 49) shows a plugin VFO's mode label, meters and the type's counters.
- The remote shares cells and overlays, so a viewer sees and works a plugin's view without the plugin: its keys and clicks go to the sharing ShellSDR as they do now.

### 47.12 Threads, memory and failures

- `proc_*` calls for one proc come from its VFO's thread, one at a time; different procs (two VFOs of the type) run at the same time on different threads: a plugin keeps no shared mutable state without locking. `svc_*` calls come from the UI thread only. The `host` functions are called only from within `svc_*` calls (except `log`).
- Strings and buffers ShellSDR passes are borrowed for the call. Strings a plugin returns are freed by the plugin (`free_str`, `free_frames`).
- A call must return quickly: `proc_process` within its block's duration (the DSP load meter shows the type's share), `svc_*` within a few milliseconds (long work goes to the plugin's own threads; it tells ShellSDR with `host->wake()`, which asks for the model again).
- A plugin must not unwind or throw across the interface: the SDK catches Rust panics at every entry point. A failure (a null result where one is required, an error code, a caught panic) disables the plugin for the rest of the run: its VFOs fall silent with `Plugin <id> failed: <reason>`, a Report event and a notice; ShellSDR keeps running. A crash inside the plugin (a segfault) still stops ShellSDR: out-of-process plugins (47.3) are the answer if that matters.

### 47.13 The SDK and the tools

- `plugin-sdk/` in this repository: `shellsdr_plugin.h` (the C interface, the source of truth), and the Rust crate `shellsdr-plugin` (safe traits `Plugin`, `Proc`, `Service`; types for the plan, grant, frames, view model, commands and effects with serde; `export_plugin!(MyPlugin)` writes the C entry points with panic guards).
- `examples/plugins/`: small plugins built in CI and used by the tests: `tone` (a demodulator: audio, a plot), `beacon` (a decoder: records, a `records` tab, F-keys, a watch).
- `shellsdr plugin-run <file> --iq <baseband.wav> --vfo <Hz> [--settings <json>]`: runs a plugin headless on a recording (the plan, the grant, the proc, the service), prints the records and the final view model, and the CPU time per second of signal. For a plugin's own tests and CI.
- The SDK's licence is a decision for the user when the work starts: ShellSDR is GPL-3.0-or-later, and a plugin loaded into it is usually seen as part of one combined work, so a plugin given to others would be GPL too, whatever the SDK's licence. A plugin kept for one's own use has no such duty.

### 47.14 Later

- Out-of-process plugins: the same calls over a pipe with the samples in shared memory; a crash ends only the helper, which ShellSDR restarts.
- Plugin-defined module pages (a page in the Work Area as Bookmarks' Manager), panel rows of its own, a plugin type in the Bookmarks quick filters.
- A Windows build (spec 50) brings the `.dll` loader into use.

### 47.15 C interface (ABI 1.0, draft; 1.1 in 47.21)

```c
/* shellsdr_plugin.h, plugin ABI 1.0 (as built in 0.6.1-b; the file in
   plugin-sdk/include/ is the source of truth and has the comments) */
#include <stddef.h>
#include <stdint.h>

#define SSDR_ABI_MAJOR 1
#define SSDR_ABI_MINOR 0
#define SSDR_ERROR ((size_t)-1)   /* proc_process's failure (0.6.1-b) */

typedef struct { float re, im; } ssdr_cf32;

enum { SSDR_GAP = 1 };
enum ssdr_frame_kind { SSDR_FRAME_DATA = 0, SSDR_FRAME_PLOT = 1, SSDR_FRAME_STATUS = 2 };

typedef struct {
    const char *key; double hz; double rate_hz;
    const ssdr_cf32 *iq; size_t n; double t0; uint32_t flags;
} ssdr_block;

typedef struct {
    uint32_t kind; const char *id;       /* plot id for PLOT */
    const uint8_t *data; size_t len;     /* bytes; PLOT: float dB values */
    double t;                            /* UTC seconds it refers to */
} ssdr_frame;

typedef struct {
    float level_db;
    float agc_gain_db;     /* NaN: no AGC */
    float decoder_level;   /* 0..1, or -1: no decoder */
    int   decoding;
} ssdr_meters;

typedef struct ssdr_proc ssdr_proc;
typedef struct ssdr_svc ssdr_svc;

typedef struct {
    uint32_t abi_major, abi_minor;
    void *ctx;
    void   (*log)(void *ctx, int level, const char *text);
    void   (*report)(void *ctx, int level, const char *text);
    void   (*count)(void *ctx, const char *counter, int64_t n);
    void   (*notify)(void *ctx, const char *title, const char *body, int urgent);
    void   (*bell)(void *ctx);
    void   (*wake)(void *ctx);
    int    (*append_line)(void *ctx, const char *file, const char *line);
    int    (*emit_record)(void *ctx, const char *record_json);
    double (*clock)(void *ctx);
    char  *(*location)(void *ctx);   /* JSON {lat, lon} or NULL; free with host_free */
    char  *(*dirs)(void *ctx);       /* JSON; free with host_free */
    void   (*host_free)(void *ctx, char *s);
    int    (*picture_begin)(void *ctx, const char *id, uint32_t width, const char *format, const char *title);
    int    (*picture_rows)(void *ctx, const char *id, const uint8_t *rows, size_t count);
    int    (*picture_end)(void *ctx, const char *id);
} ssdr_host;

typedef struct {
    uint32_t abi_major, abi_minor;
    const char *id;            /* the persisted type id, e.g. "BEACON" */
    const char *describe;      /* JSON: name, version, author, url, schema, defaults,
                                  token, native ("audio"|"records"|"picture"|"text"),
                                  record layout, plots, help */

    /* the type (any thread, no state) */
    char *(*normalize)(const char *settings, const char *changed_key);
    char *(*facts)(const char *settings);  /* JSON: bandwidth_hz, snap_hz, mode_label,
                                              summary, min_baseband_hz, native_always_on */
    char *(*plan)(const char *settings, double vfo_hz, double center_hz,
                  double source_rate_hz, double band_hz);

    /* the DSP half: one per VFO, on its thread */
    ssdr_proc *(*proc_create)(const char *settings, const char *grant);
    int    (*proc_update)(ssdr_proc *, const char *settings);   /* 1 taken, 0 rebuild */
    size_t (*proc_process)(ssdr_proc *, const ssdr_block *blocks, size_t nblocks,
                           float *audio, size_t audio_cap);
    size_t (*proc_take)(ssdr_proc *, const ssdr_frame **frames); /* valid until free_frames */
    void   (*free_frames)(ssdr_proc *);
    void   (*proc_meters)(const ssdr_proc *, ssdr_meters *out);
    void   (*proc_finish)(ssdr_proc *);
    void   (*proc_destroy)(ssdr_proc *);

    /* the service half: one per type, on the UI thread */
    ssdr_svc *(*svc_create)(const ssdr_host *host);
    void  (*svc_input)(ssdr_svc *, const char *vfo, const ssdr_frame *frame); /* vfo: JSON */
    void  (*svc_tick)(ssdr_svc *);
    char *(*svc_view)(ssdr_svc *, uint64_t have_rev, const char *viewport); /* NULL: unchanged */
    char *(*svc_command)(ssdr_svc *, const char *command);  /* effects JSON or NULL */
    void  (*svc_destroy)(ssdr_svc *);

    void  (*free_str)(char *);
    char *(*last_error)(void);  /* the calling thread's last failure, or NULL (0.6.1-b) */
} ssdr_plugin;

/* the one exported symbol */
const ssdr_plugin *shellsdr_plugin_v1(void);
```

### 47.16 Steps (each a beta `0.6.x-b` for the user's review, after 0.6.0)

1. [x] The interface and the loader: `shellsdr_plugin.h`, `vfo::types::plugin` (the `VfoType` and `VfoProcessor` wrappers), the folders, the ABI check, the registry merge, Help's `Plugins` and `--plugins`; the plan and the grant with ShellSDR's channelizers (47.6), the blocks with `t0` and `SSDR_GAP`; audio, meters; the SDK crate with `export_plugin!`; `examples/plugins/tone`; `plugin-run`. Tests: a plugin built in the test run is found, loaded, refused for a wrong ABI, survives a panic. **Done in 0.6.1-b (47.17).**
2. [x] The service and the view model: `plugin_app`, `ui::plugin_view` (tabs, status, banner, detail, F-keys, menus, letters, Help rows), `records` tabs with the day files, follow, search, filters, other days; commands and effects; the host services; the Report section; `examples/plugins/beacon`. **Done in 0.6.2-b (47.18).**
3. [x] `table` and `text` tabs (virtualized), the channels box, plots (`channel`, `audio`, `plugin`) with markers, pictures; the status page. **Done in 0.6.3-b (47.19).**
4. [x] The `.dll` loader and the Windows folders (with spec 50), the README's plugin chapter, VERSION_HISTORY, LESSONS. **Done in 0.6.4-b (47.20).**

### 47.17 Step 1 as built (0.6.1-b, 2026-12-10)

- **The ABI** (`plugin-sdk/include/shellsdr_plugin.h`, mirrored in `shellsdr_plugin::ffi`) is 47.15 with two additions: `last_error` (the calling thread's reason for the last failure, freed with `free_str`; the reason in `Plugin X failed: proc_process: panic: index out of bounds at src/lib.rs:84`) and `SSDR_ERROR`, what `proc_process` returns on a failure. `proc_update`, `proc_take`, `free_frames` and all `svc_*` may be NULL (a demodulator has no service). A test compiles a C plugin from the header and compares the sizes and offsets C sees with the Rust mirror.
- **The SDK** (`plugin-sdk/`, crate `shellsdr-plugin` 1.0.0, a workspace of its own): the types of 47.6 to 47.7 with serde (`Describe`, `Facts`, `Tuning`, `Plan`, `ChannelWant`, `Grant`, `Block`, `Meters`, `Frame`), the traits `Plugin` (type functions without `self`) and `Proc`, and `export_plugin!`, which writes `shellsdr_plugin_v1` and wraps every entry point in a panic guard; the plugin's own panic hook keeps the message instead of printing it over the screen. `export_plugin!` refuses to compile with `panic = "abort"`. The `Service` trait comes in step 2 (the table's `svc_*` are NULL until then).
- **The examples** are a workspace of their own (`examples/plugins/`), because ShellSDR's release profile aborts on a panic and a plugin must unwind: `tone` (a CW receiver: one exact 12 kHz channel at the VFO, a 127-tap filter, the carrier moved to the pitch, a simple AGC, 48 kHz audio) and `faulty` (a test plugin failing where its `fail` setting says: `create`, `process`, `plan`).
- **Loading** (`vfo::types::plugin::loader`): the folders of 47.5 (`plugins/` in `$SHELLSDR_LIB_DIR`, `<exe>/../lib/shellsdr`, `~/.local/lib/shellsdr`, `/usr/local/lib/shellsdr`, `/usr/lib/shellsdr`), files with the platform's library extension in name order, read once at the registry's first use. Refused with the reason: a file that cannot be loaded, another ABI major or a newer minor (the id is not read then: the table's layout may differ), an invalid description or schema, a missing required function, an id of a built-in type or of an earlier plugin. Unit tests of the crate see no plugins; `plugin::load_from` loads a given folder (the integration tests).
- **The type** (`PluginType`, leaked for the run): the schema from the description, `normalize` through the plugin after the schema's defaults, the facts cached per settings (the UI asks every frame), `native` `audio` plays (or `plays_audio`). A failure anywhere sets the type `Unavailable` (`plugin TONE failed: ...`) for the run; its VFOs build a silent processor.
- **The grant** (`plugin::grant`): channels inside 90 % of the band, at most 64; the rate is the halving `source / 2^k` inside the accepted range nearest the wish, or the wish itself through a rational resampler (two real `dsp::resampler::Resampler`s) from the lowest halving above it when `exact` or when no halving lands in the range. Each channel has its own oscillator and halving channelizer (`dsp::channelizer`). The band channelizer (`dsp::band`) is not used yet: its fixed ±1.35 kHz filter suits HFDL and ALE, not a general channel; the switch for many channels comes with a measurement (step 3).
- **The processor** (`PluginProcessor`): one `proc_process` per engine block with a block per channel (or the whole band, key `wideband`), audio returned only when the plan asked for it, the first channel's IQ for the zoomed view. `proc_take` is called and the frames dropped until step 2 routes them.
- **The engine** gives every processor two new calls (default no-ops for the built-ins): `mark(utc, gap)` before each block (UTC of its first sample: the file's base time from its name or time stamp plus the position in playback, the wall clock less the block's length live; `gap` after an overflow or a seek), and `retune(vfo, center)` when the VFO or the band's center moves: a plugin whose new grant has the same keys and rates moves its oscillators and keeps its proc; any other processor is flushed and rebuilt as before.
- **`--plugins`** prints each file (id, version, author, state, name, path), or the folders searched when there is none. **`shellsdr plugin-run <file> --iq <wav> --vfo <Hz> [--center <Hz>] [--settings <json>] [--audio <wav>]`** loads the one file, plays the recording through it at full speed on the recording's clock and prints the settings, the grant, the seconds, audio samples, frames, level and CPU per second of signal; exit status 1 when the plugin failed. **Help** ends with a `Plugins` section (id, version and state; name; file).
- **The view** of a plugin VFO is a note with the plugin's name, version and file until the view model (step 2).
- Not yet (step 2): the Report event and the status bar notice when a plugin fails (the VFO's view says it now).
- Tests: `tests/plugins.rs` builds the examples (`target/plugins`) and the C plugin, loads them from `target/plugins/test-run/plugins`, and checks the states and reasons, the registry order, a carrier heard at the pitch, a retune that keeps the proc, `t0` and `SSDR_GAP` reaching a C plugin, the failures, and `plugin-run`; `plugin::grant` has the rate and span rules, `engine` the retune-or-rebuild rule. `tone` measures 4 % of a PC core per VFO in a debug ShellSDR at 96 kHz.

### 47.18 Step 2 as built (0.6.2-b, 2026-12-10)

- **The ABI** stays 1.0. One rule is added to the header: after a service call that returns nothing (`svc_input`, `svc_tick`) or may return NULL without failing (`svc_view` unchanged, `svc_command` without effects), a `last_error` that is not NULL is a failure; so every call clears the calling thread's error first (the SDK's guard does). The picture functions of the host table are NULL until step 3.
- **The SDK** adds `view` (the model of 47.8 with serde: `View`, `Banner` with `Level` `info` / `alert`, `Tab` with `TabKind` `records` / `table` / `text` / `channels` / `picture` / `plot`, `Detail`, `Menu`, `MenuItem` with an on/off state, `Viewport`, `Command`, `Effect`), `host` (`Host`, a wrapper of the table: `log`, `report`, `count`, `notify`, `bell`, `append_line`, `emit_record`, `clock`, `location`, `dirs`; `Waker`, the one handle for the plugin's own threads; `Dirs`, `VfoInfo`), the trait `Service` (`input`, `tick`, `view`, `command`) with `Plugin::Service` and `create_service`, `NoService` for a demodulator (its `svc_*` stay NULL), and `Describe::records`: `RecordLayout` (columns with field, title, width, right alignment; the detail's fields with labels; the fields to filter on). The SDK keeps the view's revision: it serializes the view and gives NULL when it is the same as the last one ShellSDR has.
- **Differences from 47.8 / 47.10:** the type's Help rows are in its description (`help`), not in the model; a command carries the selected record itself (the whole JSON line), not a record id, and no `row` or `x` yet (tables and plots come with step 3); the effects `choose`, `file` and `bookmark` answer `effect X is not supported yet` as a notice; `append_line` and `emit_record` write on the UI thread (small appends; a writer thread if a plugin needs one).
- **The host side** (`vfo::types::plugin::service`): `PluginService` owns the host table and its context (the clock, the location, the folders, and what the plugin asked: Report lines, counts, notifications, the bell, records written, write errors), calls `svc_*`, parses the view (kept when unchanged) and the effects. `emit_record` writes `{"v":1,"mode":"<id lowercase>","utc":"YYYY-MM-DDTHH:MM:SSZ",...the record's fields}`; `utc` is the record's (seconds or the same text form) or the clock's; the day file is the local date's. `append_line` takes a plain file name in the messages folder only.
- **Frames** (`DataItem::PluginFrame {plugin, kind, id, data, t}`): data frames all, status frames the newest per block (also kept per type and VFO in `Plugins::status` for the channels box of step 3), plot frames dropped until step 3. They travel through the engine as the built-in decoders' data, over the remote too (tag 10), and reach `plugin_receive` for the sending VFO (`VfoInfo {index, name, hz}`).
- **The app** (`plugin_app`): `Plugins` holds a `PluginSvc` per type (the service, a `Book` of one day's records read from the day file and followed by offset, the view state `PluginUi`). `sync_plugins` (every UI pass, `tick` once a second) starts a type's service while one of its VFOs is active or enabled, stops it when none is, keeps the folders, location and clock (the recording's in playback) in step, rolls today's book over at midnight, and carries out what the plugin asked: Report events (category `PLUGIN`, the text starting with the id), counts (`plugin.<id>.records` for each record, `plugin.<id>.<counter>` for `count`; `file.` prefixed in playback), desktop notifications, the bell (also once for each new alert banner text). A failed plugin is reported once (an Error event and the status bar notice) and its service dropped.
- **Folders:** messages and pictures the type's recordings folder (`Dir:`) as it is (until 0.6.33-b `<recordings folder>/<token>` when the type had no folder of its own), data `~/ShellSDR/plugins/<ID>`, preferences `<profile folder>/plugins/<ID>.json`.
- **The view** (`ui::plugin_view`): the layout of HFDL's without the channels box: the menu bar (the plugin's menus, then ShellSDR's `Filter` with `All` and up to 12 values per declared field from the day's records; a notice, the search, the filter and another day shown on its right), the status line (the failure in red after one), the tabs (a records tab with its row count), the banner (an alert one black on yellow), the list or the tab's content, the detail (the plugin's `detail`, else the record's declared fields, else all its fields; `utc` shown as local time), the F-key bar (the plugin's, else Help, View, Detail, Search, Follow, Menu; `Follow` reads `Hold` when held). A `text` tab draws its lines' tail; the other kinds say they come with 0.6.3-b. A record with `"watched": true` is drawn yellow and bold. The model is asked in `reconcile_plugin` before drawing, so only while the view is on screen.
- **Commands ShellSDR keeps:** `help`, `menu`, `next_tab`, `tab:<id>`, `detail`, `follow`, `search`, `clear` (the search and the filter), `filter:<field>=<value>`, `day`, `today`, `copy` (the record's JSON line); every other goes to the plugin with the tab and the selected record. Enter sends `enter` and opens the detail when the plugin answers nothing; Esc clears the search and filter, then closes the detail, then leaves the view; `/` and `f` search and follow unless the plugin's letters take them. Prompts: `PluginSearch`, `PluginDay` (a date), `PluginEffect` (its answer goes back as `{cmd, text}`). The mouse: tabs, rows (a second click opens the detail), the banner (the plugin's `ack`), the menus, the wheel on the list and the detail.
- **The Report:** the Today and Month pages and the markdown list each `plugin.*` counter as `<ID> <counter>` (live and from files). An hourly line per type comes with the status page (step 3).
- **Help:** under Plugins, each loaded type's `help` rows after its file.
- **`beacon`** (`examples/plugins/beacon`): one 8 kHz channel at the VFO (6 to 16 kHz accepted), a 63-tap low-pass of the set bandwidth, the power over 10 ms windows against a floor that falls at once and rises slowly; a burst starts after 3 windows over the threshold and ends after 3 below it (3 dB of hysteresis), shorter ones than `Shortest` are dropped, a gap drops a burst in progress; its frequency offset from the phase step. The service writes a record per burst (`khz`, `vfo`, `dur_s`, `snr`, `level_db`, `offset_hz`, `watched`), counts `bursts`, keeps a watch list in its preferences file (`w` the selected burst's frequency, a prompt for any, clear), and for a watched one raises an alert banner (`a` or a click acknowledges), the bell, a desktop notification and a Report line; `t` tunes to the burst.
- Tests: `tests/plugins.rs` builds `beacon` too and runs a burst through the processor, the frames into the app, the record into the day file and the book, the drawn view (tab, status, row, F-keys), the watch (letter, preferences file), the alert banner and bell, a plugin's prompt answered, ShellSDR's search, Esc and Filter menu, the tune effect, and the service stopping with the type. Unit tests: the record line, file names, the book's follow (a half line, a replaced file), field texts, the remote's round trip of a frame.

### 47.19 Step 3 as built (0.6.3-b, 2026-12-10)

- **The SDK** (still ABI 1.0, crate 1.0.0): `TabKind::Table {columns, rows}` typed: the columns are `Column`s (`field` is the cell's id, `title`, `width`, `right`; `right` stands for 47.8's `"align": "right"`), `Rows {total, first, items}` of `Row {key, cells}`; `ChannelState {key, label, hz, state, level_db, snr_db}` and `Frame::channels`, which writes the status frame `{"channels": [...]}`; `Describe::plots`: `PlotDecl {id, title, source, span, db}` with `PlotSource` `channel` / `audio` / `plugin` (47.9's `channel` key and `markers` flag are left out: the first granted channel is the one drawn, and markers come with the view); `View::markers` (plot id to `Marker {id, x, width, label, drag}`; `x` in the plot's unit: Hz from the VFO for `channel`, audio Hz for `audio`, the plugin's own for `plugin`); `Command` gains `x`, `plot` and `marker`; `Host::picture_begin(id, width, PictureFormat::Gray8 | Rgb24, title)`, `picture_rows(id, bytes)`, `picture_end(id)`. A plot frame's data is native-endian `f32` dB values (`Frame::plot`).
- **Tables:** the viewport ShellSDR sends is the table's (`first` = the list's top row, `count` = the rows on screen); rows the model does not carry show `…`. The cursor is a row index kept on its key: after an update the row with the key under the cursor is found again in the rows sent; a key or the wheel moves the index and takes the new row's key. Commands carry `row`, the key under the cursor. Enter sends `enter` (the detail opens when the plugin answers nothing); a click sends `select`, a second click on the same row `activate`.
- **Text:** the model's lines, the tail shown; Up, PgUp, Home hold a top line (the title says `held: End follows`), going down to the last page follows again.
- **Channels:** a tab of every VFO of the type: VFO, the channel's label (or key), kHz (the channel's `hz`, else the VFO's), state (`data` bold, `idle` dim), level and SNR, from each VFO's newest status frame (`Plugins::status`). It is a tab, not a box over the list as HFDL's: a plugin chooses where its channels go.
- **Plots:** `channel` draws ShellSDR's zoomed channel view (`vfo_view::render_channel`, the Voice view's, from the first granted channel's IQ the engine already analyses), its clicks the `ZoomPlot` ones; `audio` the audio waterfall (0 to 4 kHz); `plugin` the newest row as a spectrum line (`SpectrumView`, without the DC and VFO lines) over a waterfall of the last 256 rows per (type, VFO, plot) (`Plugins::plots`; plot frames are ShellSDR's and do not reach the service). The dB range is the declared `db` or follows the rows. Markers are drawn along the plot's top row: `▼` with the label, a `─` span for a width, a picked one inverted. A click on a plot (`HitTarget::PluginPlot`, or `ZoomPlot` in a plugin view) is turned into the plot's unit: when a marker was picked it sends `marker_moved` with `marker` and `x` and drops the pick; else a draggable marker within a column (or its half width) is picked (a notice says to click where it goes; Esc drops it); else `plot_click` with `plot` and `x`. Mouse drag is not used (the mouse layer has no drag events): one click picks, the next places, as the Voice notches.
- **Pictures:** the host table's picture functions collect the steps (`PicEvent`) in the service's context; the app applies them to the type's pictures (`PluginSvc::pictures`; a new `picture_begin` of an id replaces it; rows only in whole rows; past 64 MiB rows are dropped and the title says so; at most 8192 pixels wide). `picture_end` saves `<YYYY-MM-DD>_<HH-MM-SS>_<id>.png` (local time of the clock: a recording's in playback) in the pictures folder, logs `<ID>: picture <title> saved` with the file (category `PLUGIN`), counts `plugin.<id>.pictures` and notices the path. The tab draws it as half blocks (`▀`, two pixel rows a cell, the top one the foreground) scaled down by a whole factor to fit the width, the newest rows when taller; the title gives its size and the saved file, or `(receiving)`. In the graphical window (`--gui`, and a remote window that takes pictures) the tab records a picture overlay (slot `SLOT_PLUGIN` = 3, fitted, as FAX's and MFSK's): the newest rows that fill the box at its pixel aspect (`Picture::tail_pixels`, from the window's cell size), every `n`th pixel when more than `MAX_PIXELS`; the key is the type, the picture, its size in bytes and the box, so a frame without new rows makes nothing anew; the half blocks show under it until the texture comes.
- **The Report and the status page:** `plugin.<id>.records` is kept by hour (`model::is_hourly`) and drawn in Activity by hour under the type's id; the work lines (the Today side view and the phone page's Today) list each `plugin.*` counter seen live; the phone page's VFO rows give a plugin VFO its type's mode label.
- **Not done here:** the band channelizer for many channels (47.17): no plugin asks for more than a few channels yet; it waits for a plugin that does, with a measurement.
- **`beacon`** gains a `spec` plot of its own (a 64-point DFT of the raw channel, a row every 0.1 s), its channels' state through `Frame::channels`, and in the service a table of the frequencies heard (bursts, best SNR, last; the busiest first; Enter or a second click tunes), a log tab, the `chan` plot with a draggable `mark` (`marker_moved` sets it) and the watched frequencies as markers (`plot_click` answers with the offset), and `m`: a `Map` picture, 288 five-minute slots of the day across, 0 to 60 dB SNR up, brighter where more bursts.
- Tests: `tests/plugins.rs` goes on through the table (its row and key, Enter tuning), the log's tail, the channels, the plugin's plot rows, picking and placing the mark, a plot click, the map picture drawn and saved; `plugin_tabs` unit tests cover the pictures' rows, ends and PNG, file names, plot rows and channel parsing; `report_view` the counters' work lines and hours.

### 47.20 Step 4 as built (0.6.4-b, 2026-12-10)

- **The loader on Windows:** `loader::plugin_dirs_windows(env, exe, appdata)`: `%SHELLSDR_LIB_DIR%\plugins`, `<exe folder>\plugins` (not `..\lib`: Windows programs keep their DLLs beside the `.exe`, as the client's `opus.dll`), `%APPDATA%\ShellSDR\plugins`; `default_plugin_dirs` picks it with `cfg!(windows)`. Files are taken by `std::env::consts::DLL_EXTENSION` (`dll`), so a plugin is `<name>.dll` (Rust's `cdylib` name on Windows, no `lib` prefix); `libloading` opens it and the rest of the loader (the entry symbol, ABI and id checks) is the same.
- **Built, not run:** the full ShellSDR does not run on Windows (section 50; only the client, section 56), so a Windows plugin is not loaded anywhere yet. Checked: the SDK and `examples/plugins` build for `x86_64-pc-windows-gnu` in the client's container (`shellsdr-build:win64`): `tone.dll`, `beacon.dll`, `faulty.dll` export `shellsdr_plugin_v1` and import only Windows' own DLLs (`KERNEL32`, `msvcrt`, `ntdll`, `USERENV`, `WS2_32`, `bcryptprimitives`, `api-ms-win-core-synch`); ShellSDR's library (`--no-default-features`) checks for Windows with the loader in it. Unit test `on_windows_the_folders_are_env_beside_the_exe_then_appdata`.
- **Docs:** the README's chapter "VFO type plugins" (the folders, `--plugins`, `plugin-run`, what a plugin can do, writing one in C or with the SDK, the three examples, the licence); LESSONS' entry for the plugins; VERSION_HISTORY.
- **For 0.7.0:** the four steps are done; 0.7.0 merges the 0.6.x-b betas as 0.6.0 did. The first real plugin (the user's private decoder, outside this repository) is built against ABI 1.0; what it lacks is added before the release, by adding fields (47.3), not a new ABI.

### 47.21 ABI 1.1: stereo and effects from the service (0.6.13-b, 2026-12-11)

Asked by the first published plugin (DBL-DAB, DAB / DAB+ radio, outside this repository): its audio is stereo, and its Band III scan has to tune without a key press. Both are added as 47.3 allows, by fields at the end, so the ABI is 1.1 and a 1.0 plugin loads unchanged.

- **Stereo audio:** `Plan.stereo` (with `audio`) asks for interleaved L, R at 48 kHz; the grant's `stereo` says whether it was given (a 1.0 ShellSDR gives mono and its grant has no such field, so false). The processor then says `stereo()` (asked after every block, 30.4), so the audio path, the network and the remote treat it as WFM's stereo. `Describe.stereo` makes the type's native recordings 2-channel WAVs.
- **Effects from the service:** the host table's last field `post_effects(ctx, effects_json)` takes a JSON list of effects (`Notice`, `Tune`, `Prompt`, `Copy`, `Redraw`) at any time the service is called (`tick`, `input`), not only as a command's answer; they are carried out after the call, as a command's are. A `Tune` is carried out only when the active VFO is of the plugin's type (a scan does not move another VFO). Returns -1 for JSON that is not a list of effects. In the SDK: `Host::post_effects(&[Effect])`, which refuses on a 1.0 ShellSDR (`Host::abi_minor()`).
- Tests: `tests/plugins.rs` (a future ABI is refused by its numbers), the grant's `stereo` only with audio.

### 47.22 External plugins in ShellSDR's release (2026-12-23)

The user's own plugins live in their own repositories (DBL-DAB first), but a user downloads everything from ShellSDR's release page. Adding a plugin is one line; nothing else changes.

- **`plugins.list`** (top of the repository): one GitHub repository per line, `owner/name`; its project is `../<name>` beside the checkout. `#` starts a comment.
- **What every plugin has** (the convention, DBL-DAB's files are the model): ShellSDR's `tools/dev` with `build release <x64|arm64>` -> `dist/<package>-<version>-<arch>.tar.gz` (`lib/shellsdr/plugins/lib<name>.so`, its tools in `bin/`, its licences in `share/doc/<package>/`: a `NOTICE` of what is in it and where the source is, the licence texts, the Rust crates' notices) and `deb <x64|arm64>` -> `dist/<package>_<version>-1_<amd64|arm64>.deb` (the same tree under `/usr`, by ShellSDR's `tools/mkdeb`, `Recommends: shellsdr`); the SDK from `$SDK_DIR` (default `../ShellSDR/plugin-sdk`); a `.github/workflows/build.yml` that names no plugin (name and version from `Cargo.toml`), takes the SDK from `darauble/ShellSDR` at `master`, installs the amd64 `.deb` on Ubuntu 24.04, 26.04 and Debian 13 and on a `release/vX.Y.Z` tag makes the GitHub release (also the win64 DLL zip, not taken by ShellSDR yet).
- **ShellSDR's workflow:** the job `plugins` downloads the `.tar.gz` and `.deb` files of each listed plugin's latest GitHub release (the source archives are not release files, so they are left out); a plugin without a release fails a release tag and is only a warning on a branch push. `install-test` installs them with ShellSDR's `.deb` and `shellsdr --plugins` must say `loaded` for as many plugins as there are packages (an ABI ShellSDR no longer takes fails the release); the arm64 ones go through apt's resolver with ShellSDR's. The release attaches them and its notes list the plugin versions included.
- **Locally:** `tools/dev plugins [x64|arm64|all]` runs each `../<name>/tools/dev build release` and `deb` with this checkout's `plugin-sdk/` and copies the packages into `dist/`.
- **Licences of the Rust crates** (ShellSDR's packages too): `tools/third-party` (the same file in ShellSDR and the plugins) writes `assets/licenses/THIRD-PARTY.md` from `Cargo.lock`: every crate compiled in (normal dependencies for any target with the release build's features, `--features gui` for ShellSDR; not build scripts' or proc macros'), its version, licence, source, authors and its own licence files, identical texts once. The packages carry it (Linux `share/doc/shellsdr/` with `GPL-3` and the window font's `DejaVu-LICENSE`; the Windows client's `licenses\` with MinGW-w64's runtime notices); the workflow fails while it is out of date (`--check`) and the install tests look for the files. `mfsk-core` is GPL-3.0-only, so the programs as built go out under GPL version 3.
- **Order of a first publication:** the public ShellSDR must contain `plugin-sdk/` before a plugin's workflow can build (push ShellSDR's main first), then the plugin's release tag, then ShellSDR's release tag.
- **The second plugin, DBL-CW-AI** (2026-12-24, its 0.2.0; in 0.7.0): the `CWAI` type, a CW skimmer (every keyed signal in up to 48 kHz decoded by CwNet or CWformer through ONNX Runtime, linked in; the models built into the library). Linux only: ONNX Runtime has no MinGW build, so its workflow has no win64 job and its release no `.zip`, which ShellSDR does not take anyway. Its build downloads CWformer's model files (`tools/fetch-models`, checked by SHA-256) and ONNX Runtime (the ort crate); its `.deb` needs libstdc++ besides libc.

## 48. Version 0.4.42-b: bookmarks by list in the scheduler, browsing for folders (DONE, CONFIRMED 2026-12-07)

User request (2026-12-03): the schedule editor's bookmark picker listed every bookmark of every list with the list's name beside it; choose the list and show only its bookmarks. A folder had to be typed; keep typing and pasting, and add a browser.

### 48.1 The bookmark picker

- It opens on one list: the list of the editor's bookmark, else the Bookmarks module's list, else the first list with bookmarks (`open_sched_bookmark_picker`, then `open_sched_bookmarks_of(l)`). Its rows are the list's bookmarks, `Name (kHz)`, the cursor on the editor's bookmark or, in the module's list, on the module's selected one.
- With several lists the first row is `◂ List: <name> ▸`. Left / Right in the picker show the previous / next list (`AppState::popup_side`, wrapping); ENTER or a click on that row opens `Which list?` (each list with its bookmark count, `PopupTarget::ScheduleBookmarkList`), whose choice shows that list's bookmarks and whose Esc goes back to the picker. An empty list shows `(no bookmarks in this list)`, which keeps the picker open.
- `AppState::sched_pick` holds `Option<(list, index)>` per row (None: the `List:` row, the empty line) and `sched_pick_list` the list shown. With no bookmarks at all the editor says so, as before.
- Tested: `schedule::glue` (`the_bookmark_picker_shows_one_list_and_switches_lists`), the mouse tests click the bookmark rows by their new text.

### 48.2 Browsing for a folder

- The prompts of folders (`PromptTarget::is_folder`: `RecDir`, `VfoSetting(_)` which is only used for `FieldKind::Path`, `ReportDir`) draw `[Browse…]` after `[Cancel]` and the hint `ENTER = OK, Esc = Cancel, F3 = Browse`; F3 or a click opens the folder dialog (`AppState::prompt_browse`). The prompt is set aside in `AppState::browse_from` while the dialog is open.
- The dialog is the File source's (`ui::file_browser`, spec 7.2) with `folders` set (`FileBrowser::open_folder`): titled `Choose a folder`, only folders listed, no filter button, `[Open]` labelled `[Select]`. It opens in the typed folder's parent with the cursor on it, so `[Select]` keeps it; a folder that does not exist opens at its nearest existing ancestor, an empty field in the home folder. ENTER / Right enter a folder, Left / Backspace go up, as for files. The details line shows `Select: <path>`: the highlighted folder, or the shown folder when the cursor is on `../`.
- `[Select]` puts the folder into the prompt and confirms it (`folder_browser_outcome`), so an error (e.g. the Report's folder not writable) shows in the prompt; `[Path…]` puts the shown folder into the prompt without confirming; Cancel, Esc or a click outside return to the prompt as it was. The chosen folder is written as an absolute path.
- Help: the File dialog section names F3.
- Tested: `ui::file_browser` (`choosing_a_folder_lists_folders_and_selects_the_highlighted_one`), `app` (`a_folder_prompt_browses_and_the_choice_comes_back`), `ui::prompt` (the button only on a folder's prompt).

## 49. A phone status page (read-only part DONE in 0.4.43-b, see 51; listening and control PLANNED)

User idea (2026-12-03): a minimal phone app, laid out for a small screen, mostly to check what an unattended ShellSDR is doing; tuning and listening may come later. The current GUI and TUI layouts do not fit a phone. Nothing here is decided beyond the direction; the mockups are `mockups/phone-status.html` (open it in a browser; the buttons on top switch the built-in themes).

### 49.1 What is ready

- The 21.2 framing (`[u32 length][u8 kind][payload]`, JSON control messages, the token in `Hello`, Opus or PCM audio, deflated spectrum rows) is simple to speak from any language.
- The Report already keeps plain data: counters (`<profile>_report.v1.json`), the day's log (`<profile>_log_YYYY-MM-DD.log`), health readings (`report::health`: temperature, the Pi's throttling, free disk, clock sync, memory).
- Decoded messages and pictures are already files: NAVTEX and RTTY day files (`<YYYY-MM-DD>.ndjson`), DSC messages, HFDL, FAX and Digital PNGs.
- The event hook (20.6) already pushes chosen events to a phone (ntfy, Simplepush): alerts need nothing new.
- The theme is data (`assets/themes/*.json`, `*.waterfall.json`, `*.bandplan.json`), so a page can take the running instance's colours.

### 49.2 What is missing

- What the running ShellSDR knows (its VFOs and their decoder state, the schedule's current and next jobs, today's counters, the decoded items) is never sent. Engine mode (21.2) sends raw streams for a client that decodes itself; window mode (22) sends the rendered TUI cells, which on a phone is the desktop layout shrunk.
- The window allows one viewer; a phone must not take that slot.
- `--serve` (headless) has no application state (no schedule, Report or decoders), so the status must come from the running application (the one in tmux on the Pi), not from the engine server.
- Security is a plaintext token; there is no TLS.

### 49.3 The plan

- A status service owned by the Report module (49.10), which is already the module for unattended operation (health, the log, the hook): the user only switches it on; ShellSDR starts, watches and restarts the server by itself and keeps the switch in the profile. Any number of clients at once, read-only; the window's one viewer (22.1) is not touched.
- Plain HTTP/1.1 on `std::net` (no new crate), served by a child process (49.9), never by ShellSDR itself, so a fault in the server cannot stop the receiver.
- The page itself is one embedded HTML file (`include_str!`), a PWA: on Android it is added to the home screen and opens like an app. No Android toolchain, works on any phone, tablet or laptop. A native app is only for later needs (background audio with the screen off) and would read the same JSON.
- Access from outside the home network through a VPN (WireGuard, Tailscale) to the Pi; ShellSDR does not do TLS. On an address beyond the machine without a token, the same warning as Share.

### 49.4 Endpoints (all JSON unless noted; `Authorization: Bearer <token>` or `?token=`)

- `GET /`: the page. `GET /manifest.json`, `GET /icon.png`: the PWA bits.
- `GET /api/snapshot`: one small document. Health: host, version, uptime, source label and state (running, stopped, failed and why), rate and decimation, CPU temperature, load, throttling, free disk and days left, clock sync, the newest warning. VFOs: number, name, type, frequency, enabled, in span, recording, the decoder meter's short line (sync, S/N, AFC, slots, a FAX picture's progress), today's count. Schedule: the running jobs and the next few (name, VFO, action, window, repeat). Today's counters. `seq`: the newest event number.
- `GET /api/events?since=<seq>&limit=<n>`: one numbered feed of the Report's log events and the decoded items (a DSC call with its severity, a finished NAVTEX or RTTY entry, an HFDL summary per VFO and hour, a FAX or Digital picture finished). Numbers grow over a run; a restart says so (`run` id) and the phone starts over. Kept in memory, a few thousand; older ones come from the day's files.
- `GET /api/picture/<id>?w=<px>`: a picture (PNG), scaled down for thumbnails; a growing picture gives what is there.
- `GET /api/spectrum`: one row of the wideband spectrum (about 256 bins, peak per group), for the small waterfall on the Now page, polled once a second while that page shows.
- `GET /api/schedule?day=YYYY-MM-DD`: the day's jobs per VFO for the timeline.
- `GET /api/log?day=YYYY-MM-DD&levels=warn,error`: an older day's log.
- `GET /api/theme`: the running theme (49.5).
- Polling with `since` rather than a stream: it survives a phone's flaky link and sleeps, and costs little battery. A WebSocket can come with listening (49.7).

### 49.5 The theme

- The page takes the running instance's UI theme as CSS variables: `text`, `dim`, `accent`, `border`, `border_focused`, `field_idle`, `field_selected`, `editing_fg`, `editing_bg`, `off_note`; the waterfall colours draw the small waterfall; the bandplan colours, if used, the frequency strip.
- The background is the window's (`gui::paint::DEFAULT_BG`, `#101010`), as a theme has none (a terminal brings its own).
- Fixed as in the TUI, not themed: DSC distress red, urgency yellow; the health dot's green, amber and red.
- A user theme loaded from the themes folder is sent the same way; a theme change in ShellSDR shows on the next snapshot (`theme` name in it).
- The look echoes the TUI: monospace text, blocks with their title in the top border, the focused block in `border_focused`, chips and buttons in the field colours.

### 49.6 The screens (portrait, one column, tabs at the bottom; see the mockups)

1. Now: the health block (a dot: green, amber with a warning in the last hour, red when the source failed or a distress call is unseen), a small waterfall of the whole span, a block per VFO (name, type, frequency, its decoder line, `● REC`), the schedule's running and next job, then each decoder's last 5 messages (0.5.14-b, section 63).
2. Activity: the feed, newest first, from every VFO; distress and urgency marked; pictures as thumbnails; filter chips by type. The tab shows a count of unseen alerts.
3. A picture: full width, pinch to zoom, older and newer.
4. Schedule: today as one lane per VFO (the TUI timeline turned to fit) and the job list.
5. Log: today's counters, the log filtered by level, older days.
6. Connect and lost link: the server and token once (kept in the phone's browser storage); when the link drops, the last data stay with their age and a banner.

### 49.7 Later

- Listening: a VFO's audio (Opus over a WebSocket, decoded with WebCodecs, or a native app).
- Control with a second token: tune a VFO to a bookmark picked from a list, enable or disable a VFO, pause or resume the schedule, start or stop the source. Picking from lists, not a tuning knob.

### 49.8 Rough size

- The status service (snapshot builder, the event feed, the HTTP listener, the token, the profile rows, tests): one beta version.
- The page: one more.
- Listening and control: later, each its own.

### 49.9 Isolation (decided 2026-12-03: a child process)

- Why not a thread: the release build has `panic = "abort"` (Cargo.toml), so a panic in any thread ends all of ShellSDR; a thread also shares the memory (the kernel's OOM killer takes the whole process), the open-file limit (a flood of connections would leave no handles for recordings or the device) and the CPU with the DSP. Changing the whole program to unwinding is not wanted.
- Why not `fork()` alone: ShellSDR has many threads (audio, DSP, SoapySDR); a forked copy keeps only the calling thread, and locks held by the others (the allocator's too) stay locked in it. Only `exec` right after a fork is safe, which is the child process below.
- The child is the same binary: ShellSDR starts `current_exe() --status-server` (`std::process::Command`, no shell). It reads its input on stdin and serves HTTP; ShellSDR never reads from the network for it.
- What goes to the child: on stdin, one JSON object per line: first the settings (listen address, token: never on the command line, where `ps` shows it), then the snapshot about once a second and the new events as they come, and the theme when it changes. The child keeps the event feed in memory and reads pictures from disk itself, serving only those whose id the snapshot lists (no paths from the request).
- What comes back: on its stdout, one line per state change (`listening 0.0.0.0:7374`, `error: port 7374 in use`, `clients 2`), shown in the Report's status line.
- ShellSDR's side never waits: the UI loop builds the snapshot from state it already has and puts it into a slot of one (a newer one replaces an unsent one); a helper thread writes the slot and the events to the pipe. A stuck child blocks only that thread; a dead child gives a write error (Rust ignores SIGPIPE), never a signal.
- The child limits itself at start: `nice +10` (it cannot starve the DSP), `oom_score_adj = 1000` (under memory pressure the kernel kills it first), `RLIMIT_AS` and `RLIMIT_NOFILE`, at most 16 connections, a request at most 8 kB, read and write timeouts of 10 s.
- It exits when its stdin closes (ShellSDR gone or the switch Off), so it never outlives ShellSDR; on Linux also `PR_SET_PDEATHSIG`.
- Supervision: when the child exits, ShellSDR logs it (Report, category APP) and starts it again after 1 s, 2 s, 4 s and so on up to 60 s; five failures in ten minutes leave it stopped with the error shown, until the user switches it Off and On or the next start of ShellSDR. A bind error is not retried quickly (the port stays taken): every 60 s.
- Cost: one process, a few MB (its code pages are shared with the running ShellSDR), about 50 ms to start, nothing written to the SD card.
- Tests: kill the child (`SIGKILL`) and see it come back while ShellSDR runs on; stop it (`SIGSTOP`) and see the UI loop never block; the HTTP request reader on broken and oversized requests; a picture id not in the snapshot refused.
- Later, the same pattern could take the share and serve listeners out of the main process; not planned.

### 49.10 In the Report module (decided 2026-12-03)

- The Report's Settings tab gets a group after the hook rows: `Status page: [Off]/[On]`, `Listen: 127.0.0.1:7374` (ENTER: prompt, `0.0.0.0` for every interface), `Token: (none)/••••••` (ENTER: prompt; `[New]` makes a random one), and the address to open on the phone (`http://<host>:7374/`, shown as text to copy).
- Saved in the profile's `[report]` (`status_page`, `status_listen`, `status_token`); a profile with the switch On starts the server with ShellSDR, with no action from the user.
- The Report panel shows one line while it is On: `Status page: 2 phones` (or `waiting`, or the error, `dim` when stopped after failures).
- On without a token on an address beyond the machine: a warning in the status line, as Share and the headless server.
- The Report logs (APP): started, a client's first request after an hour of quiet (not every poll), the child failed and restarted, stopped after failures.


## 50. Idea: a Windows build (PLANNED, NOT SCHEDULED)

Update 2026-12-06: the first Windows step is done in a narrower form, the network client alone (section 56, 0.5.0-b); the full program on Windows stays an idea.

User question (2026-12-03): how hard is a Windows port. An idea for the future; nothing decided beyond the direction, not to be started without the user.

### 50.1 What should just work

- The terminal UI and the window: ratatui with crossterm (Windows Terminal), eframe / egui (native).
- Audio: cpal (WASAPI).
- Files and settings: serde, toml, serde_json, `directories` (the profiles under `AppData`).
- rustfft, jiff, ureq, png, flate2, crossbeam, `std::net` (the network remote, the status page).
- The pure Rust DSP and the DSC, NAVTEX, RTTY and HFDL decoders.

### 50.2 The work, largest first

1. The libraries opened at run time (FAX, DRM, Opus and the like): each needs a Windows `.dll` build (MSVC or MinGW for the C / C++ ones), and `vfo/types/libs.rs` searches the executable's own folder. A missing library already makes its type unavailable instead of stopping ShellSDR.
2. SoapySDR: the `soapysdr` crate links the C library at build time and is a required dependency. On Windows it comes from PothosSDR or vcpkg, with the SDRplay module for the RSPduo. A cargo feature making SoapySDR optional allows a first Windows build with the Network and File sources only.
3. Linux-only places: the Report hook's `sh -c` (`cmd /C` or PowerShell), the health readers (`/sys` temperature, the Pi's throttling, the clock-sync check, free disk via `libc`), the PipeWire sinks (`pactl`), `notify-send`, the `date` call; the status server's limits (49.9: priority, OOM score, rlimits, parent-death signal) become a Job Object.
4. Smaller: `~` expansion, the folder browser's `/` root (drives on Windows), characters a Windows file name cannot hold in the name templates, no Kitty pictures (half blocks, as on the Pi), keys the Windows console reports differently (`Ctrl+]`), a zip or installer with the DLLs beside the `.exe` instead of the tar.gz.

### 50.3 A sensible order

1. A build without SoapySDR (Network and File sources) as `--gui`: mostly pure Rust, a few days.
2. SoapySDR with the RSPduo.
3. The decoder DLLs one at a time.
- Pure Rust can be cross-built from Linux (`x86_64-pc-windows-gnu`, or `cargo-xwin`); the C / C++ libraries are easier on a Windows machine or in Windows CI.

## 51. Version 0.4.43-b: the phone status page, read-only (DONE, CONFIRMED 2026-12-07)

User request (2026-12-03): build the page of 49 so that it can be browsed. The read-only part of 49.3 to 49.6, 49.9 and 49.10 is built; listening and control (49.7) are not.

### 51.1 As built

- `src/status/mod.rs`: the lines to the child (`ToChild`: `Settings`, `Snapshot`, `Events`, `Spectrum`, `Theme`), `FeedEvent`, `DEFAULT_LISTEN` `0.0.0.0:7374`, `new_token` (12 characters from `/dev/urandom`, no look-alikes), `beyond_machine`.
- `src/status/http.rs`: one GET or HEAD per connection, the head at most 8 kB, `Authorization: Bearer` or `?token=`, answers with their length and `Connection: close`; the data `no-store`, pictures and the fixed files `private, max-age=300`.
- `src/status/child.rs`: `shellsdr --status-server` (a hidden switch; `main` runs nothing else of ShellSDR for it). At start it closes inherited file handles, sets `oom_score_adj` 1000, nice 10, `PR_SET_PDEATHSIG`, 64 open files, 2 GiB of address space on 64-bit machines with glibc's malloc arenas at 2 (the arenas otherwise reserve more than such a limit). It reads the settings, binds (an error: `error: cannot listen ...` and exit 3), says `listening <addr>`, and `clients <n>` (phones seen in the last 30 s) when that changes. At most 16 connections (more get 503), 10 s timeouts, a thread each. It keeps 5000 events (a resend after a restart is not doubled; a new run starts over) and 48 thumbnails.
- Routes: `/` (the page, `page.html`), `/manifest.json`, `/icon.svg` without the token; with it `/api/snapshot` (the application's snapshot plus `run`, `seq`, `ready`), `/api/events?since=&limit=` (from 0: the newest; after a number: the oldest after it, `more` when there are more), `/api/spectrum`, `/api/theme`, `/api/log?day=YYYY-MM-DD` (the Report's log file of that day, read by the child; any other shape of day is refused), `/api/picture/<seq>?w=` (only a picture file an event names: `.png`, `.jpg`, `.gif`, `.webp`, at most 32 MB; a PNG scaled down to `w` with a box filter).
- `src/status/supervisor.rs` (`StatusPage`, in `AppState::status_page`): starts `current_exe() --status-server` (`/proc/self/exe` when the file is gone, e.g. replaced by an upgrade), writes the pipe from a helper thread (settings and events in order, the newest snapshot and spectrum only; at most 6000 lines wait), reads the child's lines on another, restarts after 1, 2, 4, 8 s up to 60 s, stops after 5 failures in 10 minutes, retries a bind error every 60 s, kills the child when switched off or dropped. A new address starts a new child; a new token or folder is sent to the running one.
- `src/status_app.rs`: `status_tick` (in the Report's tick, once a second) follows the switch and hands over the Report's new events (`Report::events_after`: today's events numbered, the numbers kept over a new day; a new child gets at most the newest 3000), the theme when it changes, the snapshot (health with the CPU temperature and throttling read each time, the last disk and clock readings; the VFOs with their decoder meters; the active schedule list's jobs with today's occurrences, the running one's end and the next start; today's work lines and counts) and the spectrum reduced to 256 bins (each group's peak, whole dB). The window times are shown in the Report's clock (local or UTC).
- The Report's Settings tab: `Status page [x]`, `address`, `token` (ENTER: a prompt; empty makes a new one) and `open on phone` (the link `http://<address>:<port>/#t=<token>`, the address being this machine's on the network when listening on `0.0.0.0`; ENTER shows it as a notice; its hint is the state). The Report's panel: `Status page: waiting for a phone` / `1 phone` / the error, and `(no token!)` when it listens beyond the machine without one. The Report logs the server listening, failing, restarting and stopping (APP).
- The page (`page.html`, about 25 kB, no libraries): the token from `#t=` is kept in the phone's browser storage and removed from the address; `/?tab=log` opens a tab. It polls the snapshot and the events every 3 s and the spectrum every second while Now shows, nothing while hidden. The top line's dot is red for an unseen distress or an error in the last hour, amber for a warning in the last hour, green while the source runs. `live` / `n s ago` is the time since ShellSDR last moved its clock forward, so a stuck ShellSDR shows as old data. The Activity tab takes the DSC, HFDL, NAVTEX, FAX and Digital events (chips All, DSC, NAVTEX, HFDL, Pictures) and counts unseen warnings on its tab; a thumbnail opens the picture (Older / Newer, the phone's back closes it). A lost link keeps the data under a banner.

### 51.2 Not in this version

- Non-alert DSC calls and the NAVTEX and RTTY message texts are not in the feed (the Report counts them but logs only the alerts); a later version can log them as information events.
- The PWA has no service worker (Android's "Add to Home screen" works without one; Chrome's install prompt may not show).
- Listening and control (49.7).

### 51.3 Tested

- Unit: `status::http` (the request reader on broken and oversized requests), `status::child` (the token, the feed's order and resends, only named pictures served and scaled, `day=` checked), `status::supervisor` (no executable, the back-off and the stop), `status_app` (the snapshot, the switch makes a token, the feed's numbers, a recording is not offered), `report` (`events_keep_their_numbers_over_a_new_day_and_a_restart`).
- `tests/status_page.rs` with the real binary: served, `kill -9` brings a new child that gets the events again, a stopped (`SIGSTOP`) child does not make 200 sends wait, Off closes the port.
- Tried here: ShellSDR `--test` with the File source and the switch on in a scratch profile, the page read with curl and in a headless Firefox at 412x900 (Now with the live file's waterfall); a child fed sample data for Activity, Schedule and Log; the child at nice 10, `oom_score_adj` 1000, gone with ShellSDR's quit. Not tried: a real phone, the Pi.

## 52. Version 0.4.44-b: which station sent a NAVTEX message or an RTTY entry (DONE, CONFIRMED 2026-12-07; the sender named, 0.6.38-b, 52.7; saving the live text, 52.8; what is shown is saved, 52.9)

User request (2026-12-04): the day file of 2026-12-04 had Baltic and Estonian warnings under Horta (Azores), Arkhangelsk's coastal warnings under Pinneberg. Choose the station by the user's location and the regions the text names, without a language model (the target is a Raspberry Pi); the same in DSQrust (0.4.3) and for RTTY.

Why it went wrong: the table was fldigi's (Tallinn U, Pinneberg L on 518 kHz, no Arkhangelsk L), and a letter with one station on the frequency was taken whatever its distance and text.

### 52.1 The station table

- `src/navtex/data/stations.csv`, columns `khz,letter,call,name,country,navarea,lat,lon,lang,range_nm,status`: the ITU's list of the coast stations in the NAVTEX service (List of Coast Stations, Table 4, GMDSS.1/Circ.21 of 31 May 2017; the PDF the user gave): 518 kHz, 490 kHz, the national 486 kHz (China) and 424 kHz (Japan), 262 stations with their antenna position, range in NM, B1 letter, language and status (`Operational`, `Non Operational`, `Planned`, `Under trial`, `Seasonal`). Calls are fldigi's where a fldigi station is within 60 km. fldigi's HF senders (4209.5 kHz and the SITOR-B senders found by call) are kept: 273 rows.
- Of the 2017 list in NAVAREA I, F is no Baltic station; the messages of 2026-12-04 under F (Swedish, Latvian, Estonian and St Petersburg warnings, the Baltic forecast, at 00:50 and 04:50, F's slots) are from a station the list does not have. They are now shown with the sender unknown and what they are about. A user who knows the station adds it in `stations/navtex_stations.csv` (e.g. `name,khz,letter,lat,lon,call,range_nm` / `Tallinn,518,F,59.46,24.36,ESA,250`).
- The user's file takes the new columns too; missing ones are empty (the range then 300 NM on medium wave, 2500 km on HF).

### 52.2 What a text is about (`navtex::identify`, `navtex::positions`)

- Positions: DSQrust's reader (`54-12.3N 012-34.5E` and its forms) moved to the shared `navtex::positions`. With three or more, those farther than 1000 km from the one nearest all others are dropped (a garbled `6-37.88N` among `66-37.88N`); positions farther than 1500 km from every place named are dropped (a name is harder to garble into another).
- Places: `src/navtex/data/regions.csv` (`name,lat,lon,km,kind`), 437 sea areas (the Baltic and North Sea forecast areas, the UK's shipping areas, the White and Barents Sea regions, the Mediterranean and Black Sea, the main seas elsewhere), ports, and country names and adjectives (`ESTONIAN`, kind `country`). Matched by words (letters only, `KANINO-KOLGUEVSKY` is two), the longest name first; a word of six letters or more may be one letter off (`ESTNIAN`, `PETERSBQRG`), shorter words must match. At most the first 8000 characters are read.
- `Evidence::about`: the middle of the positions, else of the places, named by the smallest place named that holds it (a country's word last), else the nearest place of the table.

### 52.3 The score (`navtex::identify::score`)

For each station that could have sent the text:
- what it is about: the median distance from the station to the positions, and to the places (less the place's radius; weighed half beside positions), as `x` = distance / (1.5 x range): 3 points up to `x` = 1, then 5 less per unit, down to -5; at most 4.5 together;
- the distance from the receiver: -0.3 per 1000 km (the nearer is likelier), and beyond the reach -2 per 1000 km (at most -6). The reach is twice the range by day, at least 3500 km when the middle of the path is dark (sun below -6 degrees, computed), 12000 km on HF;
- its name in the text: +4 (fldigi's rule by words, without generic words such as RADIO, POINT, COAST and a `(for France)` note);
- not in service in the ITU list: -1.5;
- found surely for the same letter and frequency (NAVTEX) or call on the frequency (RTTY) earlier the same day (`Recent`, 18 hours): +2.

### 52.4 NAVTEX (`Stations::identify`)

- The stations with the letter read on the frequency (within 1%, or any HF). On 400 to 600 kHz the letter is checked against the time: a slot runs from 2 minutes before its start to 12 after (`slot_fits`). When the letter read does not fit, it loses 1 point and the stations of the letters whose slot fits are scored too, from -2.5 (`how` = `text`: a misread B1). An unreadable B1: the slot's letters (`how` = `slot`).
- The best is taken from -3 points; without a location and without a text to tell, a tie is not guessed. A station taken with 2 points or more and 2 ahead of the next is remembered for its letter (`sure`).
- The record (`navtex::record`) gets `st.why` (the parts that counted) and `about` (`{"name","lat","lon"}`); older lines read without them. `how` may be `text`.
- `NavtexService::assign` does it for a closed frame and again for every line read from a day file (today's and older ones), so old lines get today's table; the memory is cleared when a day is opened and learnt again in the file's order.
- The detail: `Station ... (by its letter / letter read as E, taken as the time slot's / ...)`, `Why`, `About: Gulf of Finland (59.85 26.97)`; with no station, `Station: unknown: letter F on 518 kHz fits no station of the table ...`.

The log of 2026-12-04 again: the 22 F messages are unknown, about the Central and Northern Baltic, the Gulf of Finland, Tallinn Bay; the eight L messages are Arkhangelsk's (and ELA4 at 02:00, its E read where L's broadcast ran on); Varna stays Varna.

### 52.5 RTTY (`rtty::stations`)

- ShellSDR gets DSQrust's RTTY station table (`src/rtty/data/stations.csv`: the DWD's transmitters at Pinneberg on 147.3, 4583, 7646, 10100.8, 11039 and 14467.3 kHz) and the user's `stations/rtty_stations.csv` in the RTTY messages folder (`call,name,country,lat,lon,khz`).
- A station is tied to an entry by the call after `DE` (6 points), its frequency within 0.5 kHz (4) or the weather service of a WMO heading in the first lines (`FQEW77 EDZW 300600`: the originator's ICAO prefix, `ED` Germany; 3 for a station of that country); its call elsewhere in the text adds 1.5. Then the score of 52.3 (range 3000 km, HF) with the call heard after `DE` on the frequency earlier that day (`earlier_call`). Taken from 1 point.
- ShellSDR shows it in the rule over the text: `── Message 388, 06:00 to 06:12 UTC, complete · DWD Pinneberg DDH7 (by the frequency), 1210 km, about German Bight`; `sender unknown, about ...` when none fits. `Log::station_line` keeps the last line made.

### 52.6 Tested

- `navtex::identify`: places garbled and longest first, short words exact, what a text is about, a garbled latitude left out, the sun, a far station and other waters, the name, service and memory points.
- `navtex::stations`: the ITU table (Tallinn U 250 NM, Pinneberg S, Arkhangelsk L), the slots, the cases of the 2026-12-04 log (FA65 unknown about the Central Baltic, ELA4 Arkhangelsk by `text`, LA10 Arkhangelsk sure, J Varna by name and Gislovshammar without a text), the memory, generic words, the user's F for Tallinn.
- `rtty::stations`: the WMO heading, call, frequency, origin, far waters, the call heard before. `ui::rtty_view`: the station in the rule.
- All six days of the user's NAVTEX folder were read again with the new rules (an example run, not committed).

### 52.7 Version 0.6.38-b: the sender the text names (DONE)

User request (2026-12-22): MONDOLFO RADIO under EA65 on 518 kHz taken as Niton (and *about* Porto in Portugal for BOCCHE DI PORTO); SPLIT RADIO FA13 and FA23 on 490 kHz, SWEDISH, PETERSBURG, LITHUANIAN, LATVIAN and ESTONIAN NAV WARN F on 518 unknown; BALTIC SEA NAV WARN taken as Antalya. The rules are to be data files, the same in ShellSDR and DSQrust (0.5.20). The user's archive (24 days, 693 messages, read by the ignored test `stations::tests::navtex_corpus` with `NAVTEX_DIR`) had 263 unknown.

- The table: Tallinn F on 518 kHz (current lists; the ITU list of 2017 says U, kept), Split F on 490 kHz, Croatian (Plovput's national service at 00:50 and 04:50).
- `src/navtex/data/senders.csv` (`pattern,station`, `#` notes): `{name} RADIO`, `{name} TURK RADIO`, `ORP {name} RADIO`, `STATHMOS {name}`, `COASTAL WARNING {name}`, `UKRAINE COASTAL WARNING,Odessa`. `{name}` is a word of a station's name (`name_keys`), a letter off, two in a name of seven letters or more, the word at least four long; the other words a letter off from four letters. The user's `stations/navtex_senders.csv` is read first. Only a sender's own forms: an issuer (ESTONIAN NAV WARN) is broadcast by other stations and stays a place in `regions.csv`.
- `Stations::sender(text)`: the first form found in the first six lines that are not empty: the words as received and the station's name.
- `Stations::identify`: a candidate of that name gets 8 points (*named as the sender (MONDOLFO RADIO)*). When no station of that name has the letter on the frequency, `by_name` takes its row with the letter read on another medium wave frequency, else on the frequency, else any, with `How::Name` (`"how": "name"`; an older reader takes it as `letter`); the why says *it sends E on 490 kHz, heard on 518 kHz* or *its letter here is L, read K*. It is remembered only when frequency and letter are its own.
- `identify::Scored::far`: what the text is about (the median distance of its positions, else of its places) more than 2.5 of a station's ranges from it, the station neither named nor remembered: it is not a candidate.
- `regions.csv`: PET NAV WARN, BOCCHE DI PORTO, CHIOGGIA, MALAMOCCO, LAGUNA DI VENEZIA.
- The detail: `Station : Mondolfo IAR, Italy (named in the text as the sender)`.
- The archive again: 54 unknown (4209.5 kHz texts whose `RADIO` is lost), 208 F messages Tallinn's, 18 Split's, 13 La Maddalena's on 4209.5 kHz, both Mondolfo texts, one Limnos instead of Kerkyra. Tests: senders however misread, a named sender over letter and frequency, Split and Tallinn in the F slot, a far station refused; the 2026-12-04 FA65 is Tallinn's now, and unknown without Tallinn's F.

### 52.8 Version 0.6.38-b: saving the live text (DONE)

User request (2026-12-22): Olympia Radio's NW PRESS was in the live text but not in the list; after Stop and Quit it was not in the day file either. What is open is to be saved when the VFO is moved or turned off, when reception stops (Space), when the program ends however, and on a menu command that ends the live text there, puts it in the list like `NNNN` and goes on receiving. Same in DSQrust 0.5.20.

- `navtex::frame::Framer::cut`: closes the open unit as it is (a free text, a message without `NNNN`, incomplete) and clears the live text; `peek`: what closing would give, the framer untouched.
- NAVTEX (`NavtexService`): `save_live` (F9 *View*, "Save live text to the list", `NavtexCmd::SaveLive`) cuts every VFO's framer; `keep_vfos` (each `sync_navtex`) flushes a VFO's framer when the VFO is off, gone, no longer NAVTEX or on another frequency; `close_open` when the engine stops (`AppState::close_open_texts`, also RTTY's `Log::flush`).
- RTTY (`rtty::messages::Log`): `save_live` (F9 *Text*, `RttyCmd::SaveLive`) cuts every VFO's framer, the session's live text cleared; a VFO off or retuned already closed what it had open.
- Against a crash: `navtex::held::Held` keeps the open units as day file lines in `.shellsdr_navtex_open` and `.shellsdr_rtty_open` in the message folders (DSQrust's are `.dsqrust_…`: both may write to one folder), written at most every 5 s while they change (not a recording's), removed when they are closed as usual; the next start (or folder) takes them in once, unless the day has an entry of the same start.
- `signals`: SIGTERM, SIGINT and SIGHUP end the run loop as `q` would (the engine stopped, every log flushed); a second signal ends the program at once. `main` flushes NAVTEX and RTTY again after the loop, whatever ended it (`AppState::flush_texts`).
- Tests: cut and peek, saved and taken in once (NAVTEX, RTTY), a VFO off or moved, the held file, a signal.

### 52.9 Version 0.6.40-b: what the live text shows is saved (DONE)

User report (2026-12-23): the Live box showed a text; "Save live text to the list" said "nothing open to save", emptied the box and added nothing. The message had already been closed by the silence (30 s, a free text 60 s) and written; the live text is only the last 4 000 characters received and stays after a close, so nothing told the user the text was saved. (It turned out to be the previous day's text.)

- Every close says where it went, as a line of its own in the live text: `-- in the list: EA66 --`, `-- in the list: EA66, incomplete, copy 2 (listed once; Every copy lists each) --`, `-- in the list: free text (a filter hides it) --`, `-- in the day file 2026-12-22 --` (`NavtexService::note_of`, `Framer::mark`, the combined live text of several VFOs too). `accept_frames` returns these lines (DSQrust may show them).
- `Framer::cut` with nothing open saves the live text not yet in the list (after the last kept close or mark) as a free text, however short (`Framer::unsaved`; its start the first visible character's time). With nothing new the live text is left as it is (it was cleared): "nothing new to save: the live text is in the list already".
- RTTY's Save live keeps the screen when nothing was saved.
- Tests: `navtex::frame` (after a close only the new text, a short run dropped by the silence saved by hand, a mark), `navtex::service` (a timed-out copy says where it went, Save live keeps the live text, a short text saved).

Also found that day (no change): "Hunting" on SVO 8424 kHz with a strong signal was the station sending only reversals, 200 Hz shift, 20 ms each, for the whole 3 min baseband recording: no SITOR-B to decode.

## 53. Version 0.4.46-b: bookmarks on and off (DONE, CONFIRMED 2026-12-07)

User request (2026-12-04): bookmarks lack an on/off switch; an `[x]` in the module's frame as the VFOs have.

- The Bookmarks module's title carries `[x]` / `[ ]` after its name (`[-] Bookmarks [x]`, folded `[+] Bookmarks [x] [General]`); a click on it switches bookmarks on or off. The panel's first row has the same switch as a button, `[x] On [Manager] [Quick Add]`, for the keyboard (Left / Right to it, ENTER).
- Off: the bookmark strip is not drawn and its rows go to the spectrum and the waterfall (with it go the strip title's clocks and its `Rows:` stepper); the spectrum's dotted bookmark lines and the window's (`Overlay::Spectrum`'s `bookmarks`) are gone. The lists stay in the module and on the Manager page: they can be browsed, edited and tuned. The scheduler's jobs on bookmarks are not affected.
- Saved with the view settings (`BookmarkView::enabled`, default on).
- Code: `BookmarkManager::{enabled, strip_rows_shown}`, `PanelButton::On` (`label(on)`), `HitTarget::BookmarksEnable` (`BOOKMARKS_ENABLE_X` in `ui::render`), `ui::render::render_bookmark_strip`, `AppState::strip_items` empty when off, `ui::layout::compute_layout_with` with no strip for zero rows.
- Tests: `ui::mouse` (the title checkbox hides the strip, `[ ] On` brings it back), `bookmarks::manager` (the setting kept).

## 54. Stations: the EiBi schedule (0.4.47-b, DONE, CONFIRMED 2026-12-07)

User request (2026-12-04): a separate module, bookmark-like, that reads Eike Bierwirth's EiBi schedule (eibispace.de) and looks up the station on the current frequency, as shortwave.info does, without leaving ShellSDR. Entries can be shown on the strip and copied to bookmarks.

### 54.1 The files
- The schedule: `freq-Xzz.txt` (frequency-sorted text, X = A summer / B winter, zz = year; the user's sample `freq-b26.txt`: 8385 lines). The CSV `sked-Xzz.csv` (semicolon-separated, with start and stop dates) is read too, chosen by its name or content. Both are Latin-1 (ISO-8859-1): decoded as such.
- Text layout: fixed columns, `kHz` 0-13, `Time(UTC)` 14-22 (`HHMM-HHMM`, may cross midnight, `0000-2400`), `Days` 24-29, `ITU` country 30-33, `Station` 34-56, `Lang.` 57-61, `Target` 62-70, `Remarks` 71- (transmitter site: `k`, or `/BEN-p` for a site abroad). The header gives the season and `Valid <date> - <date>`; lines that do not start with a digit are skipped.
- `Days` forms seen in B26: none (daily), `Mo`..`Su`, ranges (`Mo-Fr`, `We-Mo`, wrapping), lists (`Tu,Fr`), `SaSu`, digit sets (`1245`, 1 = Monday), dates (`22Nov`), `1.Su` (first Sunday), `Last7`, `irr`, `alt`, and `USB` / `LSB` / `spur` (a mode or a note, not days). Weekday forms become a day mask; the others keep their text and count as "maybe on air" (shown as `?`).
- `Lang.` also marks utility stations: `-CW`, `-TS` (time signal), `-HF`, `-MX` (music) and so on; with `USB` / `LSB` in Days it gives the mode a copied bookmark gets (the published files never write it: 54.13) (default AM for broadcast below 30 MHz).
- The codes: `README.TXT` in the same folder as the schedule, found in any letter case (`readme.txt`, `ReadMe.txt`). Its part D gives language (I), country (II), target-area (III) and transmitter-site codes (IV); the sites carry coordinates (`LTU: Sitkunai 55N02'37"-23E48'28"`, `k-Kabul 34N32-69E20`, the country's default site before `except:`). Without the README the codes are shown as they are; nothing else is lost.

### 54.2 Grouping: one entry per station on a frequency
- An entry is (frequency, country, station); its lines become its slots (time, days, language, target, site). In B26: VLF/LW 51 lines into 46 entries, MW 740 into 148, SW 7594 into 3142 (8385 into 3336). Worst cases: Trans World Radio 1566 kHz (33 slots, one per language), Nemzetiségi Rádió 873 / 1188 (20 each).
- Shown merged: adjacent and overlapping slots with the same days join (CNR5 765 kHz `0000-0900`, `0900-1000`, `1000-1705`, `2055-2300`, `2300-2400` is `2055-1705`), languages and targets listed once (`UR, A, HI`). An entry is on air when any slot is (UTC now, its days); `?` when only a "maybe" slot is.
- Distance: with the user's location (the one DSC, HFDL and NAVTEX use) and the site's coordinates, an entry shows the distance to the nearest site on air (or to the first site).

### 54.3 The module (left panel)
```
┌[-] Stations [x]──────────────┐
│[x] Lookup [Manager] [Update] │
│At 765 kHz:                   │
│● Voice of IRI  IRN A   ME    │
│  CNR5 Cross-St CHN M   TWN   │
│Find(/):                      │
│B26 to 28 Mar 2027, 3336 st.  │
└──────────────────────────────┘
```
- `[x]` in the title: the module on or off. Off, nothing is loaded (the parsed data is dropped and its memory freed), nothing looks up, nothing goes to the strip.
- `[x] Lookup`: the list at the active VFO's frequency follows it (within 1 kHz on SW, 2 kHz on LW/MW: MW channels are 9 or 10 kHz apart). Off, the list stays as last shown (or `Find` alone fills it), for the user who wants the strip only. On-air entries first (`●`), then by distance.
- ENTER or a click on an entry opens its details (every slot with days, language and target spelled out from the README, the site with its distance); from there Tune, Copy to bookmarks.
- `Find(/)` searches station names, countries and languages across the whole schedule.
- The last row: season, validity, the count; `expired` after the validity's end; the reason when a file could not be read.
- Settings (on the page): the schedule file (prompt with `[Browse…]`), the lookup tolerance.

### 54.4 The page (Work Area, as Bookmarks' manager)
- A table of entries (frequency, station, country, on-air state, languages, targets, km), filters (band, on air now, language, target, country, text) and sorting (frequency, station, km); an entry expands to its slots.
- Keys and buttons: Tune (the active VFO to the frequency, mode from 54.1), Copy to bookmarks, the settings.

### 54.5 Copy to bookmarks
- One bookmark per station: name = the station, frequency, mode from 54.1, `geoinfo` = country / target / site, notes = `EiBi B26: ` and the merged slots and languages. Its time window: the entry's merged window when there is one, else all day; the user sets the slot in the bookmark editor (the copy opens it).
- Copying the same station again makes another bookmark (the user may want it with a different slot); no duplicate check beyond the editor's.
- The list: picked as Bookmarks' Copy picks one.

### 54.6 On the strip
- The strip shows Bookmarks, Stations, both, or neither: two switches (Bookmarks' `[x]` from 53, Stations' `On strip` in its settings). The strip is shown when either is on.
- Stations on the strip: entries on air now in the visible span (`?` ones too, dim), one label per entry (the grouping keeps it readable), with the strip's rows (42); their dotted lines on the spectrum like the bookmarks', in their own colour.

### 54.7 `[Update]`
- Optional, only on the user's press: downloads the current season's `freq-Xzz.txt` and `README.TXT` from `http://www.eibispace.de/dx/` (the season from the date: A from the last Sunday of March, B from the last Sunday of October), with the same HTTP agent as the DSC and HFDL lookups, into the folder of the configured file (or the profile's `eibi/` when none is set). The old files are kept until the new ones parse. A README that fails (network, or no codes in it) does not undo the schedule: the module switches to the new schedule, keeps the old README, and its status says `README not updated: <why>`. Never automatic.

### 54.8 Cost
- Parsing at start is fine: 630 KB and 8385 lines (Python takes about 7 ms on the desktop; Rust about 1-2 ms, on a Pi 3 an estimated 10-20 ms) plus the README's 2789 lines. It runs on a thread of its own, so the start never waits; the file is read again only when its modification time or size changed, the file was changed, or after `[Update]`. A binary cache would cost about as much to read as the text to parse, so there is none.
- Memory: station names, languages and targets interned (3336 entries), slots as small records (times as u16, days as a mask): well under 2 MB.
- Lookup: entries sorted by frequency, a binary search when the VFO's frequency changes. On-air states once a minute; the strip's entries when the span, the center or the minute changes. Negligible beside the DSP.

### 54.9 Code (planned)
- `src/eibi/`: `parse` (text and CSV, days, Latin-1), `readme` (the four code tables, site coordinates), `schedule` (entries, slots, merging, on-air state, lookup, find), `update` (the download).
- `StationsModule` in the left panel (after Bookmarks, 54.10), `Focus::Stations`, `WorkOwner::Stations` and its page; `AppState::strip_items` takes stations too; `BookmarkManager` gets a copy entry point.
- Tests on the user's `freq-b26.txt` and `README.TXT` (ignored, as `tests/rtty_dwd.rs`), and small built-in samples for every Days form.

### 54.10 As built (0.4.47-b, 2026-12-04)
- The module sits right after Bookmarks, in the panel and in the TAB cycle (Bookmarks, Stations, Schedule). The panel's order is one list, `panel::PANEL_ORDER`; heights, starts, titles, hit regions and contents are looked up by module (`panel::slot`, `panel::is_collapsed`), not by position. (First built after Bandplan; moved on the user's request.) Panel rows: `[x] Lookup [Manager] [Update]`, `Find(/):`, the heading (`At 765 kHz:`, `Found 12:`, `Lookup off`, `None at 770 kHz`), five station rows (`●` on air, `?` maybe; the frequency only when it differs from the lookup's or in a search; the distance on the right, `4423km`), the selected station's languages, times and targets, the status (`B26 to 28 Mar 2027 (3336)`, `EXPIRED`, `no README`, `reading the schedule...`, `downloading freq-b26.txt...`, an error).
- Keys in the module: Up / Down through the buttons, Find and the list; Left / Right between the buttons; ENTER presses, finds or tunes; F6 tunes, F4 copies; `/` finds there (not in Bookmarks) when the module is focused; Esc in Find clears it. A click selects a row, a second click tunes.
- The page: `[File…]  [Update]  [x] Lookup  [ ] On strip  [ ] On air only`, Find with the status, a table (on-air mark, kHz, station, ITU, languages, targets, the merged times, km), the selected station's slots below (time, days, language with its README name, target with its name, the site and its distance), F1 Help, F3 File, F4 Copy, F5 Update, F6 Tune, F7 Find; ENTER tunes. The page opens on the module's selected station.
- The strip: stations on air (and maybe, grey) in the span, in their own colour (`STATION_COLOR`), labels clickable (tune). Their dotted lines on the spectrum are the bookmarks' grey.
- The schedule file prompt has `[Browse…]` (F3) listing every file (`PromptTarget::StationsFile`, `is_browsable`).
- Measured on the user's B26 file: 8385 lines into 3336 entries (0 unread), the README 551 languages, 289 countries, 40 targets, 180 site countries; 49 site columns of the schedule have no coordinates in the README (`CHN` and `IND` with no site code among several sites, `xx` unknown), so those stations show no distance. Parsing took 67 ms in a debug build (release a few ms). `[Update]` was tried against eibispace.de into a temporary folder.
- Code: `src/eibi/{mod,parse,readme,schedule,module,update}.rs`, `src/stations_app.rs`, `src/ui/{stations_view,stations_page}.rs`; `Focus::Stations`, `Collapsed::stations`, `WorkOwner::Stations`, `HitTarget::{StationsEnable, StationsButton, StationsField, StationsRow, StationsPageButton, StationsPageRow}`, `Config::stations` (`StationsConfig`: on, lookup, on_strip, path), `AppState::{strip_rows_shown, station_strip_items, stations_on_strip}`; strip keys `(STRIP_LIST, entry)`.
- Tests: the parsers (every Days form, Latin-1, the columns, the CSV, the README tables and coordinates), grouping and merging, on air past midnight, lookup and find, the module (lookup order, find, off, the status, loading on a thread), the app (a station as a bookmark, copying twice, tuning with the mode, `/` and F6 in the module, the strip, the title checkbox), the panel's rows; `tests/eibi_b26.rs` (ignored) reads the user's files, draws the module and the page, and downloads B26.

### 54.11 Search, filters and details (0.4.48-b, 2026-12-04)
- Typing: `AppState::text_capture` covers the module's Find and the page's filters (`stations_page_typing`), so letters are text, not shortcuts (0.4.47-b took them as shortcuts: Find could not be typed into).
- The module's Find matches the station's name only, case ignored (`Schedule::find_name`). Its row shows `Find(/): name, kHz, language…` when empty; while typed, `/` and the text over the whole row.
- The page's filters, on one row: `Name: [...]  Language: [...]  On air at: [HHMM] [Now]`. Name contains (case ignored); Language a code or part of its README name (`Schedule::speaks`); On air at a typed `HHMM` (in the page's time zone, converted by `module::to_utc` on today there), or `now` (`[Now]`, F8; `[Any]` turns it off). F7 or `/` types into Name; TAB / Shift+TAB go between the fields while typing; ENTER keeps, Esc clears the field. `[On air only]` is gone (On air at: now).
- `Time: [UTC]` / `[Local]` (F9, `StationsConfig::local_time`, saved): the table's times column and the time filter in local time (`Schedule::times_at`, weekdays moved when a window's start crosses midnight; `0000-2400` stays).
- The page is split like NAVTEX and DSC: the table (bordered, its title `Stations: n of N` and the status) and `Station`, beside it on a wide page (3/5 : 2/5), below it on a tall one (`stations_page::split`).
- `Station` shows `Key: value` lines (`eibi::details`), values lined up and wrapped: Name; Frequency (kHz and metres); Type (the README's special language `-CW`, `-TY`, `-HF`, `-TS`..., else Weather fax / VOLMET / NAVTEX by the name, Utility voice in USB / LSB, else Broadcast); Mode; Country; On air (now with its slot, maybe, or the next start in UTC and local and how long until it); Time slot(s) UTC; Time slot(s) Local (with `UTC+2`); Language(s) (the README name without speaker counts, and the code); Target(s); Location(s) (site, its country, coordinates; a site code the README lacks; else the home country); Distance (km, bearing and compass point, per site; or how to set the location); Notes (the special Days words spelled out: `irr` Irregular operation, `alt`, `tent`, `test`, `1.Sa` First Saturday of the month, `Last7`, `15Sep`...); Schedule (season and validity); Slots (each line: time, days, language, target, the site when there are several).
- README country names lose the `*` that marks a non-official code.

### 54.12 The page follows the module (0.4.49-b, 2026-12-06)
- User report: opening the page sometimes went to the looked-up station and sometimes not (`o` did not, a page filter could hide it, and the open page ignored the module).
- `StationsModule::page_follow(now, opening)`: the page's cursor goes to the module's selected station when the page opens (`open_page(WorkOwner::Stations)`, every way in) and, while the page owns the Work Area, whenever that selection changes (checked each turn in `sync_stations`: a click or key in the module's list, a new lookup after tuning or a spectrum jump, the module's search). Moves within the page stay until the module's selection changes again.
- `page_select_entry` puts the station on the table's top row (the renderer keeps no empty rows under the last one) and clears the page's filters when they hide it, unless one is being typed into.
- Tested: `stations_app` (`the_open_page_follows_the_modules_station`).


### 54.13 How a station is tuned (0.5.3-b, 2026-12-07)
User report: tuning Shannon Aeradio, the Italian coast stations and almost every other utility set the VFO to AM. Cause: 54.1 took the mode from `USB` / `LSB` in Days, and the B26 files (`freq-b26.txt` and `sked-b26.csv` alike) write it for no station at all: VOK Labrador, Shannon and Romaradio have an empty Days column and persistence `1` (the README's "90 plus = utility" is not in the published files). The README says "USB - Upper Side Band (default for utility voice transmissions)", so the mode has to be inferred.
- `eibi::tuning::Tuning`: `Voice(mode)`, `Fax`, `Rtty`, `Navtex`, `Hfdl`, `Drm`; `Entry::tuning` replaces `Entry::mode`.
- Marked by the lines (`tuning::explicit`): `USB` / `LSB` in Days, `-CW` CW, `-HF` the HFDL type, `-TS` AM. `-TY` is decided by the name (fax, RTTY), else USB.
- Else `tuning::infer(khz, name, special language)`, in order: the name names a decoder (`Fax` / `WeFax` / `Meteofax` FAX, `NAVTEX`, `RTTY`, `HFDL`, `DIGITAL` DRM); a mode (`USB`, `LSB`, `AM`); utility words (Volmet, Aeradio, Coastguard, Coastgd, USCG, Wx, Navy, Ny, Military, Kystradio, Maritime, Marine, Meteo, Control, Rescue, Spy Numbers, Marker, Harbor, Air Force...) USB; broadcaster words (Voice, Sound, Int., pirate, jammer, Free, FEBC, TV, Bc, Shortwave, World, Trans World, a name starting `Radio` / `R.`) AM; a coast station's name (`<place> Radio`, `<place> Radio XVG`, `Romaradio IAR`, `Puerto Montt R.`) out of the broadcast bands USB; last the band: the ITU maritime and aeronautical mobile bands (with the MF coast band 1606.5-2850 kHz) USB, else AM.
- On the B26 file (3,336 entries): AM 2019, USB 918, LSB 4, CW 120, HFDL 124, FAX 78, DRM 64, RTTY 6, NAVTEX 3. Known misses: a few utilities inside a broadcast band (VFF Iqaluit Radio on one frequency, Ejército del Aire), the data signal EFR Teleswitch as USB, a pirate named `<x> Radio` out of band as USB.
- Tuning: the VFO switches to the station's type with no settings of its own, so the VFO keeps its saved settings of that type (FAX on the published frequency, as EiBi lists it; HFDL decodes the channels within its span around the frequency); Voice gets the mode with its defaults. A type not usable here (its library missing) is Voice in the mode it is heard in (fax and teletype USB, DRM AM). A copy to the bookmarks gets the type's defaults. The Details' `Mode` row shows the tuning, and `Type` names HFDL, RTTY and DRM stations.
- Tests: `eibi::tuning` (the B26 names: utilities, broadcasters in and out of band, decoders, the marks), `modes_from_the_lines`, `tuning_a_utility_or_a_fax_station_by_its_name_and_band`; `tests/eibi_b26.rs` `the_b26_stations_tunings` (ignored, the user's file; `EIBI_LIST=1` lists every station's tuning).

### 54.14 Strip, navigation and the frequency search (0.5.11-b, 2026-12-09; CONFIRMED 2026-12-10)
User request: `On strip` in the panel, a switch against tuning by accident while looking through the stations, a frequency search in the Manager, and all searches together.
- The panel's second row: `[ ] On strip [ ] Don't navigate` (the full row needs 31 columns: in the default 32-column panel, 30 inside, the second label reads `No navigate`, narrower `No nav`; the Manager and the help say `Don't navigate`). `StationsField::Checks`, `StationsButton::{OnStrip, NoNavigate}`; Up/Down pass through it between the buttons and Find, Left/Right stay on the row, ENTER or a click toggles. The module is one row taller (`MODULE_ROWS`).
- `Don't navigate` (`StationsConfig::no_navigate`, saved): a click on the selected row or ENTER, in the panel's list and in the page's table, only selects the station. A station's label on the strip always tunes: the strip is for tuning. It is about the VFO only: the open page still follows the module's selected station, and the panel's second click or ENTER (`StationsRequest::Show`) puts the page's cursor on it again even after the page was moved by hand. F6 (Tune) still tunes, in the panel and in the page: it is a separate, deliberate action. The page's settings row shows it too: `[File…]  [Update]  [x] Lookup  [ ] On strip  [ ] Don't navigate  Time: [UTC]`.
- The page's frequency row, under Name: `Freq: [9410  ] kHz  [ ] ±5 kHz`. Digits only (up to 5, kHz); empty means any. Without `±5 kHz` it shows the stations on that frequency (within 0.5 kHz), with it those within 5 kHz. `PageFind::Freq` is last in the TAB order of the filters; F2 (or a click) toggles `±5 kHz` (`PageState::freq_wide`, not saved).
- Every filter set applies at once (AND): name, language, on air now or at a time, and the frequency. Following the module's station clears them all when they hide it (54.12), the frequency too.
- Tests: `the_page_filters_by_frequency_and_all_filters_combine`, `the_checkboxes_row_takes_the_keys_and_dont_navigate_stops_enter`, `dont_navigate_keeps_clicks_and_enter_on_the_page_from_tuning`, `rows_put_the_distance_on_the_right` (the new row).

## 55. Version 0.4.50-b: the user arranges the left panel (DONE, CONFIRMED 2026-12-07)

User request (2026-12-06): the modules in any order, without more controls in their crowded frames; an arranging mode with arrows.
- The order: `NavState::order` (`ui::nav`, `DEFAULT_ORDER` the built-in one: Source, Radio, Bookmarks, Stations, Schedule, Report, Bandplan). The panel (`ui::panel::{module_heights, slot}`, `render_left_panel`) draws in it and TAB goes Global, the modules in it, the Work Area. The Radio module (all its VFO blocks) is one unit; the VFOs' own order is not changed here.
- Saved as `panel_order` in the config, by name (`Focus::name`), empty for the built-in order. Read forgivingly (`order_from_names`): unknown names and repeats dropped, a module not listed (one added later) goes after the module it follows in the built-in order.
- The mode (`src/arrange_app.rs`): `A` or the Global bar's `[Arrange]` (between `Panel` and `[?] Help`; `[Done]` while arranging) starts it on the focused module, else the top one. Every module is its title line (the Radio module too, `Radio [Master]`), ` ▲ ▼ ` at its end (`HitTarget::ArrangeMove`), the picked one in the focus style; the status bar shows the keys (`arrange_app::HINT`). Tab / Shift+Tab (and Home / End) pick, Up / Down move the picked one (stopping at the ends), `R` the built-in order, ENTER or `[Done]` keeps, Esc puts back the order and the focus from before. Other keys do nothing; `q` keeps the order and quits as usual. A click on a title picks it, on ▲ / ▼ moves that module; other clicks do nothing; the wheel scrolls the panel. The modules' own folded or open state is untouched, so they open again as they were.
- Alt+Up / Alt+Down move the focused module without the mode when nothing is open over the panel; elsewhere they are plain Up / Down (some terminals keep these keys).
- Help: `A` and `Alt+↑/↓` in Global, a section "Arranging modules".
- Tested: `ui::nav` (`tab_follows_the_users_order`, `the_saved_order_is_read_forgivingly`), `arrange_app` (keys, Esc, ENTER, `R`, the config round trip, Alt+arrows), `ui::mouse` (`arranging_with_the_mouse`).

## 56. Version 0.5.0: the ShellSDR Client for Windows (DONE, RELEASED)

User request (2026-12-06): for Windows only a network client: no ShellSDR screen of its own, a form for the server and token at start, then the remote ShellSDR; a list of configured servers, each named by the user ("ShellSDR on XXX running HFDL"); a GitHub workflow building a self-contained Windows installer and uninstaller (`opus.dll` in it, nothing for the user to install); the client also in the Linux packages, built by `tools/dev build`. Development without a Windows machine: cross-built on Linux, tried by the user in a Windows 11 VirtualBox guest.

### 56.1 The client (`src/gui/client.rs`, `src/bin/shellsdr-client.rs`)
- A second program, `shellsdr-client` (cargo feature `gui`), a window and nothing else: it drives `remote::viewer::Viewer` directly, no `AppState`, no engine. On Windows a window program (`windows_subsystem = "windows"`, no console); an error before the window opens goes to `client.log` beside `client.toml`. `--version` prints the version.
- The server list (`HostForm`, tested without egui): on the left the saved servers (name, address under it), `[New]`, `[Delete]`; on the right `Name`, `Address` (host or host:port, 7373 by default), `Token` (dots, `show`), `Audio` (`NET_BITRATES`), `[Connect]`, `[Save]` (when the form differs from the saved one). A click selects, a double click or ENTER in Address / Token connects. `[Connect]` saves a server with a name (new or over the selected one) and uses one without a name as typed. Values are trimmed; no address: says so.
- Saved in `client.toml` in ShellSDR's config folder (`directories`: `%APPDATA%\ShellSDR` on Windows, `~/.config/ShellSDR` on Linux; written atomically): the servers (tokens in plain text, as the Network source's profile), the one picked last (the form opens on it), the window and text size.
- Connecting: `Viewer::connect` (the network part: connect, the window request, the server's answer) runs on a thread, the window shows `Connecting to <name>…` with `[Cancel]`; `Pending::start` then starts the audio output and the reader on the window's thread (cpal's stream is not `Send`, so `Viewer::open` was split in two; `open` is `connect` + `start`). A refusal or failure comes back to the list with `<name>: <reason>`.
- The audio output (`engine::audio::AudioOutput`, for every front): opened at the requested 48 kHz, and if the device refuses it (found on Windows 11 in VirtualBox: shared-mode WASAPI takes only its mix rate, here 44.1 kHz; "The requested stream configuration is not supported by the device"), at the device's own rate with the mono stream resampled linearly (`Resampler`, a pass-through at equal rates). A failure of both says `audio output: <reason>`. Test `resampling_keeps_the_rate_and_the_shape`.
- Connected: a bar of egui widgets on top (`[Disconnect]`, the name and the server's host, `Link <speed>`, the audio's compression as a menu changing it while connected, `Mute`, a volume slider, a refused change's note), the shared screen under it (`gui::screen`: the cells, the plots and pictures, and the keys, clicks and wheel as terminal events, shared with `--gui`). The grid's size follows the window (`Viewer::resize`); `Ctrl+=` / `Ctrl+-` / `Ctrl+0` the text size. The audio choice made in the bar is kept in the saved server at `[Disconnect]`. A link the server closes comes back to the list with the reason.
- The window: on Windows the wgpu renderer (Direct3D 12, with its software fallback) instead of glow, as Windows without a GPU driver (a virtual machine too) offers only OpenGL 1.1; Linux keeps glow. The monospace font, DejaVu Sans Mono, is now built in (`assets/fonts/`, its licence beside it) for both windows, instead of read from `/usr/share/fonts`.

### 56.2 Building for Windows
- Cargo feature `soapy` (default) holds the `soapysdr` dependency; without it `source/soapy_none.rs` stands in for `source/soapy.rs` (no devices, `open` fails, uninhabited types), so nothing else changes. The Windows build: `--no-default-features --features gui --bin shellsdr-client`.
- Linux-only places get a Windows version: the local time and its offset from jiff's system time zone (`bookmarks::model::local_hhmm_now`, `schedule::window::local_offset_min`), the health readings (`disk_free`, `clock_synced`, `rss_kb`) None; the display check before a window opens only on Unix. Opus on Windows is `opus.dll` beside the program, loaded by its full path only.
- `Cargo.lock`: `gpu-allocator` (wgpu's Direct3D allocator) was resolved to `windows` 0.54 (cpal's) while wgpu-hal uses 0.62, which does not compile; it is pinned to 0.62 in the lock file (its range allows both). A `cargo update` must keep that.
- `build.rs` (Windows targets only): the icon (`assets/windows/shellsdr.ico`, from the SVG) and the version information as a resource of `shellsdr-client.exe`, with MinGW's `windres`.
- `tools/dev build [release|debug] win64` (also in `all`): `docker/Dockerfile.win` (Ubuntu 24.04, MinGW-w64, Rust with `x86_64-pc-windows-gnu`, NSIS, and `opus.dll` built from the Xiph 1.5.2 source checked against its SHA-256, without the stack protector so it needs only `KERNEL32` and `msvcrt`), then the stage (the `.exe`, `opus.dll`, the icon, `README.txt`, `COPYING.txt`, `licenses/` with Opus' and DejaVu's, all CRLF), `dist/ShellSDR-Client-<version>-win64-setup.exe` (`assets/windows/shellsdr-client.nsi`) and `dist/ShellSDR-Client-<version>-win64.zip` (the folder `ShellSDR Client`). The build prints the DLLs the `.exe` and `opus.dll` import (Windows' own only).
- The installer (NSIS, Modern UI): for the current user, no administrator rights, `%LOCALAPPDATA%\Programs\ShellSDR Client`; pages welcome, licence (GPL), components (the client; a desktop shortcut, optional), folder, progress, finish (start it); a Start menu shortcut; the uninstaller in Settings > Apps (`HKCU\...\Uninstall\ShellSDRClient` with the version, the icon and the quiet uninstall). The uninstaller removes what was installed and asks whether to remove the saved servers (`client.toml`, `client.log`; silent: kept). Not signed: SmartScreen says "unknown publisher".
- The Linux packages (`tools/dev build`, `deb`) build and carry `bin/shellsdr-client` too, with a menu entry `shellsdr-client.desktop`.
- GitHub workflow: job `windows` (Ubuntu, `tools/dev build release win64`, the installer and the zip as artifacts) and `windows-install-test` (Windows: a silent install, the files, the shortcut and the Apps entry, `shellsdr-client --version`, the zip's `opus.dll`, a silent uninstall removing the folder and the entry); a release tag attaches both. The Linux install test also runs `shellsdr-client --version`.
- The VFO-type libraries in the workflow: `assets/lib/` is git-ignored, so the workflow had neither library and `tools/dev` packed without them (the FAX and DRM types unavailable). The build job now checks out `darauble/radio_fax_decoder` at `FAX_REF` and `darauble/DBL-DRM` at `DRM_REF` (workflow `env`, the libraries' release tags `v1.3.0` and `v1.0.0`) into `.deps/` and sets `FAX_DIR` / `DRM_DIR`; a tarball without `lib/shellsdr/libfax.so.1` or `libdbldrm.so.1` fails the job, and the install test checks both in `/usr/lib/shellsdr`. A newer library: tag it in its project, change the ref.

### 56.3 Not in this version
- The full ShellSDR on Windows (section 50), signing the installer, an arm64 Windows build, an MSVC build.
- Tested: `gui::client` (`servers_are_added_changed_and_deleted`, `connecting_saves_a_named_server_only`), the remote tests through the split `Viewer::open`; the Windows build and packages built here; not run here on Windows (the user's VirtualBox guest and the workflow's Windows job).

## 57. Version 0.5.4-b: a scheduled job's recordings folder (DONE, CONFIRMED 2026-12-10: tested with real recordings)

User request (2026-12-07): in a scheduler job, a field to override the VFO's recordings folder; empty, the VFO's folder is used; with a folder browser to choose it.

- `Job::rec_dir` (string, saved in the schedule file; older files lack it: empty). Only a Record job has one (Tune only and Turn VFO off save it empty). Recordings folders are per VFO type (`Dir:`, `rec_dirs`), so "the VFO's folder" is the folder of the type the job runs as (its bookmark's).
- The editor: a `Folder` row after `Baseband` (`SchedEditorField::RecDir`, disabled and drawn `-` unless Record). Empty: `the VFO's: <folder of the bookmark's type> [..]` (dim); set: `<folder> [..]`, shortened from the left. ENTER or a click opens a folder prompt (`PromptTarget::SchedRecDir`, "This job's recordings folder (empty: the VFO's)") with `[Browse…]` (F3): the folder dialog of 0.4.42, starting at the typed folder, or at the type's folder when empty. An empty prompt clears the folder. `~` means the home folder.
- The run: `start_job_on_vfo` sets the VFO's runtime `Vfo::rec_dir` with the Record job's folder (None when empty); `RadioModule::stop_recording` and a Stop by hand clear it; back-to-back jobs set their own. `AppState::recording_dir()` (the job's folder, else the type's) is where the run loop opens the recording's files: the WAV writers (native audio, baseband, minimized), the FAX pictures and the Digital Markdown. A `(own)` job's VFO gets it the same way.
- Not affected: the message day files (DSC, NAVTEX, HFDL, RTTY: their `Messages` folder or the type's folder), F2 saves, the Report's disk check (the type's folder).
- The VFO panel shows `Job: <folder>` in place of `Dir: <folder>` while a job's folder is in use.
- The Schedule page: the editor replaces the details below the job table (spec 19.5); with the new row it no longer fits there on a 40-row terminal, so it is drawn over the page when the space below is shorter than it.
- Compatibility: an older ShellSDR reads a schedule file with `rec_dir` (the field is ignored) and drops it when it saves the file.
- Tests: `a_record_jobs_folder_round_trips_and_tune_only_has_none` (editor), `a_record_job_records_into_its_own_folder` (the prompt, `[Browse…]` and Cancel, Apply, the folder while it records and after, empty, Stop by hand).

## 58. Version 0.5.4-b: the Report counts DSC distress and urgency only with a good ECC (DONE, CONFIRMED 2026-12-07)

User request (2026-12-07): include a DSC urgency or distress call in the Report only when its ECC is good.
- `ReportedCall::ecc_ok` (the call's ECC matched, `Message::ecc.ok`). `report_app::dsc_call_counts` decides how a call counts. A distress or urgency call with a good ECC counts as before: its severity, and a Warning event (`DISTRESS from ... on ...`). With a failed ECC it still counts as a DSC message, but not under its severity; it counts as garbled instead, and raises no event.
- Because the event is gone, so are what follows from it: the event hook (`hook_dsc`), the log line, the midnight report's warnings and the phone status page's feed and red dot.
- Other severities count as before, whatever their ECC. The DSC view, its alerts (banner, bell, desktop notification) and the day files are not changed: they show every call with its ECC.
- Test: `dsc_distress_and_urgency_count_only_with_a_good_ecc`.

## 59. Later: usability from the 2026-12-07 review (PLANNED)

From the review of Step 3.7's leftovers. Not scheduled into a version yet.
- **59.1 The left panel scrolls its whole range.** On a small window the left panel's scrollbar shows, but the wheel and the keys do not always reach every part. The cause is probably the guard that keeps the focused field visible (`AppState::reconcile_left_scroll`): with the first module (Source) focused it pulls the view back, so the panel cannot be scrolled past the focused field. That looks like a bug. The user's scrolling must reach the whole range; the guard should bring the focus into view only when the focus moves, not undo the user's scroll. Dragging the scrollbar is not wanted.
- **59.2 Scrollbars on the lists and details that scroll.** The DSC, HFDL, NAVTEX and RTTY message lists, and the message details, scroll but show no scrollbar, so the user cannot see where in the list they are. Show a scrollbar (as the left panel's) when the content does not fit; none when it fits.
- **59.3 The spectrum dB range: a control and a slider.** Keyboard first: a control (as the other steppers, `[◂ ▸]` buttons) for the top and bottom of the dB range of the spectrum and the waterfall; then a slider that can be dragged with the mouse.
- **59.4 The spectrum dB range is saved** in the profile and restored at start (it resets now).
- **59.5 Three tuning modes, and the wheel moves the spectrum.** The Global `[Center/Free]` button becomes a cycle `[Center] → [Pan] → [Free]` (a saved `Free` stays Free). Over the spectrum and the waterfall:
  - **Wheel** moves the spectrum (the center) by the active VFO's step.
  - **Shift+wheel** tunes the active VFO by its step; the spectrum stays (as the wheel does in Free mode now).
  - **Ctrl+wheel** zooms, as now.
  - **Center:** the active VFO sits in the middle, so the wheel and Shift+wheel do the same: the VFO is tuned and the spectrum follows (as now). The exception is an active secondary VFO that is off center: then the wheel moves the spectrum and Shift+wheel tunes only that VFO.
  - **Pan:** the wheel moves the spectrum and every VFO with it: they keep their place on screen and their frequencies change by the same step. That includes a VFO that is recording, run by a job or on a DSC channel (the user's decision, 2026-12-07).
  - **Free:** the wheel moves the spectrum; the VFOs keep their frequencies, so their markers slide; one pushed past the edge rides along at the edge (as retuning the center does now).
  - Clicks, bookmarks and the `Freq:` field tune as now; in Pan they tune as in Free (only the VFO moves; at the span's edge the source retunes, SDR++ normal tuning).
  - DONE in 0.5.12-b (AWAITING REVIEW). `TuneMode::Pan` between Center and Free (`toggle_tune_mode` cycles; serde keeps `Center` / `Free` as before). `AppState::wheel_plot(dir, tune)`: Center with the active VFO exactly on the center tunes it (`wheel_tune_in(.., Center)`, the spectrum follows) with or without the modifier; otherwise the modifier tunes in Free style (`tune_active_in(.., Free)`, SDR++ normal tuning at the edge) and the plain wheel moves the center by the active VFO's step (`wheel_pan`, clamped to the device band): Pan carries every VFO (`RadioModule::shift_all`), Free and off-center Center keep them (`user_center_moved`). The wheel's center moves are not snapped to the step's grid, so the VFOs keep their place exactly. `MouseInput::shift` is Shift or Alt (some terminals keep Shift+wheel for scrollback); the window also takes a sideways scroll with Shift as Shift+wheel. The global center field (digits) keeps Free's rule in Pan.
  - Tests: `the_wheel_in_pan_moves_the_spectrum_and_every_vfo`, `the_wheel_in_free_moves_the_spectrum_under_the_vfos`, `the_wheel_in_center_tunes_a_centred_vfo_and_moves_the_spectrum_off_it`, `shift_wheel_over_the_spectrum_tunes_by_the_step`, `shift_and_alt_both_count_as_the_tuning_modifier`, the toggle tests.
- **59.6 AM with the AGC off: a manual gain.** With `AGC: Off` nothing amplifies the AM envelope, so a station at -50 to -70 dBFS comes out 40 to 60 dB quieter than with the AGC (the 2026-12-07 review). When the AGC is Off, the Voice VFO shows a `Gain:` stepper in dB (keyboard and wheel as the other steppers, `[◂ ▸]` for the mouse), saved per VFO and in bookmarks, applied after the detector. Its default puts a typical station near the AGC's level.
- **59.7 Voice modes as radio buttons.** The Voice VFO's mode is picked from buttons shown all at once, as in SDR++, three to a row: `(•) NFM ( ) WFM ( ) AM` / `( ) DSB ( ) USB ( ) LSB` / `( ) CW`. One click changes the mode, without the list popup (in a big window the popup is far from the panel). Keyboard: the buttons are one field; Left/Right step the mode as now, Enter is not needed. The rows replace the `Mode:` picker in the panel; the bookmark editor keeps its own control.
  - DONE in 0.5.10-b (CONFIRMED 2026-12-10). A schema hint, not Voice code: a `choice` field may carry `"radio_columns": n`, and the VFO panel draws it as radio buttons, `n` to a row, the labels padded so the columns line up; Voice's `mode` has `3`. Such a field is one field over several rows (`RadioModule::field_rows`, `field_span`, `content_rows`): the block's height, the focused field's span for scrolling and the click rows count its rows. A click on a button (`HitTarget::RadioOption`) selects the field and picks that option; a click between buttons only selects the field; the wheel over a selected button row steps as Left/Right. Enter opens no picker. Other choices (AM AGC, the other types' choices) keep their `Label: value` row and popup.
  - Tests: `the_voice_mode_is_three_rows_of_radio_buttons`, `the_mode_radio_buttons_open_no_popup`, `enter_on_the_mode_buttons_does_nothing`, `clicking_a_mode_button_applies_it_at_once`, `the_wheel_over_the_selected_mode_buttons_steps_the_mode`; the popup tests now use the AM AGC picker.
- **59.8 Pixel-precise click-to-tune in the window.** In the graphical window (local or remote) a click or wheel in the spectrum or the waterfall is sent as the cell under it, so it tunes only as finely as a terminal cell, coarse in a big window. Send the position within the cell too (the fraction of the cell's width), so the sharing side tunes to the frequency under the pixel (snapped as now). The terminal is not changed.
- **59.9 Up to 8 VFOs.** DONE in 0.5.11-b as 12 (the user's decision, 2026-12-09); the DSC status box keeps its row cap; the HFDL warning is not done. `MAX_VFOS` from 4 to 8 (the user's Pi 3 test, 2026-12-07: four run, so eight are worth allowing). Everything sized for four follows: the left panel's VFO blocks, the DSC status box (now at most 4 rows), the scheduler's own VFOs, the remote's overlays, the status page. A warning when a third HFDL VFO is added or enabled (HFDL costs about 50 % of a Pi 3 core at 2 MHz), as the DSP load notice does.
- **59.10 FAX losing samples under load.** On the Pi 3 at 2 MHz with DSC, NAVTEX, HFDL and FAX, a FAX picture was garbled by lost samples. Find where they are lost (the source's drops, the FAX chain falling behind, the decoder's queue), and make the FAX picture keep its line timing through a short gap instead of slanting or garbling. To check with the load figures of `examples/vfo_load.rs` and the Report's drops.

## 60. Version 0.6.0: the 2G ALE VFO type (DONE, RELEASED 2026-12-10)

Asked 2026-12-08: 2G ALE moves up from the ideas of section 32 (32.4) to be the feature of 0.6.0; the steps on the way are betas `0.5.x-b`. Also in DSQrust, on one audio channel, following the files ShellSDR writes. The screens are in `mockups/ale-monitor.txt` (Calls, Stations, Networks and the VFO block; its addresses and channels are made-up examples). Facts on the signal are from memory and are checked against MIL-STD-188-141 in step 1.

### 60.1 What the user gets
- An `ALE` VFO type that decodes **every known ALE channel inside its span at once** (the HFDL way), on USB (or LSB for the few networks that use it, 60.10). Several ALE VFOs feed one service and one list, as DSC's do; the channels box names the VFO of each channel.
- The calls as a list: `SOUND` (a station announcing itself: `TWAS` / `TIS`), `CALL` (`TO` ... `TIS`), `AMD` (a short text), `LQA` (link quality), with time, channel, from, to, network and the distance. Soundings are most of the traffic: `[x] soundings` in the status line shows or hides them; they are always kept.
- Who they are: networks and their known stable stations from **lists downloaded from the web** (`[Update]`, as EiBi in section 54), a built-in seed so it works offline, and the user's own channels and stations.
- A Stations view (address, network, who and where, km, heard, last, channels, SNR; `★` watched), a Networks view (on or off, channels, in span, heard), a Channels view (each channel's state and traffic by hour: a propagation picture).
- Watch (F4) on an address: a banner, the bell if on, a desktop notification if on, as HFDL's watched aircraft.

### 60.2 The signal and the decoder (checked against the standard in step 1)
- 8-FSK, tones 750 to 2500 Hz in 250 Hz steps, 125 Bd, 3 bits a symbol (375 bit/s), on USB.
- A word is 24 bits: a 3-bit preamble (DATA, THRU, TO, TWAS, FROM, TIS, CMD, REP) and three 7-bit characters (addresses from the 38-character basic set, AMD text from the 64-character set). Each 12-bit half is Golay (24,12) coded, the two interleaved into 49 bits with a stuff bit, and every word is sent three times; a bit is the majority of its three copies.
- The receiver: the channel at about 8 kHz, the eight tones measured each symbol (64 samples), the symbol timing searched over the 64 phases and held while words keep decoding, Golay correction, the majority vote, the word stream to calls. The error count per call (words corrected, words lost) is kept as its quality.
- References for the receiver: LinuxALE and KiwiSDR's ALE_2G extension (GPL, compatible with ShellSDR's GPL-3.0-or-later; their licences checked in step 1), PC-ALE's documentation for the call structure. Ported or written from the standard, test-first, as NAVTEX was from fldigi.

### 60.3 Channels and span
- The span is the receiver's band, as HFDL's: no limit of the type's own. The channels whose 3 kHz passband lies inside 90 % of the band are decoded; the channelizer is HFDL's (`hfdl::rx::Channelizer`, moved to a shared place): one forward FFT for the whole band, each channel a small inverse FFT. Its cost grows with the sample rate, not the channel count.
- One channel is light (estimate 0.3 to 0.5 % of a Pi 3 core; measured in step 2 with `examples/vfo_load.rs`). A limit of **64 channels per VFO** guards a Pi against a huge list: `64 of 71 channels: switch networks off or narrow the span`. The figure is fixed from the step 2 measurement.
- The VFO block shows the count: `Span: 2 000 kHz (5 channels)`, and the networks switched on with a channel in the span, `Networks: [HFGCS,HFLink,+2]` (as many as fit, ENTER or a click opens the Networks tab; 0.5.14-b). No `Soundings` row (the user's decision, 2026-12-10: `[x] soundings` in the status line is enough). Which channels: those of the networks switched on, and the user's own (Settings). A channel is the dial frequency (USB), as the lists give it.

### 60.4 Records and files
- A call is assembled from the word stream: it ends at a gap of more than 2 words or a conclusion (`TWAS` / `TIS`). Kinds: SOUND, CALL (individual, net or group by its addresses), AMD (the `CMD AMD` text), LQA (the `CMD LQA` values), and OTHER for the rest (the words kept).
- A record per call, a line in the day file `<dir>/YYYY-MM-DD.ndjson` of the messages folder (default `~/ShellSDR/ale`, local date as the others), marked `"mode":"ale"`: UTC, the VFO, the channel (kHz), the kind, from, to (one or more), the AMD text, the LQA values, the words (preamble and characters), SNR, words corrected and lost, the network and station as resolved when written (re-resolved when read, as NAVTEX's stations are).
- Today's list follows the day file (other programs, a second copy, DSQrust), turns at midnight; other days by date. The Native recording is this file, always on, as RTTY's.
- The same records are what DSQrust writes and reads (60.9).

### 60.5 Networks and stations: the lists from the web
- The folder `<dir>/lists/` holds one file per network, `<name>.json`: the name, what it is, the source and its date, the channels (kHz, a label) and the stations (address, who, place, latitude and longitude when known, a note). `own.json` is the user's (channels and stations added in Settings or with a key from the Stations view).
- A built-in seed of the well documented networks (for instance the US Air Force's HFGCS, the amateur HFLink channels, the ICRC and others with published lists), written into the folder on first use, so the type works without the web.
- `[Update]` (Tools menu and the Networks view's footer) fetches the lists from their sources, as EiBi's `[Update]`: user-triggered only, never in the background; the program identified, a timeout, the last good copy kept when a fetch or a parse fails, the date shown (`updated 2026-12-01`). Sources to be checked in step 1 for what they publish, its format and terms:
  - As checked in step 1 (60.10): KiwiSDR's `ALE_nets.cjson` (networks and channels), Utility World's ALE list (who the addresses are) and HFLink's channel matrix (the amateur channels). RadioReference's wiki, planned first, is closed to programs (members only) and holds only links.
  - Further lists the user names (a URL in Settings with one of the parsers above, or a file in our own format).
- Distance: from the station's position when the list has one; for an amateur call sign from a grid locator if a list or the user gives one, else from the call sign's prefix (a built-in ITU prefix table, country centre) shown as approximate (`~1100`); for a station whose network has a known hub, the hub's (marked in the detail: `to Geneva, the network's hub`). Unknown: `-`.
- **Stable stations learned from what is heard**: the Stations view counts each address over the day files (days heard of the last 7 and 30, soundings a day, its channels and hours). An address heard on 3 or more of the last 7 days is marked regular (`●`), whether a list knows it or not; `+` adds an unknown one to `own.json` with a name the user types. So the program builds its own picture of which stations are on the air, and the downloaded lists give them names.
- An address in no list shows `(?)`; one in two networks shows the first network switched on, the detail lists both.

### 60.6 The view
As the mockup, in the style of the HFDL view: the F9 menu bar (View, Filter, Stations, Tools, Help), the status line (calls, channels in span and busy, stations, AMD, `[x] soundings`), the channels box in two columns (VFO, kHz, network, state `idle` / `▶ SOUND` / `▶ CALL`, calls, last), the tabs Calls / Stations / Networks / Channels (F3 cycles), the watch banner, the list with the detail beside or below (F6), the F-key bar `1Help 2Save 3View 4Watch 5Copy 6Detail 7Search 8Follow 9Menu`. The detail of a call: kind, from and to with who they are, the AMD text, the words, channel, network, signal (SNR, words corrected), distance, UTC and the list the names came from. Filters: kind, network, address, AMD only, watched only. Mouse as the other views. The Report and the status bar show a watched address as HFDL's watched aircraft.

### 60.7 Around it
- The Report: `ale.*` counters (calls, soundings, AMD, LQA, stations heard, channels heard), the `ALE` log category (watched addresses heard, AMD texts as info), the hook switch `on ALE watch`, "nothing decoded" warnings as for the others.
- The scheduler tunes ALE like any type; the remote and the window carry it (a new wire tag, version-gated as before); the phone status page lists the last calls; EiBi's `eibi::tuning` maps lines marked ALE to the type.
- Several ALE VFOs: one service, the channels merged by frequency (as HFDL's), each call keeping its VFO.

### 60.8 DSQrust
DONE in DSQrust (the user's note, 2026-12-10): ALE is implemented there.
- The `ale` module shared as `navtex` and `rtty` are (built once, the same code in both).
- **Decoding**: one audio channel (USB, the usual 3 kHz audio from a radio or a sound card, `capture` as DSC's), so one ALE channel at a time; the frequency typed in for the records. Several sources at once, each with its own receiver, as NAVTEX's.
- **Following ShellSDR**: an ALE tab that reads and follows the day files in ShellSDR's ALE folder (as the DSC, HFDL, NAVTEX and RTTY tabs do), so DSQrust shows what ShellSDR decodes over all its channels.
- The lists: the same `lists/` folder and format, the same `[Update]`.
- The tab: the list, the detail, Stations and Networks, search, filters, the calendar of days, watch; the map with the stations of known position, lines to HOME and the channel each was heard on.
- In DSQrust's `PLAN.md` section 8.

### 60.9 Steps (each a beta `0.5.x-b` for the user's review; 0.6.0 when all are done and tried live)
1. [x] Research and the conformance set (2026-12-08, as researched in 60.10; the user's recordings still wanted): the standard's facts (tones, word format, Golay, interleaving, the character sets, the call structure), the licences of LinuxALE and KiwiSDR's ALE_2G, recordings (the user records a few ALE channels as baseband and audio; public samples such as sigidwiki's), a modulator of our own from the standard for synthetic vectors; the list sources checked (60.5) and the seed written.
2. [x] `ale::modem`: the 8-FSK receiver, symbol timing, Golay, majority, words; tests on synthetic words (with noise and offset) and the recordings; CPU per channel on the PC and the Pi 3; the channel limit fixed.
   As built (2026-12-08): `ale::modem::Modem` takes complex samples at 8 kHz (the USB channel, tones at +750 to +2500 Hz; `process_real` for audio; LSB is the conjugate), `Modem::with(offset_hz, Thresholds)`. The eight tones over the last 64 samples at every sample (a running sum of the products with a phasor per tone, summed afresh every 1024 samples), so each of the 64 timings has its own symbols; after each symbol of a timing its last 49 symbols are voted and Golay decoded. Taken: without a word to follow at least 30 unanimous votes of 48 and at most one bit corrected a half; one word period (3136 samples, +/- 4) after the last word at least 20 and at most 2. Characters must fit the preamble: addresses Basic 38, DATA / REP / CMD Expanded 64, other characters (binary commands, DTM) only while following with at most one correction. Of the timings decoding a word within a symbol the best (votes, corrections, tone SNR, nearness to the expected time) is kept; no word may overlap the last. `RxWord`: the word, its end sample, unanimous votes, corrections, SNR. Measured: the user's two soundings decode in full (every vote unanimous); sigidwiki's sample gives all 56 words (a DTM message with CRC words, not AMD); on synthetic frames over white noise every word is kept down to -7 dB SNR in 3 kHz, 24 of 38 at -8, 4 at -9, and no wrong word at any level (3 corrections a half allowed wrong words near the limit, so following allows 2); two minutes of noise give none. CPU: 0.14 to 0.21 % of one PC core per channel (`cargo run --release --example ale_wav -- in.wav [offset_hz] [repeat]`). On the Pi 3 (2026-12-08, the user, `ale_wav tests/data/ale/ale_11226_PLA_20261208T111909Z.wav 0 100`, cross-built with `release` in the arm64 image, since the Pi runs out of memory compiling with LTO): 0.58 % of one core per channel, the same 20 words. So 64 channels cost about 37 % of one of the Pi's four cores for the receivers: the limit stays **64 channels per VFO**; the channelizer's share is measured in step 5. Not done: an AFC (a mistuned channel works to about +/- 40 Hz).
3. [x] `ale::call`: words to calls, kinds, AMD text, LQA, addresses; `ale::record` the NDJSON line round trip.
   As built (2026-12-08): `ale::call::Calls` takes `RxWord`s (`push`, `tick(now)`, `close`, `take`) and gives `Call`s. A frame ends after more than two missing word slots, or when TO / THRU follows its conclusion (the answer is a call of its own). Addresses: the first word, then DATA and REP alternately; an address whose last word is stuffed with `@` is complete; REP right after a calling word, or after a complete address, is another address (group calls); the scanning call's repeated first word folds into the whole address. The caller: the conclusion's (or FROM's) address; of the versions heard in a repeated sound the one most supported, each counting for the longer ones it begins (a lost DATA word). Messages: CMD in Expanded 64 starts an AMD text (DATA and REP follow, trailing spaces trimmed); `a` is LQA (from the CMD word itself: reply, MP, SINAD, BER, 7 / 31 = none; `Lqa::ber_rate` from table A-XIII); `d` a DTM text; `x` to `{` CRC (skipped); others kept as `CMD` and hex. Kinds: AMD if a text, else LQA, else CALL if addresses were called, else SOUND (a conclusion alone, nothing stray), else OTHER (a frame caught in the middle). Each call keeps its words (at most 64, unprintable as `·`), words received, corrected and slots lost, and the mean SNR. `ale::record::Record` (`from_call`, `to_line`, `from_line`): `v`, `mode` `ale`, `utc`, `end`, `khz`, `vfo`, `kind`, `from`, `twas`, `to`, `amd`, `dtm`, `lqa`, `cmds`, `received`, `corrected`, `lost`, `snr`, `from_st` / `to_st` (address, net, who, place, lat, lon, km, approx; step 4 fills them), `rx`, `src`, `file`, `time_source`, `words`, keys always in this order; lines of other modes are skipped. `examples/ale_wav.rs` prints the calls too: sigidwiki's sample is an OTHER caught mid-frame from SHAEENQ2 and a call from SHAEENQ2 to USMANQ7 with the DTM text "WE ALSO PASSED MSG TO OUR SECTION ALREDY TODAY MORNING ABOUT HOLIDAY HERE"; the user's recordings are one SOUND each, nothing lost.
4. [x] `ale::lists`: the file format, the seed, own channels and stations, `[Update]` with its parsers, the prefix table, distances; the learned regular stations from the shared `regulars` module (section 61). As built: `ale::prefix` (`data/prefixes.csv`, the ITU series by their first one or two characters with the capital's position; `is_call_sign` as HFLink makes them, prefixed calls `VR2KQ6XA` included; `country` the longest series). `ale::lists`: `Network {name, what, source, date, sideband, note, hub?, channels, stations}`, `Station {address, who, place, lat?, lon?, grid?, note}` (`#` in an address any digit, the Utility World way); `Lists::load` writes the seed only into a folder that does not exist (a file the user removes stays removed), `own.json` first; `stations`, `networks_at` (±0.55 kHz), `resolve(address, khz, home)` into the record's `StationRef` (a network on the channel preferred; the position, else the grid's centre, else the hub, approximate when not the station's own or a square of 4 characters; an unknown call sign by its country, approximate); `add_own_station`, `add_own_channel`. `[Update]` = `lists::update(base, today)` (blocking, for a thread): KiwiSDR's cjson from its GitHub repository (one file `kiwisdr-<name>.json` per network, the ones it no longer has removed), Utility World part 2 (`utility-world.json`, one network of stations), HFLink's matrix (`hflink.json`, the ALE rows labelled `14B HFL`); each kept when the fetch or parse fails or reads too little (10 networks, 100 addresses, 10 channels); all three of the step-1 copies parse (53 networks, over 2000 addresses, 32 channels). `ale::regulars::sightings`: the caller of a line (tags `kind:`, `net:`, `who:`, `place:`, `to:`; the position only when not approximate; UTC hours). The Settings rows, the Tools menu and the Networks view's footer come with the view (steps 5 and 6).
5. [x] The `ALE` VFO type: the shared channelizer, channels in span, the limit, the processor, `take_data`, the wire tag; `ale::service` day files, follow, midnight, watch.
   As built (2026-12-08): HFDL's FFT channelizer moved to `dsp::band::Channelizer` (HFDL uses it from there; its coherence test went with it). `ale::rx`: `Channel {khz, lsb}` (the dial and the sideband; its tones' centre 1625 Hz above or below), `format_channels` / `parse_channels` (`9106.0,4632.0l`), `pick(all, vfo, span, center, rate)` (tones inside the span and inside 90 % of the band, the nearest 64 to the VFO when more, with the count of all), `Receiver` (the channelizer centred on each channel's tones, linear resampling to 8 kHz, the conjugate for LSB, `Modem::with(-1625 Hz)`, `Calls` per channel; `RxCall {channel, age_s, call}`, `ChannelStatus {channel, busy: the kind of the frame being heard, level_db}`); `Calls::busy`. The type `vfo::types::ale::AleType` (`ALE`): Span (10 to 20 000 kHz, default 1000, a bookmark field), Messages; the hidden `channels` the app writes; `dsp_settings` = span and channels; native always on (`ale`), snap 1 kHz; `AleProcessor` gives `DataItem::AleCall` and, every 0.5 s of signal, `DataItem::AleStatus`; wire tags 8 and 9 carry them as JSON (an older peer never runs an ALE VFO, so never gets them). `ale::service::AleService`: `AlePrefs` in the VFO's settings (`networks_off`, `watch`, `show_soundings`, `alert_sound`, `notifications`); `accept(Vec<Heard>)` makes the record (`Record::from_call`, resolved, `rx` = the location), appends it to `<dir>/<local date>.ndjson` and reads it back from the file, so the list is the day file's (another program's lines come in with `tick`; the new day at midnight when the clock moves; `show_day`); a watched `from` or `to` sets the banner, the bell and a desktop notification; filters (kind, AMD only, watched only, search words, soundings hidden but kept); `stations()`, `networks()` (with `Unknown`), the channels of each VFO with their states and today's counts and hours, `wanted_channels` (the networks switched on, own included), `toggle_network`, `add_own`, `add_own_channel`, `start_update` (the lists' `[Update]` on a thread), the detail, F2's file, the Regulars book. CPU (`cargo run --release --example ale_load -- [rate] [channels,...]`, on noise, PC): at 2 MHz the channelizer 1.4 % of a core with one channel and 3.8 % with 64, the whole receiver 2.5 % / 4.4 % / 14.1 % with 1 / 16 / 64 channels (0.16 % a channel beyond the channelizer); at 250 kHz 0.3 % / 3.1 % / 11.2 %.
6. [x] `ale_app` and `ui::ale_view` as the mockup: the four views, filters, keys, mouse, the banner and notifications.
   As built (2026-12-08): `ale_app` (`AleUi`, `AleCmd`, `FKEYS` `1Help 2Save 3View 4Watch 5Copy 6Detail 7Search 8Follow 9Menu`, `MENUS` View / Filter / Stations / Tools / Help; `sync_ale` keeps the one service while any ALE VFO is active or enabled, moves its clock with the wall clock outside playback, and gives each ALE VFO the channels of the networks switched on inside its span and the band (`rx::pick`), written into its `channels` setting when they change, with the notice `64 of 71 channels: switch networks off or narrow the span`; `ale_receive` turns `AleCall` into `Heard` with the VFO's name and the time (the file's during playback) and `AleStatus` into the channels' states; prompts `AleSearch`, `AleSave`, `AleWatch`, `AleAddOwn`, `AleOwnChannel` (`4632l Taiwan AF`), `AleLocation`, `AleDay`). Keys in the focused view: `r` Regulars (`s` `n` `p` there), `f` follow, `o` soundings shown, `k` the next kind, `m` AMD only, `w` watched only, `u` `[Update]`, `b` the bell, `a` acknowledge, `d` another day, `t` today, Enter (Calls: the detail; Stations and Regulars: their calls; Networks: on / off), Esc clears the filters. `ui::ale_view` (HFDL's layout): the menu bar with notices, the status line (`calls`, `channels: n in span (b busy)`, `stations`, `AMD`, `[x] soundings`, the filters, the day), the channels box in two columns (VFO, kHz with a gap `10 194.0`, an `L` for LSB, network, `idle` / `▶ SOUND`, calls, last), the tabs Calls / Stations / Networks / Channels (calls by local hour as a bar) / Regulars (the shared view, `ale::regulars`), the yellow watch banner, the detail beside or below (F6), the F-keys, the F9 menu; the mouse as HFDL's (`HitTarget::Ale*`: rows, tabs, banner, menu, the wheel). The bell joins DSC's, HFDL's and NAVTEX's. Tried: `ui::render`'s test through the app (the channel written for the processor, a call, the banner, the detail, the three views, a network switched off taking its channel away, the menu) and the user's two basebands through the type's processor as the engine builds it (`cargo run --release --example ale_iq -- in.wav [span_khz] [channels]`): `PLA` at 11:19:13 and `SL3ZXB` at 11:04:40, nothing lost, 0.2 to 0.3 % of a PC core at 250 kHz. Not done here: the VFO block's `Networks` row and its channel count (done in 0.5.14-b; the `Soundings` row dropped), the Report (step 7), the status bar's watched address (dropped, the user's decision 2026-12-10: the banner, the bell and the notification are enough), a live run of the program.
7. [x] The Report, the scheduler, the status page, EiBi's tuning, README, VERSION_HISTORY, LESSONS.
   As built (0.5.13-b, 2026-12-10): `ale::service::Reported` (calls; soundings, AMD, LQA; the addresses heard calling and the channels; a log line for each watched address heard, `WATCH ...`, and each AMD text, with the channel's Hz), taken by `report_ale` every Report tick and when the last ALE VFO goes (`sync_ale`). Report keys `ale.calls`, `ale.soundings`, `ale.amd`, `ale.lqa` (`ale.calls` hourly), `ale.stations` and `ale.channels` as maxima from `SeenKind::AleStation` / `AleChannel` (live only, as HFDL's and NAVTEX's); `Category::Ale` (`ALE`, info lines, the VFO named when there are several); the hook switch `on ALE watch` (`hook_ale`, on by default; it takes the `WATCH` lines, not the AMD texts); the Today and Month pages' `ALE calls` and `ALE stations` rows, the Markdown, the panel's line; `ALE` among the types whose silence is warned of. The scheduler needed nothing (a Record job on an ALE VFO holds its window as DSC's: `native_always_on`). The status page shows the ALE log lines through the Report's feed; it has no call list of its own. EiBi: `Tuning::Ale` for a name with the word `ALE`. Tests: `accepted_calls_are_counted_for_the_report`, `ale_calls_are_counted_with_their_stations_and_watch_in_the_log`, the hook filter test, `decoders_by_the_name`.
8. [x] DSQrust: the shared module, the audio receiver, the tab following ShellSDR's files, the lists, the map. DONE in DSQrust (the user's note, 2026-12-10): ALE is implemented there; see DSQrust's `PLAN.md` section 8.
9. [x] The user's live test (ShellSDR on the Pi 3 and the PC, DSQrust on a receiver's audio); then 0.6.0 (`release/v0.6.0`).
   Done (2026-12-10, the user): calls against a reference decoder, a wide span (many channels) on the Pi 3, and the day files across midnight and a restart all fine. 0.6.0 released.

### 60.10 Step 1 as researched (2026-12-08)
The standard: MIL-STD-188-141B appendix A (1999; HFLink's copy, `hflink.com/standards/ALE_standard_188_141B.pdf`), with NTIA TM-95-166 on the FEC. What it settles, and what changes in 60.2 to 60.5:
- **Tones** (A.5.1.2): a Gray code, so neighbouring tones differ in one bit: 750 Hz `000`, 1000 `001`, 1250 `011`, 1500 `010`, 1750 `110`, 2000 `111`, 2250 `101`, 2500 `100`; 6 to 20 whole cycles in 8 ms, phase continuous. A word with its three copies is 147 bits, exactly 49 symbols (392 ms); one copy is 16 1/3 symbols. The first bit of a symbol is its most significant.
- **FEC** (A.5.2.2): the Golay generator g(x) = x^11 + x^9 + x^7 + x^6 + x^5 + x + 1, the matrix of figure A-6, a code word data first (`data << 12 | check`). Word A is W1 to W12, word B W13 to W24, and **B's twelve check bits are sent inverted**. Sent A1, B1, A2, B2 ... A24, B24 and a stuff bit 0; the 49 bits three times; the receiver votes 2 of 3 over bits 49 apart and drops the stuff bit.
- **Word sync** (A.5.2.6.3): no sync bits; after every symbol the last 147 bits are tried: enough unanimous votes, both Golay halves decoded, an acceptable preamble and the characters in the right subset (Basic 38 for addresses, Expanded 64 in AMD). Once found it is checked once a word.
- **Words** (A.5.2.3): preambles DATA 0, THRU 1, TO 2, TWAS 3, FROM 4, TIS 5, CMD 6, REP 7. Addresses: Basic 38 (A to Z, 0 to 9, `@`, `?`), up to 15 characters, the first three with TO / TIS / TWAS / FROM, the rest in DATA and REP alternately, the last word stuffed with `@` (`TO MIA`, `DATA MI@` is MIAMI). Special addresses: `@?@` AllCall, `@A@` selective AllCall, `@@?` AnyCall, `@@A` / `@AB` selective AnyCalls, `?` a wildcard, `@@@` null, `?@?` in-link.
- **AMD** (A.5.7.2): a CMD word whose three characters are all in Expanded 64 (0x20 to 0x5F) starts it, DATA and REP words follow, the last stuffed with spaces; at most 90 characters; it ends at the conclusion or another CMD. Other CMDs are told by their first character, a lower-case letter outside Expanded 64: `a` LQA, `d` DTM, `f` frequency, `x` to `{` CRC and others (A.5.6).
- **LQA** (A.5.4.2, table A-XIV): the values are in the **CMD `a` word itself**: W11 the reply request, MP W12 to W14 (ms, 7 = none), SINAD W15 to W19 (dB, 31 = none), BER W20 to W24 (table A-XIII, 31 = none). KiwiSDR's ALE_2G reads them from the next word; we follow the standard.
- **AQC-ALE** (A.5.8, optional): a packed address (base 40, `1600*C1 + 40*C2 + C3` in 16 bits, a flag bit, 4 data bits) whose words are never valid basic words; recognised and kept as OTHER until someone hears it.
- **Linking protection** (FED-STD-1049, TM-95-166) scrambles the words: such frames decode as garbage and must not make calls (the subset checks drop them).
- **Sidebands**: a few networks run on LSB (Taiwan's air force and navy, the German Red Cross in KiwiSDR's list): there the audio is mirrored, so a network (and an own channel) carries `usb` or `lsb` and the channel is taken on that side. This replaces "on USB" in 60.1 and 60.3.

The receivers looked at (60.2): LinuxALE (Charles Brain, Ilkka Toivanen, 2000 to 2001, GPL, SourceForge), gr-ale (Milen Rangelov 2015, GPL-3.0-or-later, "significant portions based on LinuxALE") and KiwiSDR's `extensions/ALE_2G` (gr-ale's files with John Seamons' changes, the same GPL-3.0-or-later headers). All compatible with ShellSDR's licence. Their receiver: audio at 8 kHz, a sliding 64-point DFT (125 Hz bins, the tones on bins 6 to 20), the strongest bin each sample, the symbol phase from the sums of the peaks over a word, 17 tone offsets in whole bins tried at once, acquisition with at most 25 split votes of 48 and at most one Golay error, the call states (TO, TIS, TWAS, FROM, CMD) ending after 2 s of quiet. Our receiver is written from the standard; these are its references and its numbers to beat. Running their decoders here was not allowed (a built third-party binary); the conformance comes from our own modulator and real recordings.

The conformance set as built: `ale::golay` (the standard's matrix: equal to LinuxALE's encode table in all 4096 entries; figure A-8's example; distance 8; three errors corrected, four detected), `ale::word` (the word, the FEC and inversion, the vote, address words), `ale::tx` (the modulator: Gray-coded tones at any rate and offset, soundings, calls, AMD) and `examples/ale_signal.rs` (an audio WAV of soundings, a call and an AMD over noise: `cargo run --release --example ale_signal -- out.wav [rate] [offset_hz] [snr_db]`). Recordings: sigidwiki's sample (30 s, `2G_ALEaudio.mp3`, no licence stated: used by an ignored test in step 2 from a local copy, not committed); the user's own recordings are still wanted (below).

The list sources checked (60.5):
- RadioReference's wiki: `?action=raw` answers 503 "Wiki temporarily limited to members", and its `ALE Networks` page holds no tables, only links. Dropped as a source.
- **KiwiSDR's `web/extensions/ALE_2G/ALE_nets.cjson`** (GitHub, `raw.githubusercontent.com/jks-prv/KiwiSDR/master/...`): JSON with `//` comment lines; groups (Amateur, Govt, Milcom, Utility) of networks, each a list of kHz (a leading 0 = scan, `"lsb"` = LSB); 54 networks, edited by users up to 2024-12. The parser for networks and channels.
- **Utility World's ALE list** (`http://www.ominous-valve.com/ale-list.txt`, linked from RadioReference): plain text, 7000 lines, last change 2023-03-25. Part 1: agencies with notes and tab-indented kHz lines (a few with addresses heard); Part 2: `ADDRESS<tab>agency<tab>who` lines, some patterns (`##A`, `x`); no positions. The parser for stations (who an address is).
- **HFLink's channel matrix** (`http://hflink.com/channels/`, an HTML table, V2019MAY09D): kHz, USB, ALE or Selcall, the channel number and the net per region (USA, EUR, UK, JA, AUS, ITU 1 to 3; `+` = scan this one). The parser for the amateur channels (the ALE rows).
- UDXF's PDFs (`udxf.nl`, e.g. USAF-HFGCS.pdf): good, but PDF; used for the seed by hand.
- None of them states terms of use. They are fetched only on `[Update]` and kept in the user's folder; the seed holds facts in our own words with the source named.
- Amateur addresses: HFLink's call sign standard: A to Z and 0 to 9, under 15 characters, a prefix's slash dropped (`VR2/KQ6XA` = `VR2KQ6XA`), a suffix as a digit (`/M` = 1, `/P` = 2, `/4` = 4, or `1` plus letters: `KQ6XA1MM`).

The seed as built (`src/ale/data`, `ale::SEED`): `hfgcs.json` (UDXF 2025-05-17: 10 channels, the 14 ground stations' addresses with their bases' approximate positions) and `hflink.json` (the 30 amateur ALE channels with their nets and the EUR column). The format is the one of 60.5 plus `sideband` and `note`; step 4 reads it.

The user's recordings (2026-12-08, baseband 250 kHz centred on the dial, kept outside the repository): 14109 kHz from 10:49 to 11:07 UTC and 11226 kHz from 11:07 to 11:22 UTC. Their USB audio (the positive 0 to 3.9 kHz taken to 8 kHz) holds one sounding each, decoded by a throwaway prototype of the word layout above with every vote unanimous and no Golay correction: `TWAS SL3` `DATA ZXB` (the amateur SL3ZXB, Sweden, on HFN 14109) at 11:04:40 and `TWAS PLA` (HFGCS Lajes, in the seed) at 11:19:13; sigidwiki's sample decodes as an AMD exchange between `SHAEENQ2` and `USMANQ7`. So the Gray map, the inverted B check bits and the bit order are confirmed on air. The prototype also showed a false word between copies with three corrections in each half: acquisition must take only near-clean words (KiwiSDR allows one correction) and then hold the word phase. 8 kHz excerpts of the two soundings are the step 2 test vectors (`tests/data/ale/`, with the user's consent). More recordings with calls and AMD on air are welcome.

## 61. Regulars: who is heard again and again (PLANNED; DSC and HFDL first)

Asked 2026-12-08: statistics of regular appearances, a grouped view sorted by them: ships heard often, aircraft that come back over the days. First for DSC and HFDL; NAVTEX and RTTY stations and ALE addresses (60.5) use the same parts.

### 61.1 What the user sees
A `Regulars` tab in the DSC view and in the HFDL view (F3 cycles it with the others), the list on the left and the detail beside or below, as the other tabs:
```
┌ Regulars: 143 ships in 30 days  (sort: days ▾, Enter: their messages, w: watch) ─────┐
│  MMSI       NAME / WHO           DAYS 7/30  CALLS  LAST         LAST 14 DAYS      KM  │
│★ 277123000  LITHUANIAN VESSEL      7  28      96  today 10:41  ▃▅█▆▇▅▃▆█▇▅▆▇█    210  │
│  002770330  Klaipeda Radio          7  30     412  today 10:39  █████████████▇     -  │
│  244620000  DUTCH CARGO SHIP        4  11      23  yesterday    ▁ ▃▂  ▅ ▁▃ ▂▁     1180  │
│  636091234  (new this week)         3   3       9  today 09:02             ▂▅▃   740  │
```
(made-up examples). HFDL has the same with the aircraft (ICAO address; registration, type and operator as the Aircraft tab shows them; the flights it flew) and, switched with a key, the ground stations (days and hours heard, frequencies).
- Columns: the identity and who it is (the enrichment the views already have), days heard of the last 7 and the last 30, the count (DSC calls, HFDL messages), last heard, a bar per day of the last 14 days (the rhythm: daily, weekly, gone), the distance (the last known position).
- Sort: days heard (default), count, last heard, distance, first heard. Filters: new this week (first heard in the last 7 days), gone (heard before, not in the last 7 days), watched, the search as in the list.
- The detail: first and last heard, the usual hours (a 24-hour bar), the channels, for DSC the stations it called and was called by and the categories (distress, urgency, routine), for HFDL the flights (flight numbers and routes), the ground stations used, the farthest position. Enter shows that identity's messages over the days in the list; `w` watches it (DSC watch is new: a banner when a watched MMSI is heard, as HFDL's watch).
- The period: 30 days by default, 7 / 30 / 90 / all as a setting of the tab.

### 61.2 How it is counted
- A summary per service and day: `<dir>/regulars/YYYY-MM-DD.<service>.json` beside the day files (one per service since 0.5.8-b, as NAVTEX and RTTY may share a folder; 0.5.6-b and 0.5.7-b wrote `YYYY-MM-DD.json`, now unused), each identity with its count, first and last time, channels, an hour mask, its last position and the few fields the detail needs (DSC: counterparts and categories; HFDL: flights, ground stations). Made from the day file, so messages another program wrote (a second ShellSDR, DSQrust) count too.
- Today's summary is kept in memory as messages come and written at midnight; a past day with no summary (or one older than its day file) is made from the day file once, on a worker, the tab showing `counting 12 of 30 days...` meanwhile. So the tab reads small files only, which matters on the Pi.
- A shared module `regulars` (the summary, the merge over days, the sorts and filters, the day bars), generic over an identity: each service gives the key and the fields from its records. It has no service of its own and is tested on its own.
- The Report lists the day's newcomers and the regulars gone quiet (0.6.39-b, 71.21), from its own seen files (spec 27), so for the kinds those count: HFDL aircraft and ground stations, NAVTEX stations, ALE addresses, WSJT calls and WSPR balloons (not DSC or RTTY, which the seen files do not keep).

### 61.3 Steps (betas `0.5.x-b`)
1. [x] `regulars`: the summary file, making it from a day file, the merge, sorts, filters, the bars; tests. As built (0.5.6-b): `src/regulars.rs` (`Sighting`, `DaySummary` with `src_len` the day file's length when counted, `summary_of_day`, `merge`, `Regular`, `Sort`, `Show`, `day_bar`, `hour_bar`, `RegularsBook`: the count on a worker thread, `keep_fresh` every 30 s while the view is open, the selection kept by identity); today is counted from its file at each look and not saved (its file still grows), a past day's summary is saved and made again when its day file's length changes. `src/ui/regulars_view.rs` the list and the detail for any service.
2. [x] DSC: the key (MMSI), the fields, the `Regulars` tab and its detail, Enter to the messages. As built (0.5.6-b): `dsc::regulars::sightings` (the caller only, ECC good only; tags `name:`, `country:`, `kind:`, `cat:`, `sev:`, `to:`), `DscService::regulars`, `DscTab`, keys `r` `s` `n` `p`, the F9 menu, F5 copies the detail. Differences: Enter shows that MMSI in today's list (the DSC view holds today only); "called by" is not shown (only the transmitting station is counted). [x] The DSC watch (0.5.8-b): `w` in either tab watches the station of the selected message or regular, or stops; the Tools menu's `Watched stations...` edits the list (9-digit MMSIs); kept in the VFO's DSC table as `watch`. A call from a watched MMSI with a good ECC raises a yellow banner (`Watched station heard: ...`), the bell and the desktop notice as an alert, at most once in 10 minutes per station (`WATCH_MEMORY_S`), and never over a distress or urgency alert; ★ marks it in both lists.
3. [x] HFDL: aircraft and ground stations, the tab and its detail. As built: `hfdl::regulars::sightings` (a downlink counts its aircraft, `ac:` and its ICAO address, else its registration, an aircraft known only by its logon number is left out; an uplink or a squitter counts its ground station, `gs:` and its name; tags `reg:`, `flight:`, `type:`, `op:`, `gs:`, `route:`, `sev:`, `sent:`), one summary per day for both kinds and `RegularsBook::set_scope` to show one; `Tab::Regulars` (F3 / `v` cycle to it, the tab click, `r` to it and back), `g` aircraft / ground stations, `s` `n` `p` as in DSC (`n` hides the link traffic in the other tabs), Enter that identity's messages today, F4 watches the aircraft (★ in the list), F6 the detail (flights, routes, the ground stations it used, the kinds of message), F5 copies it.
4. [x] NAVTEX and RTTY stations (0.5.8-b); ALE uses it in step 60.9-4. As built: `navtex::regulars::sightings` (a message, keyed by its transmitter letter and frequency, `K/518`; tags `name:`, `country:`, `subj:`, `got:`; free text left out), `g` in the NAVTEX view (its `r` reverses the tones), `s` `n` `p` there while the list is shown, Enter that station's messages on the day last heard (searched by its name). `rtty::regulars::sightings` (the station as the view finds it, `Stations::identify` in the built-in table, else the call after `DE`; entries under 20 characters left out; tags `name:`, `country:`, `how:`, `bulletin:`, `origin:`, `pair:`), `RttyMode::Regulars`, `r` in the RTTY view, the list over the detail, Enter the entry last heard. Their lines carry no local offset: the hours are UTC (`RegularsBook::utc_hours`), as the stations' schedules. Not done: the user's `rtty_stations.csv` (the count uses the built-in table).
5. [x] DSQrust: the same tab (the module shared). As built (DSQrust 0.4.6, `release/v0.4.6`): `src/regulars.rs` is this file (only the paths of `time` and `geo` differ) and the four `sightings` are ShellSDR's; `RegularsBook::select_key` and `local`, `counted`, `detail_fields` moved into `regulars` here so that both front ends share them (`ui::regulars_view` re-exports the last two). DSQrust's `regulars_view::Panel` gives the QML a JSON of the list and the detail; DSC, NAVTEX and RTTY have a Messages / Regulars bar (Alt+R), HFDL a fourth view (Alt+4); Enter opens the day last heard searched by the identity. Counted only while shown.

## 62. Version 0.5.6-b: a focused view's letters come first (DONE, CONFIRMED 2026-12-10)

User report (2026-12-08): `c` in a decoder view did not clear. Letters with a global meaning (`c` Center / Free, `m`, `t`, `T`, `w`, `l`, `a`, `A`, `z`) were translated to their global action before any view saw them, so the Digital view's `c` (clear the text and pictures) and RTTY's `c` (clear the live text) switched Center / Free instead. Now `ui::run::apply_key` (every keyboard path: the terminal, `--gui`, a remote window) offers a plain letter to the focused Work Area view or page first, when nothing is open over it (help, a popup, its F9 menu, arranging, a text field); a letter the view does not take keeps its global meaning; `q` always quits. The audit of the views' letters: DSC `d f b r s n p`, HFDL `f b n j e v`, NAVTEX `f v p n s d x e r b`, FAX `s`, Digital `c`, RTTY `v p n c`, Voice `n`; `a` acknowledges through its global action as before; `v` in HFDL, NAVTEX and RTTY is the view's own while focused (as before). FAX has no clear command (asked the user).

## 63. Version 0.5.14-b: the last messages of each decoder (DONE, CONFIRMED 2026-12-10)

Asked 2026-12-10: "last few calls would be nice. Same for all other decoders, like last 5 ships, last 5 aircraft, last 5 NAVTEX messages and RTTY too", in the Report and on the phone page.
- `AppState::recent()` (`src/recent_app.rs`): for DSC, HFDL, NAVTEX, RTTY, ALE and WSJT (0.6.39-b: mode, the message, SNR, km) with something in their lists, the newest 5 (`RECENT`), newest first: the time, the kHz (DSC: none, its line ends with its source label) and one line. DSC: category, from → to, subject, km. HFDL: flight, subject. NAVTEX: the id (`UD05`), the station, B2's subject, the title or the first line. RTTY: the heading and the line after it. ALE: kind, from, (network), → to, the AMD text. Read from the decoders' own lists (the day in view, filters not applied), so nothing is kept twice; a view showing an earlier day shows that day's last messages.
- Report, Today page: `Last heard` after the work table, only when the page shows today; a line per message, the decoder's name on its first.
- Phone page (49.6, Now): a `Last DSC` / `Last HFDL` ... box per decoder after the schedule; the snapshot's `recent` (`[{"cat", "items": [{"time", "khz", "text"}]}]`).
- With them (60.6): the ALE VFO block's `Span: 1000 kHz (5 channels)` and `Networks: [HFGCS,HFLink,+2]` (ENTER or a click: the ALE view's Networks tab); no `Soundings` row.
- Several VFOs of one type (the user's report, 2026-12-10: with two NAVTEX VFOs, switching between them left the same Live text, so which one decoded was unclear). Checked per type: FAX, Digital, RTTY's session and DRM park their state with the VFO (`VfoSlots`), so their screens follow it; DSC, HFDL, NAVTEX and ALE share one service and one list (by design: one day file, one list). Fixed: NAVTEX's Live text and IN PHASE / AFC come from the active VFO (`live_of`, `receiving_of`, `status_of`), the Live box named `Live: <VFO> <kHz>`; HFDL's channels carry their VFO (`ChannelInfo::vfo`, `channels_of`), the box `Channels: <VFO>` and the status line count the active VFO's. ALE already had a VFO column, DSC a status row per VFO.
- Tests: `two_navtex_vfos_each_show_their_own_live_text_and_state`, `each_vfo_has_its_own_live_text_and_state`, `two_vfos_each_have_their_own_channels`, `the_last_ale_calls_reach_the_report_and_the_status_page`, `the_ale_networks_fit_with_the_count_of_the_rest`, the ALE view test (the block rows).

## 64. Version 0.6.5-b: groups of scheduled jobs (DONE, to be confirmed by the user)

User request (2026-12-11): jobs that run several VFOs over the same time (e.g. three NAVTEX frequencies at once) are tiresome to keep as separate jobs. A group holds the time; its jobs only say what to do.

### 64.1 Decisions (asked and answered 2026-12-11)
- A group has a name (required, typed when it is made, unique in its list), a start, an optional end, days, Once / Weekly, its own On/Off switch and a "Then". It belongs to one schedule list. No groups inside groups. An empty group is allowed and does nothing.
- The end is required when one of its jobs is a Record job; with only Tune only and Turn VFO off jobs it may be empty. A group mixes any jobs: Record, Tune only, Turn VFO off.
- A job in a group has no start, end, days, repeat or Then of its own: the group's apply. It keeps its own On/Off switch (one job of the group can be switched off).
- Moving a job into a group drops its times and Then. Moving it out gives it the group's start, end, days and repeat, and a Record job the group's Then.
- Then: the group's Then runs when the group ends (its Record jobs end). The choices are as a job's: stay, the previous Tune (the last Tune only job on that VFO before the start; when that job is in a group, the whole group is applied again), or a chosen job or group. A group as a Then target applies its jobs' tunings again in its order (Record jobs only tune; Turn VFO off jobs are left out; a VFO that records is not retuned).
- Order: the jobs of a group run in the group's order, top first, also across VFOs (e.g. the first sets the center, the next ones keep it). Ungrouped jobs are ordered by time as before; a group sits among them by its start.
- Deleting a group asks: Ungroup (the default: its jobs stay, with the group's times) or Delete the group and its jobs.
- Once: a Once group switches the group off when its occurrence is over, not each job.
- Display: the group row has ▶ (folded) / ▼ (open), its time, days, the kinds of its jobs, its name; its jobs are indented under it. Folding is saved in the file. Panel and Manager page both.

### 64.2 The file
- `ScheduleList::groups` (`id`, `name`, `enabled`, `window`, `has_end`, `repeat`, `after`, `folded`); `Job::group` (the group's id; absent: no group).
- Jobs and groups share one id space, so a Then naming a group is `{"Job": <group id>}`: an older build reads it as a job that is gone (it stays).
- A job in a group keeps a copy of the group's window and repeat in the file (refreshed whenever the group changes), so the planner and older builds see its times. A file with a group carries `min_version` 0.6.5: an older build opens it read-only.

### 64.3 Keys and controls
- Manager page: `F7 Group` makes a new group (its editor). On a group row: ENTER folds / unfolds, F3 edits the group, F5 switches it on/off, F6 moves it (with its jobs) to another list, F8 asks Ungroup / Delete with its jobs. F2 on a group row adds a job to that group. `Alt+↑` / `Alt+↓` on a job of a group moves it up / down in the group. A click on ▶ / ▼ folds; a click on a selected row edits it.
- Panel: ENTER on a group row folds / unfolds; a click on ▶ / ▼ folds; a second click opens the Manager page on it.
- Job editor: a `Group` row (◂ none ▸ / the list's groups, ENTER a picker). With a group, Start, End, Days, Repeat and Then show the group's and are not used. Leaving the group fills them with the group's.
- Group editor: Name, Start, End (empty: none), Days, Repeat, Then, the jobs in order (each with `[▲] [▼] [Out]`), `[Add job…]` (an ungrouped job of the list) and `[Create job…]` (saves the group and opens the job editor with the group chosen; the group editor comes back after it), Apply / Cancel.

### 64.4 As built (0.6.5-b, 2026-12-11)
- `schedule::group`: `Group` (`fire_window`, `time_label`, `mirror`: a job gets its window and repeat and loses its own Then; `release`: out with them, a Record job with its Then; `kinds`), `fires`, `after_of`, `normalize` (on load), `blocks` / `sort_jobs` (a list's order: by the shown start, then end, a group's jobs together in their order; groups with no job by their own time).
- Planner: `Scheduler::groups`, `fires` (a job's switch, type and group's switch) everywhere a job's `can_fire` was used; `after_of`; `then_targets` (one job, or a group's jobs in order without the ending job, Turn off jobs and unusable types; Previous Tune finding a job of another group gives that group), duplicates dropped when a group's Record jobs end together, a target on a VFO that records (or a job's own VFO) skipped; the VFOs walked in the list order of the jobs due on them; `track_once_groups`; a grouped job's `finish` leaves Once to the group; `next_id` counts groups.
- Module: `SchedRow` (`Group(id)`, `Job(idx, in_group)`), `rows()`; the cursor is a row and the selection is kept by identity (`Sel`) across sorting and folding; `selected_row`, `selected_index`, `selected_group`, `members`, `group`, `fires`; requests `AddGroup`, `EditGroup`, `AddTo`, `RemoveGroup`, `MoveGroup`; `save_group` (members in their order; a job taken out keeps the times it had), `remove_group(id, with_jobs)`, `move_group` (fresh ids), `toggle_fold`, `move_in_group`; `save_job` mirrors a job's group and puts a newcomer last; `move_job` releases a job from its group first.
- Job editor: `SchedEditorField::Group` (after `[Fit] [Bookmark]`), `group` / `groups`, `set_group` (out: the form takes the group's times, repeat and Then), `group_note` (the group's values on the disabled rows), `PickGroup`; `build` refuses a Record job in a group without an end.
- `[Convert to group]` (added at the user's request): on the Group row of a job in no group (`HitTarget::SchedEdToGroup`) and as the Group picker's last item; `can_convert`, `convert` → `SchedEditorOutcome::ToGroup` → `AppState::sched_convert_to_group`: the job is checked and saved as by Apply, then a group of it alone is made with its window, repeat and Then (an end only for a Record job), named after the job (`NAVTEX 2` when taken), and the group's editor opens. Tests: glue `convert_to_group_makes_a_group_of_the_job_with_its_times`, mouse `convert_to_group_clicks_in_the_job_editor`.
- `schedule::group_editor::GroupEditor` (Name, Start, End, Days, Repeat, Then, the jobs with `[▲] [▼] [Out]`, `[Add job…] [Create job…]`, Apply / Cancel); `AppState::sched_group_editor`, `sched_group_pick`, `sched_return_group` (the job editor from `[Create job…]` returns to the group's editor); popups `ScheduleGroup`, `ConfirmRemoveGroup`, `MoveGroup`, `GroupThen`, `GroupAddJob`; a group's name unique in its list.
- Screens: the panel's and the page's group rows (`SchedFold` on the triangle), indented jobs without times (the page keeps its columns: the blank days or end column gives the indent back), the group's details (`render_group_details`), the timeline with all of a selected group's jobs, `group_editor_height` sized to its jobs. `sched_group_status`, `sched_group_then_label`; a job's state `Off: its group is switched off`. Phone page: `group` per job, `enabled` as it fires.
- Keys: `F7 Group`; `Alt+↑` / `Alt+↓` (`AppState::schedule_page_order`, before Alt+arrows become plain arrows) on the page and in the group editor; Help rows.
- Tests: `group::tests` (4), `group_editor::tests` (3), planner `a_groups_jobs_start_together_in_its_order_across_vfos`, `a_switched_off_group_fires_none_of_its_jobs`, `a_once_group_switches_itself_off_when_it_is_over_not_its_jobs`, `the_groups_then_runs_once_for_its_record_jobs_and_spares_recording_vfos`, `previous_tune_in_a_group_applies_the_whole_group`; module `a_group_sits_by_its_start_with_its_jobs_under_it_and_folds`, `a_jobs_place_in_its_group_moves_and_the_selection_follows`, `a_job_joins_and_leaves_a_group_in_its_editor`, `a_group_is_saved_with_its_jobs_ungrouped_or_deleted`, `a_group_moves_to_another_list_with_its_jobs_and_ids_stay_unique`; editor `a_job_in_a_group_takes_its_times_and_leaving_fills_them`; store `a_schedule_with_a_group_needs_0_6_5_and_reads_back`; glue `a_group_is_made_filled_from_its_editor_and_removed_by_choice`, `a_groups_record_job_tunes_back_to_a_watch_group_when_the_group_ends`; mouse `groups_show_folded_and_open_in_the_panel_and_the_page_and_fold_by_click`.
- Not tested live yet (no radio here): the user's review on the RSPduo.

## 65. Versions 0.6.6-b / 0.6.7-b: WFM stereo, RDS, stereo recording and stereo network audio (DONE, CONFIRMED 2026-12-11: stereo, RDS, the band scan, the stereo rate and the Client's keys; FM Regulars and the RDS buttons not yet)

User request (2026-12-11): the Voice WFM mode is mono (SDR++'s `BroadcastFM` without its stereo and RDS parts). Add stereo, RDS, stereo native WAV recordings and stereo Opus for remote listening (most deployments are remote), and keep what RDS says.

### 65.1 Decisions (asked and answered 2026-12-11)
- WFM settings (shown in WFM only): `Stereo` (on by default), `RDS` (on by default), `De-emphasis` (50 µs default / 75 µs / Off), `RDS memory` (1..5 MB, step 1 MB, default 1 MB). Stereo, RDS and De-emphasis are bookmark fields; RDS memory is not, and changing it does not rebuild the processor (the log is trimmed).
- Stereo follows a pilot lock: without lock the audio is mono (L = R).
- The audio path carries stereo: a processor may say it gives 2 channels (WFM with Stereo; later DRM); every other type stays mono and is copied to both sides. Output devices get L / R on their first two channels; a mono device gets (L + R) / 2. The plugin ABI 1.0 is unchanged (plugins stay mono; ABI 1.1 in 0.6.13-b lets a plugin give stereo, 47.21).
- Native recording of Voice in WFM is a 2-channel 48 kHz WAV, also while the pilot drops out (L = R), so a file never changes format. The file source refuses a WAV whose ICMT says `rec_type=audio` (a stereo recording is not I/Q).
- Network audio: every Opus choice is a pair, `16/32`, `24/48`, `32/64` (default), `48/96`, `64/128`, `96/192` kb/s; PCM likewise 1 or 2 channels. The first rate is used for mono streams (Voice, FAX, WFM without stereo); the doubled one, in stereo, only while the active VFO gives stereo. A pilot dropout does not switch the stream. Viewers always decode as stereo; an older viewer that does not announce stereo gets mono. The saved bit rate stays the first number (old configs keep working).
- RDS: PI, PS, PTY, PTYN, TP / TA, RadioText, RadioText Plus (artist / title), CT (clock), AF list; block error rate as reception quality.
- The RDS log sticks to the frequency: each frequency of a WFM VFO keeps its own log; tuning away and back (by hand, bookmark, scheduled job) shows its earlier text again. A PI change on the same frequency is marked, never cleared. The logs share the VFO's RDS memory: when full, the frequency left longest ago goes first; within one frequency the oldest change lines go first (header and Repeating section kept, a `… earlier changes dropped (limit N MB) …` line marks the cut). Memory only: not kept across restarts.
- Repeats: while logging, each field keeps a hash of every value seen; a new value gets a timestamped line, a known one only counts (first / last seen) in the `## Repeating` section at the end. A value is taken only when complete and received the same twice. A scrolling PS (8-character pieces of a sentence) is detected and joined into one line.
- Native recording writes beside the WAV an `.md` of the same name (one per recording, across WAV parts; not size-limited), the same Markdown as the window.
- Alarm (PTY 31): a notice, a Report counter, and a 🔴 line written to `rds-alerts/YYYY-MM-DD.md` in the recordings folder (local date) even when not recording (station, PI, frequency, RadioText).
- Also in this version: PS names on the spectrum (like bookmark labels) for frequencies with RDS seen; AF list clickable in the window (retune; a key makes a bookmark), an AF marked ✓ when the same PI is received there; a new WFM bookmark is named after the PS and keeps the PI; recording name variables `$ps` and `$pi`; `/` searches all frequencies' logs (Enter goes there); `C` copies "Artist — Title" of the selected song; the phone page shows PS and the song of a WFM VFO; the RDS clock's difference from the system clock.
- Later (after this foundation): an FM band scan (station table), PI codes in Regulars (spec 61); possibly TA / PTY triggers in the scheduler and EON.

### 65.2 The Markdown (Obsidian: `==…==` is a highlight)
Every time is written twice: UTC, then local with its offset (the time zone the day files use).
```
# LRT RADIJAS

## 102.6 MHz
PI 5201 · News · TP · Stereo · first heard 2026-12-11T12:30:02Z / 2026-12-11 14:30:02+02:00
Alternative frequencies: 99.1 ✓, 100.6, 103.8 ✓, 105.2

2026-12-11T12:30:15Z / 2026-12-11 14:30:15+02:00 LRT Radijas – žinios kas valandą
2026-12-11T12:31:40Z / 2026-12-11 14:31:40+02:00 PTY: News → Pop Music

## 2026-12-11T12:34:02Z / 2026-12-11 14:34:02+02:00 Artist — Title
2026-12-11T12:34:10Z / 2026-12-11 14:34:10+02:00 Dabar groja: Artist — Title

==🟡 2026-12-11T12:41:07Z / 2026-12-11 14:41:07+02:00 PI changed: 5201 → 6203 (another station heard)==
# RADIO XYZ
PI 6203 · Pop Music

==🟡 2026-12-11T12:52:30Z / 2026-12-11 14:52:30+02:00 PI changed: 6203 → 5201==
# LRT RADIJAS

==🔴 2026-12-11T12:55:00Z / 2026-12-11 14:55:00+02:00 ALARM (PTY 31): <RadioText>==

## Repeating
| Field | Text | Count | First | Last |
|---|---|---|---|---|
| RadioText | www.lrt.lt | 214 | 2026-12-11T12:30:20Z / … | 2026-12-11T14:02:11Z / … |
```
- `#` the station (PS; repeated after every PI change, both ways), `##` the frequency with its header and AF list, `##` a song (RadioText Plus) with its time, plain timestamped lines for other changes, `==🟡 …==` a PI change, `==🔴 …==` an alarm.

### 65.3 The FM Work Area window
- In the WFM Voice view: a stereo indicator (pilot level, lock), the RDS lines (PI, PS, PTY, RadioText, song, quality, clock difference) and a scrollable window of the current frequency's log in the Markdown above (🟡 lines yellow, 🔴 red). Scroll back / forth; `F2` saves it (recordings folder, suggested name, as NAVTEX / RTTY saves); `/` search; `C` copy song; AF entries clickable.

### 65.4 Build plan
1. `dsp::stereo`: pilot band-pass + PLL with lock detector, composite delay, L−R from the doubled pilot, 15 kHz low-pass of both, matrix, two resamplers, de-emphasis per channel; settings in `VoiceSettings`.
2. Engine: stereo frames through `mix`, the queues, `Outputs`, the cpal callback, the tee; `VfoProcessor` channel count; audio spectrum and silence on (L + R) / 2.
3. Recording: native channel count from the type (`VfoType` method, Voice WFM = 2), ICMT `channels`, PI / PS once known; file source guard.
4. `rds`: 57 kHz to DC, filter, decimate, Costas loop, symbol timing (1187.5 baud), differential decoding, block sync by syndrome with offset words, one-bit correction; groups 0A/0B, 1A (ECC), 2A/2B, 4A, 10A, RT+ (ODA via 3A); `DataItem::Rds`, about twice a second (also over the network).
5. RDS log per frequency with hashes, memory budget, Markdown writer (window, `.md` beside recordings, alarm day file).
6. Network: stereo Opus / PCM, the paired bit-rate list, stereo announced in the hello.
7. UI: the WFM view and window, spectrum PS labels, bookmarks and `$ps` / `$pi`, phone page, Report counter, Help.
- Tests: synthetic MPX (left-only tone ≥ 30 dB separation, no pilot → L = R), synthetic RDS groups decoded exactly (PS, RT, RT+, PI change, PTY 31), scrolling PS joined, repeats counted, memory trim keeps header and Repeating, stereo WAV written and refused by the file source, Opus stereo round trip and mono fallback for an old viewer. A real FM-band I/Q recording from the user when available.

### 65.5 As built: stereo (steps 1–3 and 6, 2026-12-11; RDS waits for the user's remote test)
- The RDS and RDS memory settings come with the RDS step; this step adds `stereo` (on) and `deemphasis` (`Us50` / `Us75` / `Off`, `vfo::model::DeemphMode`) to `VoiceSettings` (shown in WFM only, bookmark fields). The VFO keeps them with Voice's other keys in its stash (`Vfo::voice` reads them there).
- `dsp::stereo::StereoDecoder`: a 19 kHz resonator (Q 15, no phase shift at its centre) into a 2nd-order PLL (12 Hz loop, ±40 Hz pull, error normalized by the pilot level); lock when the in-phase level is above 0.03 (off below 0.018) with a small quadrature, held 0.15 s; the difference signal `2·m·sin 2θ` fades in and out over 50 ms. `VfoChain::with_wfm(stereo, deemph)`: the difference gets its own 15 kHz low-pass, L = sum + diff, R = sum − diff, each its own resampler and de-emphasis; interleaved. `VfoChain::pilot`.
- Engine: `AudioFrame = [f32; 2]`, `AudioBlock { stereo, frames }`; `VfoProcessor::stereo` (interleaved output), `frames_of` / `mono_of`; frames through `mix`, the extras' queues, `Outputs`, the tap and the tee; `Shared::stereo` (a stereo processor is heard). Audio output: L, R to the first two channels, (L + R) / 2 to a mono device and further channels. `ProcessorMeters::pilot`, `VfoViewFrame::pilot` (sent at the end of a view frame; an older peer stops before it); the meters line ends `Stereo ● pilot −21 dB` / `Stereo ○ no pilot: mono`.
- Recording: `VfoType::native_channels` (Voice WFM: 2), `RecSink::push_frames` (mono files get (L + R) / 2), ICMT `channels`; the file source refuses a WAV with a `rec_type` other than `baseband`.
- Network: `StartReq::stereo`, `Msg::Window::stereo` (an older peer: false, mono); frame kind 10 `Frame::AudioStereo`; `opus::Packer::for_peer` / `pack_block` (mono at the rate, stereo Opus at twice it, PCM L, R; a layout change drops < 20 ms); the decoder is always stereo; `LinkAudio` labels `Opus 64 kb/s stereo` while stereo comes. The bit-rate list reads `Opus 32/64 kb/s` (the saved number is the mono rate).
- Tests: `stereo::tests` (lock, no false lock, difference in phase and size), `chain::tests::wfm_stereo_keeps_left_and_right_apart` (≥ 30 dB both ways, no pilot → L = R), `wfm_without_stereo_stays_mono_and_75us_cuts_more_treble`, `opus::tests::stereo_keeps_its_sides_at_twice_the_rate_and_mono_stays_mono`, `remote::tests::a_wfm_station_comes_through_the_server_in_stereo` (served file → client: left ≫ right, `Opus 64 kb/s stereo`; the server tests take turns: two SoapySDR enumerations at once kill the process), wire round trips, the file guard, the output's channel mapping.
- The user's recordings (250 kHz, 106.6 and 107.1 MHz, `examples/wfm_stereo_wav`): the pilot locks in the first second at −20.6 dB and holds 99–100% of the time; side / mid −5..−26 dB (real stereo); about 4.5× real time on one core.
- Not done: DRM stereo (its decoder gives L, R; still mixed to mono), the GUI client's own label of the doubled rate (it shows what `Viewer::audio` says).

### 65.6 As built: RDS (0.6.7-b, steps 4, 5 and 7, 2026-12-11)
- `rds::demod`: the multiplex (at the WFM IF rate, before the audio low-pass) mixed from 57 kHz with a rotating phasor, a box-car sum to about 50 kHz, the rational resampler to 19 kHz (16 samples a bit), a 2.4 kHz low-pass, a Costas loop (15 Hz, ±60 Hz pull), a biphase matched filter (first half minus second half of a bit), the sampling phase of the 16 with the most energy (averaged over ~500 bits, changed only for one 15% better), differential decoding.
- `rds::blocks`: syndrome with the five offset words; before sync any bit position, two good blocks 26·k bits apart in the right order give sync; in sync a one-bit error is mended; sync lost at 20 bad blocks of the last 50. `BlockStats` give the quality: good / expected blocks over ~4 s.
- `rds::decoder`: a PI needs two groups in a row; PTY and TA likewise; PS, RT and PTYN only complete and the same twice; RT A/B flag starts a new text; RT ends at CR; RT+ found through 3A (AID 4BD7), tags 1 (title) and 4 (artist); 4A clock; 1A ECC; AF method A codes, told when the list has not grown for 10 s. `rds::charset`: the IEC 62106 basic table.
- `VfoChain::with_rds`; the Voice processor sends `DataItem::Rds(RdsReport)` every 0.5 s of signal when something changed (`info`, `events` with UTC times, `stereo`). Wire data tag 11 (JSON); the server sends it only to clients of 0.6.7 or later (`wire::rds_data`).
- `rds::log`: `RdsStore` per VFO (a VFO slot), `FreqLog` per 50 kHz key; entries Station / Line / Song / Alarm; counted values by (field, hash), with the line dropped from the memory a value seen once goes too; a returning PI takes its earlier name and AF list; a song heading is put above the RadioText that named it; the station clock is a line when its difference from ours changes by over 90 s; a PS run (changes under 6 s apart, ended by a pause or a piece coming round) is joined by overlap. The heading name is the most frequent PS of the section.
- App (`rds_app`): `RDS memory` read from the settings on each report (not a processor setting); alarms to `rds-alerts/<local date>.md` in the active VFO's recordings folder, a notice, Report event (category `RDS`) and `rds.alarms`; `rds.songs` counted. The recording's `.md` (`RdsStore::unlimited`, seeded from what the station says at the start) is rewritten every 5 s when changed and at the end.
- UI: the Voice view in WFM with RDS: plots smaller, the 3 RDS lines (AFs clickable: `HitTarget::RdsAf`), the log window (wheel scrolls), Help section. PS names in the spectrum's bottom plot row (active VFO's logs; the graphical viewer does not draw them yet). `$ps` / `$pi` (`noPS` / `noPI` when unknown). Bookmarks: name from the PS, `rds_pi` (hex) in the settings. Phone page: `ps`, `song` per VFO.
- Real recordings (M-1 106.6 MHz, Radiocentras 107.1 MHz): PI, PS (scrolling on M-1), PTY, ECC E2, AF lists, RadioText and RT+ songs decoded; 89–100% good blocks per 10 s on the 200 s file. Radiocentras sends its clock with UTC an hour late (local time right), which the clock line shows.
- Tests: block code and sync, character set, decoder (RT twice, RT+), receiver on synthetic multiplex (clean and noisy at 240 kHz), the log (format, scrolling PS, alarm, limit and the stick to frequency, song order), app (`.md` beside a recording, alarm day file, keys, search, AF), `$ps`/`$pi`, RDS through the server to a client.
- After the commit: the station names reach the graphical viewer (`Overlay::Spectrum.names`, where the terminal put them; older viewers draw none); AF code 250 (an LF/MF frequency follows) no longer adds a false FM frequency.
- Not done yet: AF method B pairs told apart (they are taken as one list now), EON, the FM band scan and PI codes in Regulars (65.1, later).


### 65.7 FM band scan (0.6.8-b, DONE, CONFIRMED 2026-12-11)
User request: scan the FM band for stations and their RDS; the band is a setting, since some countries have FM from 64 MHz (OIRT, 65.8–74 MHz) or 76 MHz (Japan).
- WFM settings (not bookmark fields): `Scan band`: Europe 87.5–108 MHz (100 kHz grid, default), Americas 87.9–107.9 (200 kHz), Japan 76–95 (100 kHz), OIRT 65.8–74 (10 kHz), Wide 64–108 (10 kHz below 76 MHz, 100 kHz above), Custom (`Scan from` / `Scan to` MHz, `Scan step` kHz, shown for Custom only); `Scan dwell` 2–20 s (default 6); `Scan threshold` 6–30 dB over the noise (default 12).
- How: the band is cut into pieces the span covers (0.8 of it; a channel within 40 kHz of the center is looked at from another piece, the DC spike being no station); for each piece the source center moves there, ~2 s to settle, then the spectrum gives the channel power (±50 kHz) at every grid point; a station is a grid point at least the threshold over the frame's median and the strongest within ±150 kHz. Then the VFO dwells on each: done when the station's name (PS) is in (at least 2 s), or no RDS blocks after 3 s, or the dwell is over. From a file the center cannot move: the scan covers the file's span. At the end the VFO and the center go back where they were.
- RDS reports carry the frequency they were decoded at (`_vfo_hz`), so a report still on its way after a retune goes to its own frequency's log. The RDS logs' frequency grid is 10 kHz (OIRT channels are 30 kHz apart).
- The Voice view in WFM: `s` starts / stops a scan (progress in the RDS window's title), `t` shows the station table or the log. The table: MHz, station (PS), PI, type, RDS quality, level over the noise, stereo, RadioText; Up / Down select, Enter tunes, `b` bookmarks it (named after the station), `F2` saves the table as Markdown. Each scanned frequency keeps its RDS log as usual. Memory only (like the logs).
- PI codes in Regulars: 65.8.

### 65.8 FM Regulars (0.6.9-b, built 2026-12-11)
The user's choices (2026-12-11): every station heard counts (listening, recording, scanning); a row per station code and frequency; a third view of the RDS window.
- Day file `<recordings>/rds/YYYY-MM-DD.ndjson` (local date): `{"v":1,"mode":"rds","utc","off" (s),"khz","pi","ps","pty","ecc","q","how":"listen"|"scan"}`, written when a report has a PI and a name and the decoder is in sync, at most once per station and frequency in 10 minutes (`rds::day::AGAIN_S`) and whenever its name changes. Summaries `rds/regulars/YYYY-MM-DD.rds.json` as the other services (spec 61.2).
- Key `PI/MHz` (`5201/102.6`); tags `name:`, `type:`, `ecc:`, `how:`. `t` cycles the RDS window: log → the scan's table (when there is one) → Regulars. Keys there: ↑↓ PgUp/PgDn Home/End, Enter (or a second click) tunes to it, `o` sort (`s` stays the scan), `n` new / gone, `p` the period. The detail below the list (with room): heard, first / last, 14 days, hours, channel, names, types, ECC, heard by (listen / scan).
- Not done: the country from PI and ECC (no table yet).

### 65.9 The RDS window's buttons (0.6.10-b; the function-key bar 0.6.11-b; 2026-12-11; CONFIRMED 2026-12-11: the stereo rate and the Client's keys)
User report: the scan had only keys, against 6.1 (every action a visible, clickable control). A first try put a row of buttons above the log; the user found the view cluttered (meters, RDS lines, the log's title, buttons and the log one after another) and asked for the decoder views' function-key bar and rules between the parts. As built:
- The WFM Voice view with RDS, top to bottom: the plots, the meters line, `RDS` (a rule, then the station, RadioText, song and AFs), `RDS log <MHz>` / `FM stations <band>` / the Regulars list (a rule with the view's title; the scan's progress and notices replace it), `Recordings (this session)`, and at the bottom the function keys: `1Help 2Save 3View 4Scan 5Copy 6NextAF 7Search` in the log; `5Tune 6Bookm` in the station table; in Regulars `5Tune 6Sort 7Show 8Period` (no 2Save). `4Scan` reads `4Stop` while a scan runs. F-keys act whenever the view is on screen (as the decoder views', 14.6); the letters stay as accelerators (`t` view, `s` scan, `c`, `a`, `/`, `b`, `o`, `n`, `p`). Clickable: the keys, the station table's rows (a second click tunes), the Regulars rows, the AFs. `AppState::rds_fkeys`, `rds_fkey`, `rds_button`; `HitTarget::RdsButton`, `RdsScanRow`.
- Fixed with it (user report): a shared window's status line (`Shared: viewer <ip>, Opus 96 kb/s`) kept the rate it started with while the viewer's own line showed the doubled stereo rate. The share loop now relabels when its packets turn stereo or mono (`ShareEvent::AudioNow`, no Report line, as a weak pilot comes and goes).
- Fixed with it (user report): the ShellSDR Client's window keys are now those of a terminal's window (`viewer_loop`): F12 or Ctrl+] disconnect, Alt+M mute, Alt+C the next audio compression, Ctrl+Up / Ctrl+Down the volume; the server never gets them (`gui::client::bar_key_of`, `is_window_key`). The bar shows `Disconnect  F12` and `Mute  Alt+M`, the list and the slider name their keys on hover.

## 66. Version 0.6.14-b: the center of a recording, `$f` with its unit (DONE, to be confirmed by the user)

User request (2026-12-12): a recording whose RIFF metadata does not give its center should take it from its name (`…Hz`, `…kHz`, `…MHz`); `$f` in the recording template should carry a unit, the largest that keeps the number whole.

- **The center of a file** (`source::file::describe`), in this order: ICMT `center_freq` (ShellSDR's own); SDR#'s `auxi` chunk (two SYSTEMTIMEs, then the center as u32 Hz at byte 32; `WavInfo::auxi_center_hz`), which DAB recordings from SDR# carry with no frequency in the name; the file name (`center_from_name_except`): the first `digits[.digits]` + `Hz` / `kHz` / `MHz` that is not the file's sample rate (`bayern_2048000Hz_222064000Hz.wav` is centered on 222.064 MHz); when the rate is the only one, it is taken.
- **`$f`** (`record::naming::freq_label`): MHz when the frequency is a whole number of MHz (`7MHz`, `100MHz`), else kHz when whole kHz (`13264kHz`, `225648kHz`), else Hz (`13264500Hz`); rounded to the Hz first. SDR++ writes `%.0fHz`, and its file source reads only the regex `[0-9]+Hz` (`file_source/src/main.cpp` `getFrequency`): it finds no center in `13264kHz` or `7MHz` and opens such a file at 0 Hz (it does not read the ICMT either). ShellSDR reads all three. Pictures and Markdown files named by the template follow.
- Tests: `the_frequency_takes_the_largest_whole_unit_and_reads_back`, `the_sample_rate_in_a_name_is_passed_over`, `the_center_comes_from_sdrsharps_auxi_chunk`; the name tests in `app.rs` follow the new `$f`.

## 67. Version 0.6.15-b: help in the file name prompt, a recording's RDS `.md` (DONE, to be confirmed by the user)

User request (2026-12-12): the file name prompt lists the placeholders without saying what they are; `?` should show them. A scheduled WFM recording's `.md` said only `(no RDS received yet)` although RDS was decoded all the time (the window's log, saved by hand, had it).

- **`?` in the file name prompt** (`ui::prompt`: `TextPrompt::with_help`, `toggle_help`): the hint row reads `ENTER = OK, Esc = Cancel, ? = Help` and `?` opens a frame under the prompt (the two centered as one) with every placeholder (`record::naming::TOKEN_HELP`): `$t`, `$f` with its units and rounding (66), `$r`, `$n`, `$h $m $s`, `$d $M $y`, `$ps`, `$pi`, and the rules (text kept as written, `_n` / `_b` without `$t`, `_2` for a name taken, `/` and `\` become `_`). `?` or Esc closes it (Esc then cancels); `?` is not typed (a file name cannot hold it). Other prompts have no help and take `?` as a letter.
- **The recording's `.md`** (`rds_app::RdsRec`): every write, the last one at the stop included, took the log of the VFO's frequency at that moment. A job's end moves the VFO (its Then, or the tuning before it) before the recording is closed, so the last write found no log there and wrote `(no RDS received yet)` over the hour's text. The `.md` now writes every frequency its own log heard (`RdsStore::markdown_all`, in the order they began), whatever the VFO is tuned to; a late report of a frequency it heard goes in too. It still holds only what was heard from the start of the recording to its end (beginning with what the station said at the start); the window's log, saved with F2, keeps everything, as before.
- Tests: `question_mark_opens_a_help_frame`, `question_mark_in_the_file_name_prompt_shows_the_placeholders`, `a_recording_md_keeps_its_own_time_after_the_vfo_moves`.

## 68. Version 0.6.16-b: Ctrl+number in the left panel, Run Now in the scheduler (DONE, CONFIRMED 2026-12-13)

User requests (2026-12-13).

### 68.1 Ctrl+number
- **Ctrl+1…9** focuses the place that many from the top of the left panel, in the user's order (spec 55), folded or not (`ui::panel::panel_slots`, `AppState::jump_to_module`): each module is one place, **each VFO block of the Radio module one of its own** (it becomes the active VFO, as a click on it). While arranging the Radio module is one line, so one place there. Help, popups, dialogs and text fields keep the keys. Ctrl+0 is untouched (the terminal's or the window's zoom).
- **Holding Ctrl** shows each place's number instead of its `[-]` / `[+]` (`[5] Schedule`, `[3] 2 VFO 2`; `AppState::module_numbers`, per screen in `ScreenLocal`). A terminal reports Ctrl alone only with the kitty keyboard protocol: ShellSDR asks for it at start where the terminal has it (`DISAMBIGUATE_ESCAPE_CODES | REPORT_ALL_KEYS_AS_ESCAPE_CODES | REPORT_ALTERNATE_KEYS | REPORT_EVENT_TYPES`, `ui::run::enhance_keys`) and gives it back on exit. With it: a held key's repeats count as presses, releases are ignored, Caps Lock turns a letter's case (`normalize_key`), the Lithuanian number row (`ą č ę ė į š ų ū`) counts as 1…8. Any key or click without Ctrl clears the numbers. The ShellSDR windows (`--gui`, the Client) send Ctrl's press and release themselves; a terminal window into another ShellSDR forwards them.
- **Terminals without the protocol** (xterm, tmux, VTE: GNOME Terminal, Terminator): Ctrl+4…7 arrive as such, Ctrl+2 as NUL (Ctrl+Space, taken as 2 there instead of Start/Stop), but Ctrl+1 and Ctrl+9 as plain digits, Ctrl+3 as Esc and Ctrl+8 as Backspace. **Alt+1…9** does the same in every terminal (confirmed by the user as the backup). No numbers while Ctrl is held there.
- In a window into another ShellSDR, Ctrl+5 leaves it only without the protocol (where it is Ctrl+]); the Client leaves on Ctrl+] and F12, no longer on Ctrl+5.
- Tests: `ctrl_or_alt_and_a_digit_jumps_to_that_module`, `ctrl_held_numbers_the_modules_and_a_held_key_repeats`, `caps_lock_turns_the_case_of_a_kitty_protocol_letter`.

### 68.2 Run Now (F9)
User request: start a selected job or group by hand, for testing (complex groups) or a temporary retune; before, only switching the scheduler off and on brought back the current job. The user's choice: a Record job records now for its length.
- **F9** on the Schedule page (the bar's `9RunNow`) or in the Schedule module (`AppState::schedule_run_now`): the selected job, or the selected group's jobs that are switched on, in the group's order (`Scheduler::run_now`). The scheduler must be On and the list the active one (else a notice).
- A **Record job** records from now for the length of its window (an occurrence starting now; a job without a length is passed over), then its Then applies as at a window's end. A **Tune only** job tunes and a **Turn off** job switches its VFO off at the next tick (at once: the press ticks the scheduler).
- Such a run goes before the scheduled ones of its VFO: a job running there is stopped and its occurrence skipped. It starts the source whatever Auto start/stop says (and stops it after, as for its own jobs). It runs a switched-off job or group member's job only when selected itself (a group runs its members that are on); a Once job stays on after it. A recording the user started by hand is never interrupted (the job waits); the center rule holds as for scheduled jobs; stopping the recording skips it. Switching the scheduler off ends it.
- Tests: `run_now_records_for_the_jobs_length_and_leaves_a_once_job_on`, `run_now_takes_the_vfo_from_a_running_job_and_a_stop_skips_it`, `run_now_tunes_a_groups_jobs_in_order_once`, `f9_runs_the_selected_job_now_for_its_length`.

## 69. Version 0.6.18-b: DSC coast stations from the ITU (DONE, to be confirmed by the user)

User request (2026-12-14): aprs.fi has no position for most coast stations (they send no AIS), although they do not move. The positions should come from the ITU's official list, and an update should write them into the stations folder of the DSC messages. The user's choices: look up only the coast stations heard, cache them for good, join the names of stations sharing an MMSI, mark the positions with their own source `itu`, and let them win over the position cache.

- **The source.** The ITU sells List IV (coast stations) only as a publication with its own viewer. Its free online database, MARS (`https://mmsapp.itu.int/mmsapp`), answers a search by MMSI (a POST to `CoastStation/list` with `viewCommand=Search` and `Search.MaritimeMobileServiceIdentity`) with the stations sharing it, and each station's page (`coaststation/one/<id>`, a GET) with its position as degrees, minutes, seconds and hemisphere. Its Azure firewall refused (HTTP 403) after 3 to 5 POSTs within a minute or two and let them through again after about two minutes; GETs were not refused.
- **Tools > Update stations from ITU** (`DscCmd::ItuUpdate`, `DscService::start_itu_update`) runs on a worker (`dsc-itu`). It reads every `*.ndjson` in the message folder for the coast MMSIs (`00` + 7 digits) that called with a good ECC, takes the ones not yet in `<message_dir>/stations/itu_stations.csv`, and looks each up (`dsc::itu::update_with`). Each answer is appended to that file at once (the position cache's columns: `mmsi,name,callsign,country,type,lat,lon,pos_source,pos_time`, type `coast`, source `itu`, time the update's), so a stopped update keeps what it had. An MMSI MARS does not have is cached too, without a name or position, and never asked again.
- **One MMSI** (`dsc::itu::look_up`): the names of all the stations it lists, once each, joined with ` / ` (`CORUNA RADIO / FINISTERRE RADIO / MACHICHACO RADIO / MADRID RADIO / RCC CORUNA`). The position is the first found on the stations' pages, those with `DSC-WATCH` among their services first; some stations are registered without one.
- **Spacing** (`dsc::itu::Web`): searches at least 20 s apart, station pages 2 s apart; on a 403 it waits 2 minutes and asks again, three times in all, then the update stops and says why. The status line reports `ITU update: N coast stations to look up (about M min)`, then `n/N` after each, then `N looked up, F in MARS, P with a position` (with `; stopped: why` when it stopped early). A second start while it runs only says it runs. Quitting stops it between requests.
- **Precedence.** `itu_stations.csv` is loaded last of the station files, after `positions_cache.csv`, so its positions win. `PosSource::Itu` (`itu`, read by `PosSource::from_name` in the station CSVs, the day files and the test runner) counts as fresh, like a user CSV, so no online lookup asks for it. A position a station sends in a call is still appended to the position cache, but in memory the ITU position is kept. The detail shows it as `[itu …]`. When the update is done the stations are reloaded.
- **DSQrust 0.5.1** has the same update (*Open > Update coast stations from the ITU*) and reads and writes the same `stations/itu_stations.csv`, so a station either program looked up in a shared message folder is not asked again by the other.
- The first run on the user's folder (112 coast stations heard, 2026-11-14 to 2026-12-14) takes about 45 minutes; later runs ask only for the newly heard ones.
- Tests: `an_itu_position_wins_over_the_cache_and_later_observations`, `a_search_answer_lists_every_station_sharing_the_mmsi`, `a_search_without_records_is_empty_and_another_page_an_error`, `a_station_page_gives_its_position_in_degrees`, `a_shared_mmsi_joins_the_names_and_takes_the_first_dsc_watch_position`, `the_update_looks_up_heard_coast_stations_once_and_caches_them_for_good`, `a_refused_update_keeps_what_it_had_and_says_why`, `the_itu_update_runs_on_a_worker_and_its_stations_are_used_at_once`, `tools_update_stations_from_itu_starts_the_update`; on the network (ignored by default) `mars_on_the_network_has_coruna_radio`. The saved MARS pages are trimmed in `src/dsc/itu/testdata/`.

## 70. Roadmap (2026-12-18): weak-signal modes, noise reduction for every VFO, DSD, DVB-T (PLANNED)

User request (2026-12-18). Four items, in this order; each has its own section:

1. **The WSJT VFO type** (section 71): FT8, FT4 and WSPR first, with WSPR's balloon telemetry as the focus, then the other WSJT-family modes. Built in ShellSDR as the other decoders are. This is the work that starts now: first the type's name (71.1), then the decoder (71.9), then a bookmark set for the type (71.8).
2. **Noise reduction for every VFO type** (section 72): adaptive NR from SDR++Brown (IF logMMSE, audio OMLSA-MCRA) and the neural ones, run in a new layer between the source's IQ and the type's processor, so a decoder VFO can use it as well as Voice.
3. **DSD, digital voice, as an external plugin** (section 73): DMR, P25, NXDN, dPMR, D-STAR, YSF through the plugin interface (section 47), built and shipped outside this repository.
4. **DVB-T (and later DVB-T2) as an external plugin** (section 74): too heavy for a Pi, meant for a PC with the window (`--gui`); needs ABI additions (a byte-stream output) and is the case for out-of-process plugins (47.14).
5. **The Detector VFO type** (section 75, added 2026-12-23): finding and naming signals across a span, our modes and others (STANAG, MIL-STD-188-110, PACTOR…): measurements and rules first, a model later.

Sources looked at (2026-12-18): `../SDRPlusPlusBrown` (`decoder_modules/ft8_decoder`: MSHV-derived C++ FT8/FT4/… decoders, GPL; `misc_modules/noise_reduction_logmmse`: `if_nr.h` logMMSE on complex IQ, `af_nr.h` OMLSA-MCRA on audio), `../sdroxide` (GPL-3.0; `sdroxide-digi` decodes FT8/FT4/FST4/WSPR/JT9/JT65/Q65/MSK144 with the crate `mfsk-core`; `sdroxide-dsp` has five audio NR engines: spectral, NR2 (WDSP EMNR port), spectral bleach (libspecbleach port), RNNoise (`nnnoiseless`), DeepFilterNet3 (`deep_filter` through tract)), and `https://github.com/e04/HamNoise` (MIT code; see 72.4).

## 71. The WSJT VFO type: FT8, FT4, WSPR and balloon telemetry (PLANNED; name and licence decided 2026-12-18; step 1 DONE 2026-12-18, 71.12; step 2 DONE in 0.6.20-b, 71.13; extended telemetry DONE in 0.6.35-b, 71.19; the later modes DONE in 0.6.36-b, 71.20; the rest in 0.6.39-b, 71.21)

### 71.1 The type's name (decided 2026-12-18: `WSJT`)

What the modes have in common: they come from the WSJT family (K1JT's WSJT and WSJT-X), they are MFSK with strong FEC, they decode far below the noise, and they are **slotted**: transmissions start on UTC boundaries (FT8 15 s, FT4 7.5 s, WSPR 2 min), so the decoder works on whole slots of audio, not as a stream. Every one of them is received as USB audio of a few kHz above a dial frequency.

Candidates for the id:

- **`WSJT`** (chosen by the user, 2026-12-18). The name hams know the whole family by ("WSJT modes"); it covers FT8 and WSPR alike, and every mode below. The VFO block and the spectrum show the mode as the mode label (`FT8`, `WSPR`, `FT8+FT4+WSPR`), so the id itself is rarely seen. The type list shows it as `WSJT (FT8, FT4, WSPR…)`.
- `FTx`: names FT8/FT4 well but not WSPR, FST4W, JT9, Q65.
- `Weak` / `WeakSignal`: descriptive, but vague (DRM and HFDL are weak-signal too).
- `Slotted`: exact about how it works, unknown to users.
- Not `MFSK` (the Digital type already decodes MFSK-16/32 and its pictures, section 16) and not `Beacon` (the id of the demo plugin, 47.13).

### 71.2 The modes (first, then later)

First, in the first beta: **FT8**, **FT4**, **WSPR** (WSPR-2, 2 min; types 1, 2 and 3 messages).

Later, in the same type (one more choice in the `Modes` row each, the same machinery):

- **FST4W** (120 / 300 / 900 / 1800 s): the LF/MF beacon mode, WSPR's successor on 2200 m and 630 m; some balloons and LF experimenters use it.
- **FST4**: the QSO mode for LF/MF.
- **Q65** (15 / 30 / 60 / 120 / 300 s): 6 m and up, EME, ionoscatter.
- **JT9**, **JT65**: legacy, still heard on 160 m / 6 m and EME.
- **MSK144**: meteor scatter on 6 m and 2 m (15 s periods, but decoded continuously within them).
- Not in the type: **JS8** (built on FT8's modem but with its own message layer and directed traffic; its own type or plugin if wanted), **PI4** beacons (a different family, VHF beacons).

### 71.3 The decoder

- **`mfsk-core`** (crates.io, `https://github.com/jl1nie/mfsk-core`, version 0.18.0 on 2026-12-18; sdroxide uses 0.14.0): pure-Rust decoders for FT8, FT4, FST4, FST4W, WSPR, JT9, JT65, Q65, MSK144 behind one `Protocol` trait, rustfft for the FFT, optional rayon (`parallel`), no C. Each mode is a cargo feature: ShellSDR turned on `ft8 ft4 wspr` first, and since 0.6.36-b also `fst4 fst4w jt9 jt65 q65 msk144` (71.20). MSRV 1.93 (ShellSDR builds with 1.100). Its embedded target (ESP32-S3) decodes FT8 in about 1.2 s after the slot's end, so a Pi 3 core has room; measured in step 1 (71.9) with sdroxide's `examples/wspr_bench.rs` and `ft8_early_bench.rs` as the model.
- **Licence: `GPL-3.0-only`.** ShellSDR is `GPL-3.0-or-later`. The two combine (version 3 is a version ShellSDR allows), but a binary that contains `mfsk-core` can then be passed on only under GPL-3.0; ShellSDR's own source stays "or later". Accepted by the user (2026-12-18): binaries with the WSJT type are GPL-3.0; no cargo feature needed to leave it out. The alternatives are no better: WSJT-X's `wsprd` and the MSHV code in SDR++Brown are GPL-3 as well, and `ft8_lib` (MIT, C) has FT8/FT4 only, no WSPR.
- Use sdroxide's `sdroxide-digi` (`wspr/`, `wspr_controller.rs`, the FT8 controllers, `clock.rs`) as a reference for slotting, resampling to the decoder's 12 kHz and the WSPR worker; not as a dependency (its types are sdroxide's).

### 71.4 Channels: one VFO, one or many dials

As HFDL and ALE (spec 26, 60.3), a WSJT VFO decodes **channels** inside its span, each a dial frequency and a mode:

- `Modes: [x] FT8 [x] FT4 [x] WSPR` (a set; later modes add boxes).
- `Channels: At the VFO / In span`. *At the VFO*: one channel, the VFO's frequency as the dial, the first ticked mode (a bookmark on 14.074 MHz is one FT8 channel). *In span*: every known dial of the ticked modes inside the span (90 % of the band, as HFDL), e.g. a 2 MHz RSPduo span on 20 m gives FT8 14.074, FT4 14.080 and WSPR 14.0956 at once; on 160–40 m the same VFO hears all the dials of one band.
- The dial table is built in (`wsjt::dials`): the IARU/WSJT-X defaults for 2200 m to 6 m (FT8 1.840, 3.573, 5.357, 7.074, 10.136, 14.074, 18.100, 21.074, 24.915, 28.074, 50.313 MHz; FT4 3.575, 7.0475, 10.140, 14.080, 18.104, 21.140, 24.919, 28.180, 50.318; WSPR 0.136, 0.4742, 1.8366, 3.5686, 5.2872, 7.0386, 10.1387, 14.0956, 18.1046, 21.0946, 24.9246, 28.1246, 50.293; checked against WSJT-X's table in step 1), and the user may add dials (as RTTY's user pairs, `rtty::pairs`, kept in the profile).
- **Several modes at once.** The channels of one VFO need not share a mode: in *In span* every ticked mode's dials in the span are decoded side by side, each channel by its own mode's decoder, in the same slots. A channel's audio may also go to more than one decoder where their windows overlap (later: FST4W and WSPR on 2200 m and 630 m share the dial's passband).
- Each channel: the band channelizer (`dsp::band`, as ALE) cuts out the dial's passband (FT8/FT4 200–3000 Hz, WSPR 1400–1600 Hz above the dial), shifted to a real 12 kHz audio stream (USB). Limit 64 channels per VFO, as ALE.
- No audio output (the native output is the decodes), but the channel view shows the active channel's spectrum and waterfall (a tone grid with the slot boundaries marked), as the Voice zoom view.

### 71.5 Slots, clock and the decode worker

- The DSP half (on the VFO's thread) only collects: per channel a buffer of the current slot's 12 kHz audio (FT8 15 s = 180 k samples, WSPR 2 min = 1.44 M; 10 channels of WSPR about 60 MB, fine on a 1 GB Pi). At each slot boundary the buffer goes to the **decode worker**, and a new one starts.
- The decode worker is one per type (not per VFO): a small pool (1 thread on a Pi 3, more on a desktop; `parallel` off on the Pi, so decodes do not starve the VFO threads), a queue of slots with their dial, mode and slot time, newest first; a slot older than its next one is dropped with a count, so a busy Pi falls behind visibly instead of without end. Its load is reported as the DSP load is (spec 44).
- Slot times are UTC from ShellSDR's clock; in playback, from the recording's time (name or ICMT, spec 7.2), as every decoder stamps records. FT8 starts may also be decoded early (at 12.6 s, as WSJT-X and sdroxide's `ft8_early`) when the Pi has time.
- **Clock check.** The decodes' DT (time offset) is the receiver's clock error plus propagation. The median DT over the last minutes is shown in the status line; above ±1 s a notice says the clock is off (a Pi without RTC or NTP), because FT8 stops decoding past about ±2.5 s.

### 71.6 Records, stations and the view

- **Records**: day files `<YYYY-MM-DD>.ndjson` in the type's messages folder, lines starting `"v"`, `"mode":"wsjt"`, `"utc"` (the slot), then `sub` (`FT8`, `FT4`, `WSPR`…), `dial_hz`, `af_hz`, `snr`, `dt`, `drift` (WSPR), `text` (the message as WSJT-X prints it), and what it parses to: `call`, `to`, `grid`, `report`, `dbm` (WSPR), `km` (from the user's location, as DSC and HFDL), `tele` (71.7). Decoding is the native recording (always on, as RTTY and ALE).
- **The view** (the decoder views' shape, 47.1), tabs:
  - **Decodes**: band activity as WSJT-X's, newest at the bottom, a slot separator line, CQs and watched calls coloured; filters by mode and dial.
  - **Stations**: each call heard: first and last heard, count, best SNR, grid, distance, the dials and modes; F4 Watch (bell, notification, Report event when heard).
  - **Balloons**: 71.7.
  - **Channels**: the channels box (dial, mode, slot state: collecting, decoding n, last count), as HFDL's and ALE's.
- **Report**: counters per mode (decodes, stations), balloons heard, slots dropped; the `WSJT` log category; Regulars (spec 61) for calls.
- **Nothing online.** Spot upload (WSPRnet, PSK Reporter) and fetching others' spots (`wspr.live`) were dropped (the user's decision, 2026-12-23).

### 71.7 WSPR balloon telemetry (the focus)

Pico balloons (U4B, Traquito, Zachtek, WB8ELK and others) send WSPR in pairs or groups of slots: a normal message with the real callsign and a 4-character locator, then telemetry messages whose callsign, locator and power fields carry the data. The schemes (checked in step 1: 71.12 has the exact formulas):

- **U4B / Traquito basic telemetry**: the second message of the pair, in the slot after the regular one. Its callsign starts with `0`, `1` or `Q` and has a digit third; together these two characters and the transmit minute and frequency lane in the 200 Hz WSPR window are the **channel** (0–599). The rest of the callsign, the locator and the power encode the 5th and 6th locator characters (a 6-character position), altitude (20 m steps), temperature, battery or solar voltage, speed and a GPS-valid bit (the exact packing in 71.12).
- **Traquito extended telemetry**: more slots of the same 10-minute cycle carrying user-defined fields (described by the flight's own definition).
- **Zachtek**: a type 1 message and a type 3 message (the hashed callsign with a 6-character locator), the altitude in the power field.
- Other trackers' schemes are added as decoders of their own (`wsjt::tele::Scheme`), each tried on messages that fit its shape.

What ShellSDR does with them:

- **Tracked balloons**: a list in the type's preferences (callsign, scheme, channel; or a scheme's own id), edited from the Balloons tab (F4 Add, F8 Remove), kept in the profile. A telemetry message is joined to its regular message by the channel's minute and lane and the slot before it; the pair gives one **fix**: time, 6-character position, altitude, temperature, voltage, speed, the SNR and dial it came on.
- **Unknown balloons**: telemetry-shaped messages with no tracked owner are still listed (`?` and the channel), so a flight can be added after it is heard.
- **The Balloons tab**: one row per balloon (last fix time, position, altitude, distance, voltage, how many fixes today); the detail is the last fix's fields. No track and no export here: the track, its map and the GPX/KML/CSV export are DSQrust's (71.11), from the same day files. A tracked balloon heard alerts as a watched call does.
- **Records**: a fix is a record with `tele` (scheme, channel, fields as numbers with units) next to the two decodes it came from, so DSQrust and other programs can read the same day files.

### 71.8 Bookmarks

A built-in bookmark set for the type (the user asked for it as the third step): a `WSJT` list with the dials of 71.4 by band (FT8, FT4, WSPR on each), with `Channels: In span` on the WSPR ones so a VFO on 20 m picks up the band's other dials too; and the balloon-heavy WSPR dials (20 m, 15 m, 10 m) first. Made after the decoder works.

As delivered (2026-12-18, user decision): **not built in**. ShellSDR does not write lists into the user's `bookmarks.json`; the set is a file the user pastes (`claude-scratch/wsjt-bookmarks/`: `wsjt-list.json`, a whole `wsjt-bookmarks.json`, and `wsjt-bookmarks.md` describing the frequencies), made with ShellSDR's own serializer. 15 bookmarks, one per band from 2200 m to 2 m: FT8, FT4 and WSPR ticked, `Channels: In span`, the span just wide enough for the band's dials of all regions, the VFO between the dials (clear of every dial's audio and the 200 Hz guard, so `Center` tuning puts none on the band's center); 20 m, 10 m and 15 m first. A test (then removed with the code) checked that each decodes every dial of its band in each region with the SDR centred on the VFO.

### 71.9 Steps (each a beta `0.6.x-b` for the user's review)

1. DONE 2026-12-18 (71.12). **The name** (71.1) and the facts: the dial table against WSJT-X's, the telemetry schemes against the U4B and Traquito documentation, `mfsk-core`'s API and licence, a Pi 3 benchmark of one FT8 and one WSPR slot (`examples/wsjt_bench.rs`).
2. DONE in 0.6.20-b (71.13). **`wsjt::` core** (test-first): dials, slots and the slot clock, the channel buffers, the decode worker, parsing of decodes into records; tests on synthesized slots (`mfsk-core` synthesises every mode) and on real recordings the user provides.
3. DONE: part a in 0.6.21-b (71.14), part b in 0.6.22-b (71.15). **`vfo::types::wsjt`** (settings schema: Modes, Channels, user dials), the processor on the band channelizer, wire tag, `wsjt::service` (day files, stations), `wsjt_app`, `ui::wsjt_view` with Decodes, Stations, Channels; the clock check.
4. DONE in 0.6.23-b (71.16). **Telemetry**: `wsjt::tele` (U4B / Traquito basic, Zachtek), tracked balloons, the Balloons tab.
5. DONE in 0.6.24-b (71.17). **Around it**: the Report, Regulars, the scheduler, the status page, README, VERSION_HISTORY, LESSONS; the bookmark set (71.8, delivered as files).
6. **Later modes** (FST4W, Q65, FST4, JT9, JT65, MSK144) and Traquito extended telemetry, each when wanted. Extended telemetry DONE in 0.6.35-b (71.19); the later modes DONE in 0.6.36-b (71.20).

### 71.10 Decisions (user, 2026-12-18)

- The id is `WSJT`.
- `mfsk-core`'s GPL-3.0-only is accepted.
- ShellSDR decodes and records everything to the day files, always; the balloon tracks, the map and the exports are in DSQrust.

### 71.11 DSQrust: a WSJT tab

As NAVTEX, RTTY and ALE there (DSQrust `PLAN.md` section 12): the `wsjt` module shared with ShellSDR (dials, slots, the decode worker, records, `tele`), a WSJT tab that decodes from an audio source (a live input or monitor, or a WAV; the dial typed in or from the file name; USB audio, the modes chosen), follows the day files ShellSDR writes in its WSJT folder (`"mode":"wsjt"`) and opens older days. Views: Decodes, Stations, Balloons with each balloon's track (the day's or the flight's fixes, altitude and voltage over time), the map (stations heard with their lines to HOME, the balloons' tracks), and the export of a track as GPX, KML and CSV. Built after ShellSDR's step 4, so the records and `tele` are settled first.

### 71.12 Step 1 as researched (2026-12-18)

**Dials.** Checked against WSJT-X's built-in list (`models/FrequencyList.cpp`, `default_frequency_list`, master read 2026-12-18) and sdroxide's `band_segments.rs` (the same for HF). The built-in table (Hz; `R1` = IARU Region 1 only):

- FT8: 1 840 000, 3 573 000, 7 074 000, 10 136 000, 14 074 000, 18 100 000, 21 074 000, 24 915 000, 28 074 000, 50 313 000, 50 323 000, 70 154 000 (R1), 144 174 000.
- FT4: 3 575 000, 7 047 500, 10 140 000, 14 080 000, 18 104 000, 21 140 000, 24 919 000, 28 180 000, 50 318 000, 144 170 000.
- WSPR: 136 000, 474 200, 1 836 600, 3 568 600, 7 038 600, 10 138 700, 14 095 600, 18 104 600, 21 094 600, 24 924 600, 28 124 600, 50 293 000 (R2, R3), 70 091 000 (R1), 144 489 000.
- 60 m: WSJT-X lists nothing (the channels differ by country); FT8 5 357 000 and WSPR 5 287 200 are the common ones and go in as built-in, marked as such.
- The later modes (71.2), from the same table since 0.6.36-b (71.20; this line was the plan): FST4 / FST4W 136 000, 474 200, 1 839 000 / 1 836 800; Q65 50 211 000, 50 275 000, 144 116 000; JT9 and JT65 on every HF band; MSK144 50 380 000 (R1), 50 260 000 (R2, R3), 144 360 000 (R1).
- 71.4's list was wrong on 2200 m (WSJT-X's WSPR dial is 136.000 kHz, not 137.4); corrected here.

**A channel may not straddle the center.** `mfsk-core`'s front end refuses a channel whose 0–6 kHz audio window contains the IQ's DC (`IqError::TooCloseToDc`): the WSPR dial 14.0956 MHz with the center at 14.100 MHz is refused. The VFO block says so for such a dial (`not decoded: on the center`), as for a channel outside the span.

**`mfsk-core` 0.18.0 does more than decode** (read 2026-12-18): `iq::IqReceiver` takes wideband IQ at any integer rate, has a channel per dial and mode (`add_channel(dial_hz, mode)`), cuts slots on UTC from the sample count (`set_time`), follows a drifting clock without losing slots, pauses channels a retune moves out of the band (`retune`), drops the open slots over a gap (`gap`), and hands each finished slot over as `CompletedSlot` (12 kHz audio, the dial, the slot's UTC), `Send`, to decode on any thread with an `AnyDecoder` per channel. Two channelizers: `Direct` (one per channel) and `Pfb` (a shared polyphase bank). So 71.4 and 71.5 use it as it is instead of ShellSDR's band channelizer and slot buffers: the processor owns an `IqReceiver`, the decode worker owns the decoders.

**Balloon telemetry** (the facts, from Traquito's `WsprEncoded` source, `src/WsprChannelMap.h`, `WsprMessageTelemetryBasic.h`, `WsprMessageTelemetryExtendedCommon.h`, and QRP Labs' S4 and U4B pages; `WsprEncoded` is AGPL-3.0, so ShellSDR writes its own code from these facts and does not copy it):

- **Channel** 0–599 = `id1Offset + 20·id3 + 5·lane + minute`, with `id1` `0` / `1` / `Q` (offsets 0, 200, 400), `id3` 0–9, `lane` 0–3, `minute` 0–4. The telemetry callsign's characters 1 and 3 are `id1` and `id3`.
- **Lanes**: the WSPR window is dial + 1400 … 1600 Hz in five 40 Hz bands, the middle one unused: the lanes are centred at dial + 1420, 1460, 1540, 1580 Hz (20 m: 14 097 020, 060, 140, 180 Hz). A receiver's calibration error can put a signal in the wrong lane; the lane is the decoded frequency's nearest centre, and a decode more than ±20 Hz from every centre gets no lane.
- **Start minute** within the 10-minute cycle: the list `{8, 0, 2, 4, 6}` rotated right by `{4, 2, 0, 3, 1}[band % 5]`, where `band` is the band's index in Traquito's list (2190 m, 630 m, 160 m, 80 m, 60 m, 40 m, 30 m, 20 m, 17 m, 15 m, 12 m, 10m, …); `minute` indexes the rotated list. 20 m (index 7, no rotation): 8, 0, 2, 4, 6; 10 m (index 11, rotated by 2): 4, 6, 8, 0, 2.
- **Pairing**: the regular message (type 1, the real call, grid4, power) at the start minute, the basic telemetry 2 minutes later in the same lane; extended telemetry in any of the five slots (start, +2, +4, +6, +8), which may replace either.
- **Callsign → position and altitude**: `v = ((c2·26 + c4)·26 + c5)·26 + c6` with `c2` base 36 (0–9, A–Z) and `c4…c6` base 26 (A–Z); `alt_m = (v % 1068)·20`, `grid6 = (v / 1068) % 24`, `grid5 = (v / 1068 / 24) % 24` (A = 0); the 6-character locator is the regular message's grid4 plus these.
- **Grid4 and power → the rest**: `v = (((g1·18 + g2)·10 + g3)·10 + g4)·19 + p`, `g1`, `g2` the letters (A = 0), `g3`, `g4` the digits, `p` the power's index in `0 3 7 10 13 17 20 23 27 30 33 37 40 43 47 50 53 57 60` dBm. Then, least significant first: `type = v % 2` (1 basic, 0 extended), `gps = (v/2) % 2`, `speed_kn = ((v/4) % 42)·2`, `volt = 3.00 + (((v/168) % 40 + 20) % 40)·0.05` V, `temp_c = (v/6720) % 90 − 50`. (QRP Labs' older S4 page puts a satellites bit where the type bit is now and reads the voltage index without the 20-step offset; Traquito's code and U4B's firmware are followed.)
- **Extended telemetry**: `type` 0; then `HdrRESERVED` (2 bits, must be 0, else ignored), `HdrType` (4 bits: 0 user-defined, 1 tracker, 2 GPS, both drafts, 15 vendor), `HdrSlot` (0–4), then the fields. A user-defined message needs its flight's field list (name, low, high, step) to be read; ShellSDR keeps the raw value and the header until such a list is given (71.7, later).
- **Zachtek WSPR-TX Pico**: altitude in the power field, `dBm = altitude_m / 300` rounded to the nearest power level (11 500 m → 37 dBm), position as the grid; the rest of its scheme (its type 3 message) still to be read from Zachtek's schema PDF.
- **Not yet known**: the frequency tolerance Traquito's site uses to match a regular message to its telemetry (its pairing code is not public). ShellSDR pairs by the channel's minute and lane, the call's registered channel and the same receiver, so the tolerance is the lane's ±20 Hz.

**The Pi 3 benchmark** (`tools/wsjt-bench`, a standalone crate on `mfsk-core` 0.18.0 without `parallel`; cross-built on the PC, run on the user's Pi 3 (`uoga3`, Debian 13, glibc 2.41) with `taskset -c 0`, 2026-12-18). Synthesized slots in white noise: FT8 25 signals at −21 … 0 dB, FT8 quiet 5 signals at −18 … −5 dB, FT4 15 signals at −16 … 0 dB, WSPR 12 signals at −28 … −8 dB; also noise alone. Milliseconds a slot, one core (the PC, an i7, for comparison):

| | Pi 3 | % of the slot | PC | decoded |
|---|---|---|---|---|
| FT8 busy, Fast | 3 133 | 21 % | 131 | 24 of 25 |
| FT8 busy, Normal | 12 754 | 85 % | 426 | 25 of 25 |
| FT8 busy, Deep | 17 214 | 115 % | 862 | 25 of 25 |
| FT8 quiet, Normal | 3 793 | 25 % | 151 | 5 of 5 |
| FT8 noise only, Normal | 795 | 5 % | 51 | — |
| FT4 busy, Fast | 256 | 3 % | 27 | 15 of 15 |
| FT4 busy, Normal | 1 693 | 23 % | 163 | 15 of 15 |
| WSPR, Normal | 2 190 | 1.8 % | 215 | 12 of 12 |
| WSPR, Deep | 7 176 | 6 % | 935 | 12 of 12 |
| WSPR noise only | 434 | 0.4 % | 20 | — |

No false decodes anywhere. A static musl build gave the same figures within 2 %. The Pi 3 is about 30 times slower than the PC here, where 8 to 10 times is usual; the cause is not known (the decoder's working set against the Cortex-A53's small caches is a guess).

`mfsk-core`'s IQ front end at 2 MS/s (the RSPduo's 2 MHz), one core: `Direct` 19.5 % of the Pi 3 per channel (PC 2.9 %), `Pfb` 71 % for the bank plus about 3 % per channel (12 channels 104 %). ShellSDR's own band channelizer costs 0.58 % per channel on the Pi 3 (ALE, 60.9-5).

**What this changes in 71.4 and 71.5:**

- **ShellSDR cuts the channels.** `dsp::band` (as ALE) gives each dial's channel IQ at a low rate; `mfsk-core`'s front end and `IqReceiver` then work at that rate (the USB-to-audio shift, the slot cutting on UTC, the retune and gap handling). Measured in step 2 (`wsjt-bench chan`, `chancheck`): each channel is cut around audio 1600 Hz with a cut-off of ±1600 Hz (audio 0 to 3200 Hz at −6 dB) at 15 625 Hz from 2 MS/s, mixed up by 2600 Hz so that its DC lies 1000 Hz below the dial (`mfsk-core`'s front end refuses DC inside the dial's 0–6 kHz window), and given to an `IqReceiver` of its own at the rate `iq::plannable_rate` makes of 15 625 Hz (with its ppm offset). Ten FT8 signals put into 2 MS/s IQ on 14.074 MHz came out decoded, all ten, on the PC and on the Pi 3 alike. Cost on the Pi 3, one core, at 2 MS/s: 47 % with one channel, 49 % with three (FT8, FT4 and WSPR of one band), 54 % with six, 70 % with twelve: the band's forward FFT is most of it (HFDL at 2 MHz costs the same, spec 59.9), each channel about 2 %. The PC: 3 to 5 % with up to six channels, 12 % with twelve. Every VFO type pays its front end at the source's rate; on a Pi 3 at 2 MS/s a WSJT VFO is one more VFO of that kind, plus its decoding (below).
- **FT8 depth by machine.** On a Pi 3 one busy FT8 channel at `Normal` takes 85 % of a core, too much beside the VFOs: the default there is `Fast` (24 of 25, 21 %), and a quiet band at `Normal` fits. The setting `Depth: Auto / Fast / Normal / Deep` is the user's; `Auto` (the default) chooses `Fast` on a Pi 3 class machine and `Normal` elsewhere. A slot still decoding when the next of its channel arrives is dropped and counted (71.5), so a too-deep setting shows as dropped slots, not as lag.
- **WSPR and FT4 are cheap**: WSPR at `Normal` is 2 % of a core per channel even on the Pi 3, so every WSPR dial in the span can be decoded; FT4 at `Fast` 3 %.
- **The decode worker**: one thread on a Pi 3 (the VFO threads need the other cores), two on a Pi 4 or 5, more on a desktop; FT8's slots go first (they are due every 15 s), WSPR's after.
- **Building for the Pi**: glibc 2.43 gave `log10f` a new symbol version; a binary built on the PC needs a `log10f` of its own, or the release builds' Docker image (Debian 13's glibc), in which ShellSDR's packages are already built.

### 71.13 Step 2 as built (0.6.20-b, 2026-12-18)

The core, with nothing on screen yet (the type, the service and the view are step 3). `mfsk-core` 0.18.0 is a dependency (`std`, `fft-rustfft`, `ft8`, `ft4`, `wspr`; no `parallel`); the dev profile builds it and `rustfft` at `opt-level = 3`, since the tests decode real slots.

- **`wsjt::dials`**: `Sub` (FT8, FT4, WSPR: the decoder's mode, the slot), `Region` (IARU 1 to 3), `Dial` (Hz and mode; `FT8 14074` in the profile, `Dial::parse`), `builtin(region)` (71.12's table), `all(region, user)` (the user's dials joined once, by frequency), `pick` (the dials of the ticked modes whose audio, the dial to 3200 Hz above it, lies inside the span and 90 % of the band; those with the band's center inside their audio or within 200 Hz of it go to `on_center`; past `MAX_CHANNELS` (64) the nearest to the VFO), `at_vfo` (one channel: the VFO's frequency, the first ticked mode). The DC rule of 71.12 is ShellSDR's own here: `rx` moves each channel's DC away, so `mfsk-core` never sees the band's center, but a zero-IF device's DC spike would still fall in that audio.
- **`dsp::band::Channelizer::with(fs, offsets, cutoff_hz, min_rate)`**: `new` is `with(.., 1350, 9000)` as before (HFDL, ALE unchanged).
- **`wsjt::rx::Receiver`**: 71.12's chain. `set_utc0` (the UTC of band sample 0): each channel's `IqReceiver` is told the time of its own next sample (`utc0 + k / rate − delay`, the channelizer's delay an eighth of its FFT), so slots fall on the UTC grid; without it they run from sample 0. `gap(lost)` drops the open slots. `gap_at(utc)` (0.6.37-b, what the processor's `mark` calls when the engine reports a gap: a driver overflow or a seek): the hole is the reading less the time the band samples counted since the last reading give; one of up to `FILL_MAX_S` (1 s) is filled with silence through the channelizer and the open slots kept, a longer one, a reading more than 1 s behind (a seek back) or no reading drops them as `gap` does. Before it every overflow dropped every open slot, so a 2 min WSPR slot never finished on a source that overflowed more often than every 2 min while FT8 and FT4 did; the wall-clock reading jitters by the driver's buffering, which only moves the grid by that much (the decoders' DT search covers it). `levels()` gives each channel's power. Out come `Slot { dial, slot }`, the slot `mfsk-core`'s `CompletedSlot` (12 kHz audio at a fixed RMS, its period index, its UTC).
- **`wsjt::worker::Worker`**: `new(threads)` (0: only `step()`, for tests), `submit(Job { vfo, slot })`, `take()` (`Done`: VFO, dial, period, UTC, the decodes, the milliseconds), `dropped()`, `waiting()`, `set_depth(sub, depth)` (Normal by default). A decoder per channel (VFO, dial, mode), kept between slots for its call-sign table; WSPR through `Decoder<Wspr>` for the drift and the message's fields, FT8 and FT4 through `AnyDecoder`. A waiting slot of the same channel is replaced (`dropped` counts it); the shortest mode first, then the oldest; a channel being decoded is not taken twice. The threads stop when the worker is dropped.
- **`wsjt::msg::parse`**: `CQ [DX|POTA|…] CALL [GRID]`, `TO FROM [GRID|REPORT]` (`-12`, `R+05`, `RRR`, `RR73`, `73`), `<…>` hashes (an unheard one leaves the call empty); anything else parses to nothing. **`wsjt::grid`**: `is_grid`, `to_lat_lon` (the middle of a 4 or 6 character square).
- **`wsjt::record::Record`**: 71.6's line: `v`, `mode` `wsjt`, `utc` (the slot's start), `sub`, `dial_hz`, `af_hz`, `snr`, `dt`, `drift` (WSPR), `text`, then `call`, `to`, `cq`, `cq_to`, `grid`, `report`, `dbm` where they apply, `km` (from the user's location to the locator), `vfo`, `rx_lat` / `rx_lon`, `src` (`WSJT FT8 14074`), `file`, `time_source`. WSPR's fields come from the message (type 1, 2, 3; a type 3's call as the decoder resolved it), FT8's and FT4's from `msg::parse`. `from_line` reads it back.
- Tests (25): the dials (print and parse, WSJT-X by region, the user's, the span and the band, the center, `at_vfo`, the limit), locators, parsing, records (FT8, WSPR types 1 and 3, the line's round trip and first keys), the receiver (slots per mode, a gap, the UTC grid), the worker (a slot's messages, WSPR's fields and drift, the drop, the order, threads), and end to end: FT8 and WSPR in one 48 kHz band through the receiver and the worker to records, both decoded on their slot with their tone and DT.

### 71.14 Step 3a as built (0.6.21-b, 2026-12-18)

The type works end to end: a WSJT VFO decodes, records the day file and shows the decodes. The tabs, stations and watch are step 3b.

- **Decisions (user, 2026-12-18).** Slot time: live from the system clock, in playback from the recording's name or metadata, as every decoder. `Depth: Auto` has no machine detection: it is decided from the decoding time itself (below), which also suits a PC that is busy.
- **The clock.** The engine already calls `VfoProcessor::mark(utc, gap)` on every processor before each block (the wall clock less the block live; the file's base time from its name or ICMT plus the read position in playback; `gap` after a seek or an overflow). `WsjtProcessor::mark` passes it to `Receiver::set_time` (a reading: the next band sample is at `utc`), after `gap(0)` when samples were lost. `mfsk-core`'s `IqReceiver::set_time` follows readings at a bounded rate (jitter moves the grid by milliseconds; it also tracks the sample clock's ppm) and steps when they jump, so ShellSDR does no smoothing of its own. `Receiver::gap(lost)` now advances the channel sample count with `mfsk-core`'s, so times after a gap stay right. Tested with readings every block with 20 ms jitter and a seek of 10 minutes: whole slots on 1 800 000 015 and, after the seek, on 1 800 000 645.
- **Settings** (`vfo::types::wsjt`): `FT8`, `FT4`, `WSPR` (boxes, bookmarked), `Channels: At the VFO / In span` (bookmarked), `Span` (kHz, In span), `Region` (IARU 1 to 3, the built-in dials), `Own dials` (text, `FT8 14074, WSPR 10138.7`; in the VFO's settings, not the profile as 71.4 said: settings reach a remote server, which is where the decoding runs), `Depth: Auto / Fast / Normal / Deep`, `Messages`. The processor picks its dials itself (`picked`: `dials::pick` In span, `dials::at_vfo` At the VFO); no app-side channel writing as ALE's networks need. Only the modes, channels, span, region, own dials and depth reach the processor; a change of the depth alone is taken without a rebuild (`update_settings`). Snap 1 kHz In span, 100 Hz At the VFO (WSPR's dials). Summary `WSJT FT8+FT4+WSPR 1000 kHz`.
- **The worker is the program's** (`worker::shared()`: a quarter of the cores, at least 1, at most 4; one on a Pi 3 or 4). Each processor has an owner id (`new_owner`), submits its slots under it with its depth (`Job { owner, slot, depth }`) and takes only its own results (`take_for`); its decoders are keyed by owner, dial and mode, and rebuilt when the depth differs. At its end a processor waits up to 3 s for its slots (`wait_for`: a file's last slot), and when dropped its waiting slots, results and decoders go (`forget`). The slots never cross the wire (a WSPR slot is about 6 MB): on a remote setup the server decodes and only the decodes travel.
- **`Auto`** (`worker::AutoDepth`, per mode): Normal; Fast when one period's decodes together took more than 60 % of the period times the threads, or a slot of the mode was dropped; Normal again after 4 periods in a row under 12 % at Fast (Normal costs about four times Fast, 71.12). A result decoded at a depth no longer in use is not counted.
- **`DataItem::WsjtDone(Done)`** (wire tag 12, JSON: owner, dial, period, UTC, decodes, depth, ms) and **`DataItem::WsjtStatus(Status)`** (tag 13, twice a second: channels and levels, dials on the center, dials past the limit, the VFO's pending slots, slots dropped, threads, each mode's depth now). `Decode.wspr` is ShellSDR's own `WsprFields { kind, call, grid, dbm }` (serialisable; a type 3's call as the decoder resolved it).
- **`wsjt::service::WsjtService`** (`wsjt_app`: started with the first WSJT VFO, stopped with the last; the folder is `Messages`, else the recordings folder of WSJT (`Dir:`) as it is; until 0.6.33-b `wsjt` in it when WSJT had no folder of its own): each decode a day-file line with the VFO, the user's location and distance, and in playback the time source and file; today's decodes reloaded at start (the last 1000 kept for the view); counts per mode; the **clock check**: the median DT of the last 50 live FT8 and FT4 decodes (not WSPR's, not a recording's), at least 5.
- **The view** (`ui::wsjt_view`, first form): the active VFO's status line (`2 channels: FT8 14074, WSPR 14095.6 · on the center: FT4 14080 · FT8 Fast WSPR Normal · decoding 1 · 3 slots dropped`), the clock line (`Clock DT +0.2 s`, or reversed `Clock off by +1.8 s: set it (NTP), FT8 stops near 2.5 s` past 1 s), a write error if any, then the latest decodes of every WSJT VFO, newest at the bottom, a line between slots, CQs bold: `time mode dial snr dt af text km`.
- Tests: 39 in `wsjt` and the type (receiver readings and seek, owner and depth handling, `Auto` both ways and on a drop, the type's settings and repairs, the processor decoding an FT8 slot on the clock it is given, a dial on the center reported, the service's day file and reload, the clock check), the wire round trip of both items, and a render test from data to screen and day file.

### 71.15 Step 3b as built (0.6.22-b, 2026-12-18)

- **Tabs** (`wsjt::service::Tab`): **Decodes** (every WSJT VFO's latest 1000, newest at the bottom, a line between slots, CQs bold, watched calls in the accent, the selection reversed; columns time, mode, dial, SNR, DT, AF, message, km), **Stations** (each call heard today from today's day file and what follows: grid and distance of its last locator, times heard, best SNR, modes, last heard; the last heard first; `watched` marked), **Channels** (the active VFO's channels: level, slots, decodes, the last slot's count, time and decoding time; the dials on the center and past the limit explained; totals per mode since start).
- **Filters**: modes (all, FT8, FT4, WSPR), CQs only, watched only; on both lists. The second line shows the clock check, then `held`, the filters, the watch list, `bell off`, and a write error.
- **Watch**: a list of calls; a decode is watched when it is from or to a watched call; one heard rings the bell (`sound`, on by default). Kept in the first WSJT VFO's settings as `watch` (comma-separated) and `sound`, outside the schema and outside `dsp_settings`, so changing them never rebuilds the processor. F4 watches (or stops watching) the selected station, or the selected decode's caller (else whom it calls; never an unresolved `<...>`).
- **Keys**: F1 help, F3 / `v` next tab, F4 watch, F7 / `m` modes, F8 / `f` follow or hold, `c` CQs only, `w` watched only, `b` bell; arrows, PgUp / PgDn (the list's height, kept at drawing), Home / End. Moving off the newest decode holds the list; reaching it again follows. Mouse: the tabs, the F-keys, a row selects it, the wheel scrolls. The help screen has a `WSJT view` section.
- Report events and Regulars for watched calls stay for step 5.
- Tests: the service's stations, watch and bell, filters and selection, the preferences' round trip through the settings, the list window keeping the selection on screen with slot separators, and the render test through every tab, F4 saving the watch in the settings, the bell, the CQ filter and holding.

### 71.16 Step 4 as built (0.6.23-b, 2026-12-18)

- **`wsjt::tele`** (ShellSDR's own code from 71.12's facts): `decode(call, grid, dbm)` reads a type 1 message shaped as U4B / Traquito telemetry (callsign `0`/`1`/`Q`, base 36, digit, three letters; a field-letter grid; a WSPR power) into `Basic` (5th and 6th locator characters, altitude, temperature, voltage, speed in knots, GPS bit), or `Extended` (type bit 0: read since 0.6.35-b, 71.19); `channel_of` gives the channel (0–599) from `id1`, `id3`, the band (`band_index`, Traquito's list), the lane (`lane`: 1420, 1460, 1540, 1580 Hz ± 20) and the start minute (`start_minutes`, rotated by band; the telemetry is 2 minutes after the start); `encode` is the inverse (the tests round-trip it). A hand-worked message (`0A1BCD AA00 10`: 5 420 m, `gv`, GPS, 4.00 V, −50 °C) is a test. Zachtek: altitude = dBm × 300 m.
- **Following balloons**: `balloons` in the first WSJT VFO's settings, `LY2BOS U4B 347, SP9ABC Zachtek` (a U4B entry needs its channel; the call first; `CALL` left from the prompt is refused). F4 in the Balloons tab edits it in a prompt, with the selected unknown balloon's entry added to complete (`CALL U4B 347`); `e` edits the watch list.
- **Pairing** (`WsjtService::attach_tele`, before the line is written): the regular type 1 messages (a real call and grid4) of the last 12 minutes are kept with their slot, dial and lane. A U4B basic message takes the call of the balloon followed on its channel (and that call's grid4 from the slot 2 minutes before, same dial and lane); else, untracked, the one regular message in that lane and slot (`call guessed`); else none (`?347`, the locator only its 5th and 6th characters, no position). A followed Zachtek call's own messages (type 1 or 3) are fixes too.
- **Records**: the telemetry decode's line carries `tele`, written in its fields' order: `scheme`, `channel`, `call`, `grid`, `lat`, `lon`, `alt_m`, `temp_c`, `volt`, `speed_kn`, `gps`, `tracked`; `km` is then the distance to the balloon. A telemetry callsign is not a station. Today's file reloads the balloons.
- **The Balloons tab** (between Stations and Channels): one row per balloon, followed first, then the last heard: key, last fix time, locator, altitude, distance, voltage, temperature, speed, fixes today, scheme and channel; the last row the selected one's detail (position, GPS, SNR and dial, followed / guessed / unpaired). A followed balloon heard rings the bell as a watched call does.
- Traquito extended telemetry: 71.19 (0.6.35-b).

### 71.17 Step 5 as built (0.6.24-b, 2026-12-18)

- **Report** (71.6's counters): `wsjt.decodes` and of them `wsjt.ft8`, `wsjt.ft4`, `wsjt.wspr`, `wsjt.fixes` (telemetry made into a balloon's fix), counted as decoder output (`file.` from a playback); `wsjt.dropped` (slots the worker dropped: its count is the program's, so the service takes the first status as the base and counts the rises, once over every WSJT VFO). Distinct per day and month (spec 27, live only): `wsjt.stations` (calls heard, not telemetry callsigns) and `wsjt.balloons` (`SeenKind::WsjtStation`, `WsjtBalloon`). The `WSJT` log category: `WATCH hh:mm  CALL heard on FT8 14074 kHz: <text>` (a watched call, from it or to it, once in 10 minutes per call: `WATCH_MEMORY_S`) and `BALLOON hh:mm  LY2BOS KO24ab 12340 m, 54.06 N 24.04 E on WSPR 14095.6 kHz` (each followed balloon's fix), with the VFO tag. Both go to the hook by default (`hook_wsjt`, the Report's settings row `on WSJT watch`). The Today page, the Report panel, the day's Markdown and the activity by hour have WSJT rows. `WsjtService::take_reported` on each Report tick and when the last WSJT VFO goes.
- **Regulars** (spec 61): `wsjt::regulars::sightings`: a day-file line as its caller's sighting (a hash not yet resolved, a line without a caller and telemetry left out); the dial (kHz) as the channel, the locator's position, tags `mode:`, `grid:`, `to:` (whom it worked), `cq`; hours in UTC (`RegularsBook::utc_hours`). The fifth tab `Regulars` (after Channels; F3 / `v` and the tab click), counted while shown: the shared list (`CALL`, who = locator and modes, days 7/30, count, last, 14 days, km), the selected call's detail below it (heard, first, last, hours, channels, position, modes, locators, worked, CQ count); `s` sort, `n` all / new / gone, `p` period; F4 watches the selected call. The WSPR pairing's own list of regular messages was renamed `wspr_regulars` beside it.
- **Scheduler**: nothing of the type's own: WSJT always records its decodes (`native_always_on`), so a Record job without the baseband holds the tuning for its window and the day files get the decodes (a test with the 20 m bookmark of 71.8). 
- **Status page**: WSJT joins the Activity feed (and its filter chips): the `WATCH` and `BALLOON` lines; info level, so they do not count as unseen alerts.
- Enter from a regular to its decodes and the Report's newcomers and regulars gone: 71.21 (0.6.39-b).

### 71.18 The service shared with DSQrust (0.6.25-b, 2026-12-18)

DSQrust's WSJT tab (its PLAN 12) uses `wsjt::service` as it is, as its ALE tab uses `ale::service` (only the paths of `record`, `time`, `geo` and the `Settings` type differ). For that:
- **The day file is followed**: the service shows the day in view from its file and takes in the whole lines appended to it each second (`tick`, a half-written line waits), so decodes another program writes into the same folder (DSQrust, a second ShellSDR) appear; its own lines come back by the file once. Only its own decodes go to the Report and ring.
- **A day in view**: `show_day(Some(date))` shows another day (decoding goes on into today's file), `None` today; `day()`, `is_today()`. Following, the view goes to a decode's own day (a recording's); at local midnight a view of that day moves to the new one. The WSPR pairing's memory belongs to decoding and stays when the view changes.
- `regular_who` and `regular_detail_fields` moved from `wsjt_app` to `service` (`wsjt_app` re-exports them).
- ShellSDR's WSJT view stays on today and the recording played; picking another day there is not offered (yet).

### 71.19 Step 6: Traquito extended telemetry (0.6.35-b, 2026-12-21)

The user asked for it on 2026-12-21. The facts come from Traquito's pages (`/pro/telemetry/extended/`, `encoding/uniform`, `encoding/segmented`, `extended/TrackerTelemetry`, `extended/GpsTelemetry`, `code/userdefined`, `code/vendordefined`). No code was taken from the AGPL `WsprEncoded`.

- **The number.** Callsign characters 1 and 3 are the channel's id (as in basic telemetry). The rest of the callsign, the locator and the power make one number, `C = v · 615 600 + w`. Here `v = ((c2·26 + c4)·26 + c5)·26 + c6` (c2 base 36, the letters 0–25) and `w = (((g1·18 + g2)·10 + g3)·10 + g4)·19 + p`: the two halves basic telemetry reads apart. The pages leave the order of the characters open. It was found by trying every order against their two worked examples (`036KVF PP73 30`, `006AAH KK13 30`), and only this one fits both.
- **Its digits**, least significant first:
  - the type bit (radix 2, 0 = extended);
  - `HdrRESERVED` (4; not 0: the message is ignored, `Telemetry::Reserved`);
  - `HdrType`, the kind (16: 0 user-defined, 1 Tracker, 2 GPS, 15 vendor);
  - `HdrSlot` (5: the window's start minute + 2 · slot);
  - then the kind's fields in the order of its list, each with the radix of its values.
- **The fields.** A uniform field has `lowValue`, `highValue`, `stepSize` (values low, low+step … high). A segmented field has `valueSegmentList` `[[low, step, high], …]`, each segment starting where the one before ends, and a shared bound counted once. Writing a value clamps it and takes the nearest value, halfway up. A list holds at most 608 212 404 values (Traquito's limit). `tele::parse_fields` reads Traquito's JSON: an array, or the objects separated by commas as its pages write them. `read_fields` refuses a number with digits left over (the wrong list). `pack_fields` and `encode_extended` are the inverse (tests, a simulator).
- **Built in** (Traquito's drafts):
  - **GPS** (kind 2):
    - Latitude row 0–126 and Longitude column 0–253, the cells 180/127° by 360/254°, the position the cell's middle;
    - Altitude in feet in 8 segments up to 65 000 (kept in metres);
    - Speed in mph in 4 segments up to 310 (kept in knots).
  - **Tracker** (kind 1):
    - Id13, Temp °F (−80…40 by 5, then 40…64 by 8; kept in °C), Voltage (2.7…6.06 in 3 segments), Window 1–6, GpsLockType 0–2 (>0 = GPS valid);
    - SubLat and SubLng 0–33: the sub-cell of the same window's GPS cell (34 × 34; the middle of the sub-cell, ShellSDR's reading, since the pages give no formula).
- **A flight's own lists.** User-defined (0) and vendor (15) messages are read with the flight's file in the profile folder: `wsjt-extended/<CALL>.json` (user-defined) or `<CALL>.vendor.json` (vendor). Each is Traquito's field list, keyed by the flight's call. They are read when the WSJT service starts and when the Balloons list changes (`WsjtService::load_ext_fields`). A file that cannot be read is named in the view's notice. Without a list, the message keeps its kind, slot and number (`raw`).
- **The flight.** It is found as for basic telemetry, by the channel of the message's own slot (`tele::channel_of_slot`): the followed balloon on that channel, else the one regular message in slot 0 of the window, same dial and lane, else none. An extended message in slot 0 (replacing the regular one) has only the followed balloon.
- **The fix.** The day file's `tele` gets `ext`: `kind`, `slot`, `fields` (`name`, `unit`, `value`), or `raw`.
  - GPS gives the position (a 4-character locator, the cell's size), altitude and speed.
  - Tracker gives temperature, voltage and the GPS bit, and with the window's GPS cell the finer position (6 characters).
  - The others give their fields only, `alt_m` 0.
  - The Balloons row keeps the balloon's last position, altitude and readings when an extended message carries none.
  - The Balloons detail line starts with the last extended message (`Tracker slot 3: Temp 56 F, …`).
  - The Report's `BALLOON` line of a followed balloon gives that text when the message has no position.
- **Tests.**
  - Both of Traquito's examples decode, and the user-defined one encodes back.
  - The clock-drift segments (19 values), the Tracker product (605 928 960), GPS's cell example (40.742, −70.032 → row 92, column 77) and invalid lists.
  - A channel by slot.
  - A window with regular, GPS, Tracker and user-defined messages of a followed balloon: altitude, speed, the sub-cell, °C, the file's list, the balloon's merged row, the line round trip, the Report line, and a flight without a list keeping `raw`.

### 71.20 Step 6: the later modes (0.6.36-b, 2026-12-21)

The user asked for them on 2026-12-21. `mfsk-core`'s features `fst4 fst4w jt9 jt65 q65 msk144` are on; each mode is a `Sub` with its own mode box, all off by default (FT8, FT4 and WSPR stay on), so an existing VFO decodes what it did.

- **The modes.** One T/R period each, the common one:
  - `FST4-60` (Mode `FST4-60A`): the LF/MF QSO mode. Its decoder searches 200–2900 Hz, not WSJT-X's 600–1400 Hz default window.
  - `FST4W-120`: WSPR's successor on 2200 m and 630 m. It shares the WSPR dials, so a channel's audio goes to both decoders there (71.4).
  - `JT9` and `JT65` (60 s).
  - `Q65-30A` on the terrestrial dials and `Q65-60A` on the EME dials (50.211, 144.116 MHz), as WSJT-X's users mostly run them. The other Q65 sub-modes, FST4 and FST4W periods go in as their own `Sub` when someone wants them (the receiver and the worker take any `mfsk-core` mode).
  - `MSK144` (15 s). It is not one of `mfsk-core`'s slot modes. Its channel takes FT8's 15 s slots (`Sub::mode` is FT8 for the cutting), and the worker hands the slot's audio, scaled to 16-bit, to `msk144::decode::decode_slot` (centre 1500 Hz, ±100 Hz, the depth). Bursts anywhere in the 15 s are found.
- **Names.** `Sub::name`: `FST4-60`, `FST4W-120`, `JT9`, `JT65`, `Q65-30A`, `Q65-60A`, `MSK144`. `Sub::parse` also takes `FST4`, `FST4W`, `FST4-60A` and `Q65` (30 A), as WSJT-X's list writes them, so `Own dials` can say `FST4W 474.2`. The day files carry the name. The mode keys: `fst4`, `fst4w`, `jt9`, `jt65`, `q65a30`, `q65a60`, `msk144`.
- **Dials.** WSJT-X's `FrequencyList.cpp` up to 2 m, with its regions (listed in 71.12). 222 MHz and up are left out, as for the first modes.
- **The clock check** (the view's second line) takes only FT8 and FT4 (`Sub::tells_clock`): the other modes' DT is coarser.
- **The view.** The decode line's mode column is 9 wide (`FST4W-120`). The mode filter steps through FT8, FT4, WSPR and then each later mode heard on the day.
- **The Report.** The later modes count in `wsjt.decodes`, and each in its own counter since 0.6.39-b (71.21).
- **Tests.** Each later mode decodes a slot of its own synthesized message at 1500 Hz (the worker); 31 s of a 6 m band gives MSK144 two slots, Q65-30A one and JT9 none yet (the receiver); the dials, names, regions and parsing; the defaults tick only the first three modes; the 20 m pick now includes JT65 14 076, JT9 14 078 and FST4W 14 095.6.
- **The Pi measurement: DONE** (closed by the user, 2026-12-23, without a run of its own; no figures were taken). The modes stay off by default. JT65 and Q65 are the heavy ones (`mfsk-core`'s own figures); `tools/wsjt-bench` measures them if a Pi 3 ever struggles. JT65 also returned two false texts beside a very strong (unrealistically clean, full-scale) test signal, none at normal levels or on noise.

### 71.21 The rest of WSJT (0.6.39-b, 2026-12-23)
Asked 2026-12-23 after the steps were done: sync DSQrust, drop the online features, Enter from a regular, the Report's per-mode counters and newcomers, and the last WSJT decodes on the phone page.
- **Nothing online** (the user's decision): spot upload (WSPRnet, PSK Reporter) and `wspr.live` spots are dropped from the plan, not deferred.
- **Enter on a regular** (Regulars tab): `WsjtService::open_regular` shows that call's decodes (sent by it or to it, `call_only`) in the Decodes tab, on the day it was last heard (`show_day`: that day's file in view when not today; decoding goes on into today's file). The status line says `<CALL> only (Esc: all)` and `day YYYY-MM-DD`; Esc (`close_call`) clears the call and goes back to today, following the newest. One day, as the other views' Enter.
- **Each mode's counter**: `Reported::later` is a map by mode; the Report counts `wsjt.<key>` (`Sub::key`: `fst4`, `fst4w`, `jt9`, `jt65`, `q65a30`, `q65a60`, `msk144`) beside `wsjt.ft8`, `wsjt.ft4`, `wsjt.wspr`. The Today page and the midnight Markdown list FT8, FT4 and WSPR always and a later mode when it decoded any (`keys::wsjt_modes_text`).
- **New and gone** (spec 61.2), for every kind the seen files count (`report::seen::Seen::news`): a newcomer is heard on the day for the first time ever (not in an earlier month's file, no earlier bit this month; nobody on the first day anything of the kind was heard); a regular gone quiet was heard on at least 5 of the 30 days before the last 7 and not in those 7 (`REGULAR_MIN_DAYS`, `REGULAR_WINDOW_DAYS`, `QUIET_DAYS`; the month before is kept in memory for the window). ALE channels are left out. The Today page shows `New and gone`, a line per kind and side with the count and 10 names (`some_of`), for days of the month in memory; the midnight Markdown has a `## New and gone` section with up to 50 names (a day of another month reads the files once).
- **Last WSJT** on the phone page and the Report's `Last heard` (spec 63): the newest 5 decodes of the day in view, `FT8 CQ DL1ABC JO62 -10 dB 1234 km` with the dial in kHz.
- **DSQrust** takes the shared `wsjt` modules (the receiver's hole filling of 0.6.37-b, `Reported::later` by mode, `call_only`, `open_regular`, `close_call`).
- Tests: newcomers and regulars gone over two months and the first day; the midnight Markdown's section; each later mode's counter and the line; the last WSJT decodes in `recent()` and the snapshot; Enter on a regular heard yesterday and Esc back to today.

## 72. Noise reduction for every VFO type: a channel front end (PLANNED; step 1 DONE in 0.6.26-b, 72.6; step 2 for Voice in 0.6.27-b, 72.7; RTTY, NAVTEX, DSC in 0.6.28-b, 72.8; audio NR (RNNoise) for Voice in 0.6.29-b, 72.9; OMLSA, NR2 and DFN3 in 0.6.30-b, 72.10; the blanker for FAX, Digital and DRM in 0.6.32-b, 72.11; for WSJT, HFDL and ALE on the whole band in 0.6.33-b, 72.12)

### 72.1 Where things stand

- Each type's processor gets the whole band (`VfoProcessor::process(wideband)`) and cuts its own channel: Voice's `VfoChain` mixes with its NCO, decimates (`dsp::channelizer`), runs the notches (spec 35) on the channel IQ, then the channel filter and the demodulator; DSC, FAX, Digital, NAVTEX, RTTY, DRM have their own; HFDL and ALE use the band channelizer. Plugins already get their channels cut out by ShellSDR (47.6).
- The notches exist only in Voice. There is no noise blanker and no NR.

### 72.2 The layer

A **channel front end**, owned by the host, between the source and every type:

```
 band IQ ─▶ extraction (NCO + decimation, or the band channelizer)
          ─▶ conditioning: noise blanker ─▶ notches ─▶ IF NR        (channel IQ, every type)
          ─▶ the type's processor (demodulator / decoder)
          ─▶ audio NR                                                (audio types only: Voice, audio plugins)
```

- Extraction moves out of the processors into the host, as the plugins have it (47.3): a type states its channel (center, rate, width) and receives channel IQ. Built-in types move over one at a time; until then a type keeps its own extraction and gets no conditioning.
- **Conditioning on IQ** applies to any type: the **noise blanker** (impulse blanking on the channel, cheap, the one stage that helps decoders most against power-line and switching noise), the **notches** (spec 35, moved from Voice to the front end, so a carrier can be notched out of an RTTY or DSC channel), and **IF NR**: SDR++Brown's logMMSE on complex samples (`if_nr.h`, `logmmse.h`; GPL), run at the channel's rate (a few kHz to tens of kHz: cheap even on a Pi 3; Brown's own use on the whole band at 192 kHz is not offered on the Pi).
- **Audio NR** after the demodulator, for Voice and audio-giving plugins: OMLSA-MCRA (`af_nr.h`, from Brown), NR2 (WDSP's EMNR, as sdroxide's Rust port), and the neural engines of 72.4.
- The settings are the same for every type: host-owned keys merged into each type's schema (`NB`, `Notches`, `NR`, `NR level`, and for audio types `Audio NR`), shown as a `Conditioning` group in the VFO block, kept with the VFO, its bookmarks and jobs as any setting.

### 72.3 For decoders: off by default, measured first

Spectral NR is made for the ear. Data decoders are built for Gaussian noise: an adaptive gain per bin changes tone amplitudes and the noise statistics a soft decoder relies on, and its non-linear gain hurts phase and OFDM modems (DRM, HFDL). WSJT modes decode at −24 dB SNR because their decoders see the plain noise; NR there usually costs decodes. So for decoder types the conditioning is offered but off by default, and each type is measured with and without it on the recordings already used (the DRM bench, the HFDL recordings, `wav/`) before any default is changed. The noise blanker and the notches are the parts most likely to help.

### 72.4 Neural NR: the candidates

- **RNNoise** (Xiph; Rust port `nnnoiseless`, BSD-3-Clause, pure Rust): small recurrent net, 48 kHz, 10 ms frames, about 1 % of a desktop core; fine on a Pi 3. The first neural engine to offer.
- **DeepFilterNet3** (`deep_filter`, MIT / Apache-2.0, through tract, the model embedded, about 8 MB): clearly the best of these for speech in sdroxide's comparison, 48 kHz; probably too heavy for a Pi 3 in real time, fine on a Pi 4/5 or a PC: measured, then offered where it keeps up.
- **GTCRN** (a very small speech-enhancement model, about 50 k parameters, ONNX, 16 kHz): a candidate for the Pi between RNNoise and DFN3; its licence and quality on SSB to be checked.
- **HamNoise** (`e04/HamNoise`, MIT, 2026): trained for ham audio with **separate CW and voice models** (INT8, 9.6 kHz, 10 ms hops), which none of the others has. But the repository publishes only the browser app and a thin C wrapper: the engine (`mptf_engine.cpp`) and the weights are not in it, and the weights' licence is not stated. To use it, ask its author for the engine and the weights under a stated licence; then it would be linked as C++ through FFI. Worth asking for the CW model alone.
- Also known but not usable: RM Noise (remote and proprietary), NVIDIA RTX Voice / Broadcast (proprietary, GPU).
- For CW the user's own DBL-CW-AI (`../DBL-CW-AI`) is a decoder, not a denoiser; a CW denoiser before it (HamNoise's CW model) could be measured with its benchmark.

### 72.5 Steps

1. The front end with extraction for Voice (behaviour unchanged, tests unchanged), the notches moved into it.
2. Noise blanker and IF logMMSE; Voice first, then the types one by one as they move to host extraction, each measured (72.3).
3. Audio NR: OMLSA-MCRA, NR2, RNNoise; DeepFilterNet3 behind a cargo feature, with Pi figures.
4. HamNoise if its author provides the engine and weights.

### 72.6 Step 1 as built (0.6.26-b, 2026-12-19)

- `src/vfo/front.rs`, the host's channel front end. `FrontSpec`: the band's rate, the channel's centre from the band's centre, the least rate the type needs, the channel's centre from the dial. `Front`: the NCO, the channelizer to the first halving at or above that rate, then the conditioning, and the last block kept for the channel view (`process` gives a slice of it: no copy per block). `Conditioning`: what the host-owned settings keys say, the same for every type; for now the notches (`Conditioning::from_settings`). Taken live by `Front::set_conditioning`.
- The notch settings (`Notch`, `Notches`, `NOTCHES`, `NOTCH_ON`, the limits) moved from `vfo::types::voice` to `vfo::front`. `voice` re-exports them, so the Voice view, the TUI keys and the settings file are unchanged.
- `dsp::chain::VfoChain` holds a `Front` in place of its NCO, channelizer, notch bank, channel offset and last channel. `set_notches` stays (the chain's tests); Voice calls `set_conditioning`. A change of the notches alone is still taken live.
- How a type uses it: it builds a `Front` in its `build_processor` and feeds its demodulator or decoder the front's output. The engine and `VfoProcessor` are unchanged (a type still receives the band and the engine knows nothing of the front), so the types can move one at a time and every test of a type keeps working. The plugins' `Extractor` (47.6) is the same extraction and stays as it is for now.
- Behaviour unchanged, checked: before the change a temporary test fed every Voice mode (USB, LSB, AM, NFM, WFM, CW, DSB) a three-tone signal with two notches on, and summed the audio and the channel IQ. After it, the sums were identical to the last digit, and so were the rates and offsets. The test was then removed. New test: `vfo::front` cuts a channel to its rate, a notch takes a tone out, and switching the notches off live brings it back.
- Next, step 2: the noise blanker and IF logMMSE in `Conditioning`, Voice first, with the keys and the `Conditioning` group in the VFO block; then the types one by one, each measured (72.3).

### 72.7 Step 2 for Voice as built (0.6.27-b, 2026-12-19)

- **The noise blanker**, `dsp::blanker::NoiseBlanker`: SDR++'s `NoiseBlanker` (the average amplitude followed at 500 Hz, about 2 ms; a sample above `level` times it is scaled down to it). Its level is in dB here (SDR++ shows a ratio labelled dB): `nb_level`, 3–30 dB, default 12 dB (a ratio of 4: Gaussian noise passes it about 3 times in a million).
- **IF noise reduction**, `dsp::logmmse::LogMmse`: SDR++Brown's `IFNRLogMMSE` (GPL-3.0, as ShellSDR) written again in Rust, in the order of its source: 20 ms frames, half overlapping, a Hann window, the log-spectral-amplitude gain `A·exp(E1(v)/2)` with the decision-directed a-priori SNR (0.98, floor −25 dB, a-posteriori capped at 40), overlap-add; the noise first from the first 12 frames smoothed across the bins, then Brown's wideband estimate (each bin's mean and variance over the last 200 frames, 2000 for a short FFT; the bins quieter in variance than the commonest variance are noise, the rest filled in between; the outer 15 % of the channel never taken). `nr_amount` (25–200 %, default 100) is Brown's compensation. Different from Brown, and why:
  - the output has as many samples as the input, delayed by one frame (20 ms): a stream's sample count stays its time (the decoders count on it); the first 12 frames pass while the noise is first measured;
  - no `×4` on the output: with every gain 1 the output is the input (a test);
  - the FFT is padded to a power of two (20 ms at 31 250 Hz is 1252 = 4 · 313 points, slow with that prime factor; more padding only interpolates the spectrum);
  - `exp(E1(v)/2)` comes from a table over `ln v` (within 0.1 %), the noise as its reciprocal, the noise estimate follows every 4th frame (it averages 2 s anyway) and its threshold every 12th: the per-bin arithmetic was most of the cost on the Pi.
- **The front end**: `Conditioning` has `nb_db` and `nr` besides the notches, from the keys `nb`, `nb_level`, `nr`, `nr_amount` (`vfo::front`); the order on the channel is blanker, notches, NR. Each is taken live; a stage already on keeps its state (NR its noise estimate). `front::schema_fields()` gives the four fields (`Noise blanker`, `NB level` while on, `Noise reduction`, `NR amount` while on; bookmark fields), which Voice adds after its own. Voice hides NR on WFM and does not apply it there even if the key is set: a Pi 3 core would not keep up (below), and broadcast FM has no use for it. A change of these keys is taken without rebuilding the processor.
- **Tests**: E1 against known values; the table against E1; with every gain 1 the output is the input delayed by 626 samples at 31 250 Hz; 6 s of noise with a tone from second 3: the noise down 18.3 dB, the tone +0.03 dB; the holes filled; the blanker cuts 40 dB impulses to its level and leaves the tone between them alone; the front's keys, NR's sample count, the schema fields; Voice takes NB and NR live and a clean tone goes through; the VFO block's rows (the tests of the rows and of the Down key now step past the two new rows; the `CW_TONE` constant is a row's place, so the tests look the tone up by its key).
- **Cost**, `tools/nr-bench` (a standalone crate on these two files; `taskset -c 0`, 10 s of noise, 10 ms blocks), % of one core in real time:

  | Mode (channel rate) | PC (i7) NB | PC NR | Pi 3 NB | Pi 3 NR |
  |---|---|---|---|---|
  | CW (3906 Hz) | 0.00 | 0.14 | 0.03 | 0.9 |
  | AM (15 625 Hz) | 0.01 | 0.52 | 0.12 | 3.6 |
  | USB / LSB (31 250 Hz) | 0.02 | 1.07 | 0.24 | 7.4 |
  | NFM (62 500 Hz) | 0.03 | 2.13 | 0.48 | 15.6 |
  | WFM (250 kHz) | 0.11 | 8.60 | 1.92 | 73.2 |

  The first port cost 14.8 % on SSB and 112 % on WFM on the Pi 3 (the 1252-point FFT, E1 per bin); `nr-bench fft` shows the FFTs alone are 1.5 % on SSB.
- **On a real recording**: `examples/iq_wav_demod` takes `COND=nb,nr`. Shannon VOLMET 13264 kHz USB (`wav/20261104T100029_baseband_13264000Hz.wav`, 40 s, bandwidth 2300 Hz): the quietest tenth of 50 ms blocks (the pauses) −20.6 dBFS without, −25.3 dBFS with NR, −25.1 with NB and NR; the median −6.1 / −6.4, the loudest tenth −2.9 / −2.7: the pauses 4.7 dB quieter, the speech as loud (the SSB AGC raises the pauses again, so the 18 dB of the noise test is not heard as such). The three files were made for the user to listen to.
- Next: the other types one by one (72.3: each measured with and without, off by default for decoders), then audio NR (step 3).

### 72.8 RTTY, NAVTEX and DSC on the front end, measured (0.6.28-b, 2026-12-19)

- The three processors cut their channel with `Front` (they each had the same NCO and channelizer; the rates are unchanged: RTTY the pair's `min_rate`, NAVTEX and DSC `MIN_IQ_RATE`), `channel_iq` is the front's last channel, and `set_conditioning` is on each. `build_processor` and `update_settings` take `Conditioning::for_decoder` (the keys without IF NR). The conditioning keys are in `dsp_settings` (`front::keys_of`) and taken live: NAVTEX now also takes Reverse live, DSC still never rebuilds (a call being read goes on).
- Measured (72.3) with `examples/cond_bench` before deciding: each processor made directly, band IQ at 62 500 Hz, 30 s of text (RTTY 45.45/170, NAVTEX) or 20 calls (DSC, the conformance call), complex Gaussian noise at an SNR over 500 Hz, and the same with impulses (20 a second, 0.2 ms, about 50 dB above the signal). RTTY and NAVTEX: % of characters wrong; DSC: calls right of 20.

  | | SNR dB | off | NB | NR | NB+NR |
  |---|---|---|---|---|---|
  | RTTY, noise | −3 / 0 / 3 | 44.5 / 7.3 / 0.0 | 43.9 / 7.3 / 0.0 | 76.2 / 57.9 / 14.6 | 78.0 / 58.5 / 14.6 |
  | RTTY, impulses | 0 / 3 / 6 | 79.3 / 73.8 / 68.9 | 40.2 / 15.9 / 7.3 | 84.8 / 84.8 / 87.8 | 76.2 / 68.9 / 41.5 |
  | NAVTEX, noise | 0 / 3 / 6 | 34.8 / 3.0 / 3.0 | 34.8 / 3.0 / 3.0 | 100 / 65.9 / 3.7 | 100 / 66.5 / 3.7 |
  | NAVTEX, impulses | 3 / 6 / 9 | 41.5 / 37.2 / 36.0 | 3.7 / 2.4 / 2.4 | 100 / 100 / 100 | 86.0 / 4.9 / 3.0 |
  | DSC, noise | 3 / 6 / 9 | 13 / 20 / 20 | 13 / 20 / 20 | 0 / 3 / 19 | 0 / 3 / 19 |
  | DSC, impulses | 3 / 6 / 9 | 0 / 0 / 0 | 7 / 20 / 20 | 0 / 0 / 0 | 0 / 0 / 11 |

  The **noise blanker** changes nothing in plain noise and rescues every decoder from impulses (NAVTEX at +6 dB from 37 % of characters wrong to 2.4 %; DSC from no call to all 20). **IF NR** costs every decoder 3 to 6 dB, as 72.3 expected (its gain per bin changes the tones' levels and the noise the decoders weigh), and with impulses it makes things worse still. So the decoders are offered the **noise blanker only** (`front::with_fields`: `Noise blanker` and `NB level` after the type's own fields), **off by default** (its only cost: the first milliseconds of a transmission starting from silence can be cut while the average catches up); IF NR stays Voice's. The full tables: `examples/cond_bench` prints them (about 80 s in release).
- Tests: the three schemas have the blanker and not NR, off by default; the conditioning in `dsp_settings` and taken live; `for_decoder` drops NR; NAVTEX decodes a message through 40 dB pulses with the blanker and not without (`the_blanker_takes_impulses_out_of_a_message`).
- Next: the other decoders (FAX, Digital, WSJT, DRM, HFDL, ALE) as they move to the front end, each measured likewise; then audio NR for Voice (step 3). (FAX, Digital and DRM: 72.11.)

### 72.9 Step 3, first part: RNNoise audio NR for Voice (0.6.29-b, 2026-12-19)

- `dsp::audio_nr`: **RNNoise** through `nnnoiseless` 0.5 (BSD-3-Clause, pure Rust, its model built in; without default features it brings only `easyfft` and `generic_singleton`, MIT or Apache-2.0). `AudioNr::process` cleans 48 kHz mono audio in place, scaled to 16-bit PCM for the network, in 10 ms frames; as many samples come out as go in, **20 ms late** (960 samples: a frame of buffering and RNNoise's own frame of overlap, measured by correlation in a test); the first frame (its fade-in) comes out as silence. `Kind`: `Off`, `RNNoise` (room for OMLSA-MCRA, NR2 and the neural engines of 72.4).
- The key `anr` (`vfo::front::ANR`, a choice `Off` / `RNNoise`, default Off, a bookmark field; `front::audio_field()`, `front::audio_nr()`), in `KEYS`. Voice adds the field as `Audio NR` after NB and NR, shown on **AM, DSB, USB, LSB and NFM** only: not on CW (RNNoise is trained on speech and takes a steady tone for noise; a CW denoiser is HamNoise's job, 72.4) and not on WFM (stereo broadcast audio). The Voice processor runs it on the chain's audio when the mode is a speech mode and the audio is mono; taken live (an engine already running keeps its state).
- **Cost** (`tools/nr-bench`, now with the third file): 0.7 % of a PC core, **5.4 % of a Pi 3 core** (`uoga3`, `taskset -c 0`), the same in every mode (it runs on the 48 kHz audio).
- **On the real recording** (Shannon VOLMET 13264 USB, `iq_wav_demod` with `COND=anr`; `COND=nr,anr` both): the quietest tenth of 50 ms blocks −20.6 dBFS without, −25.3 with IF NR, **−33.4 with RNNoise**, −43.3 with both; the median −6.1 / −6.4 / −10.6 / −9.9; the loudest tenth −2.9 / −2.7 / −3.9 / −3.9. RNNoise takes the pauses 13 dB down where IF NR took 5; its median falls too (it also lowers the weak parts of speech: whether it is still as readable is for the ear: the four files were made for the user).
- Tests: the kinds; white noise −30.5 → −44.9 dBFS with the sample count kept over odd blocks; a voiced sound (140 Hz pulses through a 700 Hz formant, in syllables) comes out exactly 960 samples late; the schema shows `anr` on the speech modes only; Voice takes it live and the audio blocks keep their length; the VFO block's rows (one more row).
- Next in step 3: OMLSA-MCRA (Brown's `af_nr.h`) and NR2 (WDSP EMNR) as gentler classic choices, then DeepFilterNet3 behind a cargo feature, measured on a Pi 4 and a PC.

### 72.10 Step 3 done: OMLSA, NR2 and DFN3 (0.6.30-b, 2026-12-19)

The user found RNNoise good and asked for the other three. `Audio NR` is now `Off`, `RNNoise`, `OMLSA`, `NR2` and, in a build with the `dfn3` feature, `DFN3`; the field offers only what the build has (a `DFN3` setting in a build without it is Off). Taken live: another kind starts that engine, the same kind keeps its state.

- **`dsp::stft`**: the streaming STFT the two classic engines share (real FFTs through `realfft`, analysis window, the half spectrum to the caller, synthesis window scaled so the product overlaps to one, overlap-add; `n` samples late; a test: a spectrum left alone gives the input back to 1e-4).
- **OMLSA** (`dsp::omlsa`): SDR++Brown's `omlsa_mcra` (GPL-3.0) written again in floating point. Brown's is fixed point with tables (one of 700 000 gains read from a resource file); the steps and constants are kept: 1024-point frames at 48 kHz, half overlapping, √Hann; MCRA noise (smoothing 0.8125, minimum over 50 frames, 1 for the first 10, speech where `S > 2.25·Smin`); decision-directed a-priori SNR (0.875; 0.03 to 4096); the LSA gain (the table of `logmmse`); Cohen's speech-absence probability from the a-priori SNR smoothed in time, over 3 bins and over a 17-bin Hann, and a frame term against the recent peak; `G = Gh1^p · 0.003^(1−p)`. 21 ms late.
- **NR2** (`dsp::emnr`): WDSP's EMNR (GPL-2.0-or-later) with the defaults WDSP's `RXA.c` and Thetis create it with: 4096-point frames, overlap 4, √Hamming; minimum-statistics noise (Martin; `LambdaD`, U = 8 sub-windows of V = 9 frames, 1.5 s); the gamma gain from WDSP's two 241 × 241 tables (`calculus.c` `GG`, `GGS`, kept as `src/dsp/emnr_gains.bin`, 464 KB of `f32`, read with WDSP's bilinear `getKey`); the artifact-elimination filter. Its post-filter (`post2`, off in WDSP) is not ported. 85 ms late (WDSP's frame).
- **DFN3** (cargo feature `dfn3`): DeepFilterNet3 (MIT / Apache-2.0) through tract, its model built in (8 MB). The crates.io `deep_filter` (0.2.5) predates the tract runtime, so the library comes from its repository pinned to a commit; `tract-core` is held at `=0.21.4` (its lock file's: later 0.21 releases use ndarray 0.16, which its code does not build with). tract's model state is not `Send`, so the model runs on a thread of its own and each 10 ms frame is handed to it and back at once (deterministic, as if inline). Thresholds of DeepFilterNet's own `deep-filter` tool (−15, 35, 35 dB): the library's defaults (−10, 30, 20) zero every frame whose SNR estimate is below −10 dB, which on the Shannon VOLMET was 39 % of the frames. 40 ms late (a hop, the STFT's overlap, two frames of look-ahead).
- **Headroom**: the chain's audio before the volume peaks up to 10 (the AGC's most; 12 % of the Shannon samples above 1), and RNNoise clipped it at its 16-bit scale, DFN3 is trained on ±1. Every engine now sees the audio 18 dB down (× 0.125) and gives it back up. RNNoise on Shannon improved with it (the median −10.6 → −8.9 dBFS, the pauses −33.4 → −39.8).
- **Cost** (`tools/nr-bench`, % of one core, 48 kHz audio, the same in every mode):

  | | RNNoise | OMLSA | NR2 | DFN3 |
  |---|---|---|---|---|
  | Pi 3 (`uoga3`) | 5.4 | 4.0 | 13.5 | 112 |
  | Pi 4 (`uoga4`) | 3.2 | 1.7 | 6.6 | 77 |
  | PC | 0.7 | — | — | about 17 |

  DFN3 does not keep up on a Pi 3 and nearly fills a Pi 4 core (it has a thread of its own); hence a feature, off by default. tract on the Pi wants `asinf`, `acosf`, `sinhf`, `coshf`, `acoshf` of glibc 2.43: `nr-bench` has shims, as for `log10f`.
- **Measured**, `examples/audio_nr_file` (any engine over a 48 kHz WAV; with the clean original, the scale-invariant SNR): DeepFilterNet's own test pair (`assets/noisy_snr0.wav` against `clean_freesound_33711.wav`, real speech in real noise, 6.05 dB in), at the file's level: **DFN3 20.0 dB**, RNNoise 15.3, OMLSA 8.2, NR2 7.8. On the Shannon VOLMET (`iq_wav_demod`, `COND=anr=…`), the quietest tenth / median / loudest tenth of 50 ms blocks: off −20.6 / −6.1 / −2.9 dBFS, RNNoise −39.8 / −8.9 / −3.1, OMLSA −28.4 / −6.8 / −2.9, NR2 −24.6 / −6.5 / −3.0, DFN3 −64.4 / −30.7 / −6.6. The classic two are gentle (speech untouched, the pauses 4 to 8 dB down); RNNoise is strong and keeps the speech; DFN3, best on wideband speech, takes much of HF SSB speech for noise (it was trained on full-band audio): to be judged by ear.
- Tests: the STFT's identity; each engine takes white noise down more than 10 dB with the sample count kept over odd blocks; a voiced sound (a wandering pitch, so the correlation has one peak) comes out exactly `delay()` late, and loud enough (not for DFN3, which takes the buzz for noise); NR2's tables against WDSP's numbers, its minimum-statistics window; the schema; Voice switches engines live. With the feature: `cargo test --release --features dfn3 --lib dsp::audio_nr`.
- Step 4 (HamNoise) waits for its author, as 72.4 says.

### 72.11 The blanker for FAX, Digital and DRM (0.6.32-b, 2026-12-20)

The single-channel decoders left after 72.8 get what RTTY, NAVTEX and DSC got: the noise blanker, off by default, no IF NR (`front::with_fields`, `Conditioning::for_decoder`), its two keys in `dsp_settings` and taken live (`update_settings`), kept in bookmarks.

- **FAX** runs the Voice USB chain, which has had the front end since 0.6.26-b: only the wiring. Its `dsp_settings` was empty (the decoder is the UI's, a ppm step never interrupts the stream); now it is the conditioning keys, which the processor takes without a rebuild.
- **Digital**: its own NCO and channelizer are now a `Front` (the same halving to 8 kHz or more); the channel view reads the front's last block. `dsp_settings` likewise only the conditioning keys.
- **DRM**: `ChannelTo24k` cuts the channel with a `Front` (the same halving to 24 kHz or more), blanks, then resamples to 24 kHz as before. The service and the blanker are taken live, the passes still rebuild.
- Not measured on these three: a FAX or DRM figure needs a recording with impulse noise. The blanker is the one measured in 72.8 (it took NAVTEX's character errors from 37 % to 2.4 % and DSC's calls from 0 to 20 of 20 under impulses, and changed nothing in plain noise), off by default, about 0.5 % of a Pi 3 core.
- Test: impulses on a tone into a Digital VFO; switching the blanker on live takes their power in the channel down 13 dB (not to the threshold: the SDR++ blanker's 2 ms average climbs on an impulse the channel filter has spread). The schema and `dsp_settings` tests of the three types list the two keys.
- Left: the band receivers, WSJT, HFDL and ALE, which take the whole span and split it themselves. A blanker belongs on their wideband input (where an impulse is shortest, before any filter spreads it), at the band's rate (250 kHz to 2 MHz): to be measured on a Pi first. (Done: 72.12.)

### 72.12 The blanker on the band receivers' whole band (0.6.33-b, 2026-12-20)

WSJT, HFDL and ALE take the whole band and split it into their channels themselves, so a channel front end has no place in them. Their blanker runs on the band before the receiver: `vfo::front::BandBlanker` (the same `dsp::blanker::NoiseBlanker`, at the band's rate; on, it blanks a copy of the engine's block; off, the block passes uncopied). The same two fields, off by default, kept in bookmarks; the keys are in `dsp_settings` and taken live: each processor keeps the settings it was built for without them (`front::without_keys`) and rebuilds only when the rest differs (another span, other channels or dials).

- **Cost** (`tools/nr-bench`, the blanker plus the block's copy, % of one core): 250 kHz 2.0 (Pi 3) / 0.6 (Pi 4), 1 MHz 8.0 / 2.4, 2 MHz 16.0 / 4.9. Per VFO: two band VFOs on one band each blank their own copy.
- **Measured first** (`examples/band_nb_bench`: ALE soundings on one channel of a 250 kHz band through the ALE type's processor, blanker off and on, impulses as `cond_bench`'s, 0.2 ms, about 50 dB above the sounding; a strong station is a carrier 30 dB above it 40 kHz away, so the blanker's average is mostly that station):

```
ALE soundings decoded whole of 10, 250 kHz band, SNR in 3 kHz

plain noise
  SNR dB    off     NB
     -12      0      0
      -9      5      5
      -6     10     10
      -3     10     10
       0     10     10

20 impulses a second
  SNR dB    off     NB
     -12      0      0
      -9      4      5
      -6     10     10
      -3     10     10
       0     10     10

100 impulses a second
  SNR dB    off     NB
     -12      0      0
      -9      0      4
      -6      0     10
      -3      4     10
       0      6     10

plain noise, a strong station in the band
  SNR dB    off     NB
     -12      0      0
      -9      4      4
      -6     10     10
      -3     10     10
       0     10     10

20 impulses a second, a strong station in the band
  SNR dB    off     NB
     -12      0      0
      -9      3      3
      -6     10     10
      -3     10     10
       0     10     10

100 impulses a second, a strong station in the band
  SNR dB    off     NB
     -12      0      1
      -9      0      0
      -6      0     10
      -3      4     10
       0      7     10
```

  In plain noise and at 20 impulses a second it changes nothing (ALE's interleaving and triple voting ride out sparse bursts); at 100 a second, a car's ignition, it takes ALE from 0–7 to 10 of 10 soundings from −6 dB up; a strong station in the band does not weaken it. HFDL and WSJT use the same piece and were not measured separately.
- Tests: `BandBlanker` passes the band itself when off and after switching off, cuts impulses when on and leaves the engine's block alone; `without_keys` takes every conditioning key out; ALE takes the blanker and its level live and rebuilds for another span.

## 73. DSD, digital voice, as an external plugin (PLANNED)

- **What**: DMR (both time slots), P25 phase 1 (and 2 later), NXDN, dPMR, D-STAR, YSF; the voices heard, and a list of calls. VHF/UHF, so with a source that covers it (the RSPduo does up to 2 GHz).
- **Fully external**: its own project (e.g. `../DBL-DSD`), built as a ShellSDR plugin (section 47, ABI 1.1) and never shipped with ShellSDR. The reason is the vocoders: the AMBE+2 and IMBE decoding in `mbelib` implements DVSI's codecs, whose patent and licence status differs by country; the user builds and uses it themselves. Base: `dsd-fme` (lwvmobile's DSD fork with mbelib; its licence checked when the work starts) or the original `dsd`.
- **Through the plugin interface as it is**: one channel, 12.5 kHz wide at 48 kHz (`plan`: `rate_hz` 48000, `exact`), the plugin's own FM discriminator (no de-emphasis), `audio: true` (the voice at 48 kHz; DMR's two slots as stereo left/right with ABI 1.1's stereo, or one slot chosen), records for the calls (time, protocol, talkgroup or destination, source ID, slot, colour code / NAC / RAN, encrypted or not, duration) in a `records` tab, a `Live` text tab with the decoder's log, a `Talkgroups` table. ShellSDR keeps the day files, search and watch.
- **Out of process** (47.14) when available: a C decoder fed from the air is where a crash is most likely; until then it runs in process as any plugin.
- Steps: the plugin project with `shellsdr plugin-run` on recordings; then live; nothing changes in ShellSDR unless the plugin asks for it.

## 74. DVB-T (and DVB-T2) as an external plugin (PLANNED; needs ABI additions)

- **What**: receive DVB-T (2k/8k, QPSK to 64-QAM, all code rates and guard intervals), show the signal's parameters (TPS), its quality (MER, BER before and after Viterbi, the constellation) and the services in it (PAT / SDT), and give the MPEG transport stream to a recording and to a video player. DVB-T2 (LDPC/BCH, PLPs, much more work) later.
- **Where it runs**: a PC with the window (`--gui`) or the terminal; not a Pi 3 (8k OFDM, Viterbi and Reed-Solomon at up to about 30 Mbit/s are beyond it). Input: one 8 MHz channel at 64/7 MHz = 9.142857 MS/s (7 MHz and 6 MHz channels scaled). The RSPduo gives that only from one tuner (up to 10 MHz bandwidth, its 8 MHz IF filter), not in dual-tuner mode; other sources (Airspy, RTL-SDR at 2.4 MS/s cannot) per device.
- **Fully external**: its own project (e.g. `../DBL-DVBT`), a plugin as DBL-DAB is (DAB already uses a wide channel through the plugin interface, `tests/plugin_dab.rs`). Candidate code: GNU Radio's `gr-dtv` DVB-T receive blocks and `gr-dvbt2rx` (both GPL-3, C++), ported out of GNU Radio's runtime rather than linking it.
- **What the plugin interface lacks** (an ABI 1.2, fields at the end as 47.21):
  - A **byte-stream output** (`SSDR_FRAME_STREAM`, a stream id and bytes): ShellSDR writes it to a `.ts` file as the native recording, and hands it to a player the user names in the settings (e.g. `mpv -`, started by ShellSDR with the stream on its stdin, or a local UDP/HTTP address the player opens). ShellSDR does not decode video itself; the window may embed a player's output later.
  - A constellation plot already fits (`plot` with `source: plugin`, 47.9).
- **Out of process** (47.14) is a prerequisite in practice: the load (several cores), the size of the code and its crash risk should not take ShellSDR down. So the order is: out-of-process plugins, ABI 1.2, then the plugin.

## 75. The Detector VFO type: finding and naming signals across a span (PLANNED, 2026-12-23)

User request (2026-12-23): commercial SDR programs classify signals, some as an overlay over the whole spectrum, some as a VFO on a narrower band. ShellSDR is to have it too: a `Detector` VFO type with an adjustable span, its CPU cost shown against the span, naming not only the modes our VFO types decode but others (the STANAG family and the like). Free models were looked for first; training our own on synthetic data with noise and fading, and on known recordings, is the fallback.

### 75.1 What was found (2026-12-23)

- **Scholl 2025, 160 shortwave classes** ([arXiv 2504.05455](https://arxiv.org/html/2504.05455v1), Panoradio): the classes wanted, among them Stanag 4197, 4285, 4481 FSK, 4529, 4539, MIL-STD-188-110A (serial, 16-tone A16, 39-tone B39), 2G and 3G ALE, ALE-400, ALIS, Codan (selcall, chirp), Clover II/2000/2500, PACTOR 1 to 4, Link-11 CLEW/SLEW, Link-22, SITOR-A/B, HFDL, DSC, ARQ-E, the CIS modes, VARA, Robust Packet, OTH radar, time stations. A 28-layer CNN, 1.7 M parameters, input complex IQ at 4 kHz, 4096 samples (about 1 s); trained on recordings (sigidwiki, IARUMS R1, own) and generated signals, augmented (±500 Hz, 0–1 % sample rate, −10…+25 dB SNR, impulses, 16 Watterson profiles), 7 500 per class; about 90 % right on real recordings (95 % in the top 3). **Neither weights nor data are published**; the paper is CC BY-NC-ND. The author can be asked (75.8).
- **Panoradio HF** ([page](https://panoradio-sdr.de/radio-signal-classification-dataset/), arXiv 1906.04459): 18 amateur and broadcast modes (CW, PSK31/63, QPSK31, RTTY 45/170, 50/170, 100/850, Olivia ×4, DominoEX, MT63, NAVTEX, USB, LSB, AM, fax), generated, 6 kHz IQ, 2048 samples, Watterson fading. Downloadable (5 GB); **no licence stated**. No military modes.
- **TorchSig** ([GitHub](https://github.com/TorchDSP/torchsig), MIT code): Sig53 / WidebandSig53, generic families (PSK, QAM, FSK, MSK, OFDM, AM, FM) and a wideband detector. The weights' licence is unclear; labels name modulations, not HF systems.
- **arXiv 2206.12967**: training on generated data for 20 types (Stanag 4285, NAVTEX, RTTY, PSK) and its real-world performance: a worked method, no model to take.
- Our own material: `../claude-scratch/samples-110a` (MIL-STD-188-110A recordings, 2026-12-10) and `../claude-scratch/analysis-4539` (STANAG 4539 preamble analysis, Python).

So there is no free model for the utility modes: ShellSDR measures first (75.3, no model at all) and learns later (75.5) on its own data, unless 75.8 gives a licensed one.

### 75.2 The type

- `Detector` (`src/vfo/types/detector.rs`, the service `src/detect/`), a band type as WSJT, HFDL and ALE: its frequency is the span's centre, its **span** 3 kHz to the source's rate (steps 3, 12, 48, 96, 192 kHz, then 0.5, 1, 2 MHz), its own `Dir:` for the day file. No audio of its own (a found signal can be listened to through a VFO made from it, 75.6).
- The settings form shows the **estimated cost** for the span and the signal cap on a Pi 3 (from 75.7's figures), e.g. `span 192 kHz, up to 16 signals: about 9 % of a Pi 3 core`.
- More than one Detector VFO may run (a band each).

### 75.3 Step 1: finding the signals (cheap, grows with the span)

- An averaged power spectrum of the span (the band's FFT, 10–20 Hz bins, 2–5 s averaging, as the waterfall's); the noise floor by a running low percentile per bin region; a signal is a run of bins above it by a threshold (6 dB default), runs closer than a gap merged. Each found signal: centre, −10 dB bandwidth, SNR, first and last seen, duty (on time in the last minute: bursts, keying, ARQ).
- Signals that are steady and known (a carrier, a broadcast station from EiBi, a bookmark) are labelled from that at once and measured less often.
- Each signal under 4 kHz wide is cut out by the band channelizer (`front::Band`, as WSJT/ALE/HFDL) at 4 kHz (8 or 12 kHz for the wide ones) for steps 2 and 3, a few at a time in turn (the cap, default 16), so the cost is bounded whatever the span.

### 75.4 Step 2: measuring each signal (no model)

From 2–10 s of the signal's 4 kHz IQ, as was done by hand on SVO 8424 (52.9):

- **FSK**: the instantaneous frequency's histogram: the number of tones, their spacing (shift), the centre; the **baud** from the spectrum of the tone changes (lines at the symbol rate and its halves); run lengths (data, or only reversals / idle).
- **PSK / QAM**: the lines of the 2nd, 4th and 8th power of the signal (BPSK, QPSK, 8-PSK; none: QAM or noise-like), the symbol rate from the envelope's cyclic line; the carrier offset from the power line.
- **OFDM / multi-tone**: the number and spacing of carriers from a fine spectrum, the cyclic prefix from the autocorrelation at the symbol length (DRM, MIL-STD-188-110A 16/39-tone, Clover, VARA).
- **AM / SSB / CW**: a carrier and symmetric sidebands; one sideband with speech envelope; on-off keying of one tone, its speed in WPM.
- **Frame period**: the autocorrelation of the signal (or its symbols) over 50 ms to 2 s: STANAG 4285 (2400 Bd 8-PSK at 1800 Hz, 256-symbol frame, 106.7 ms), 4529 (1240 Hz wide, 213.3 ms), MIL-STD-188-110A serial (2400 Bd, its 200 ms preamble pattern), 4539 / 110B (`analysis-4539`), HFDL (1800 Hz, 1.8 kBd, 32 s frames), ALE (8-FSK, 125 Bd, 750–2750 Hz).
- **Rules** turn the measurements into a label with a reason: `SITOR-B? FSK 2 tones 170 Hz 100 Bd`, `RTTY 50/450`, `ALE 2G: 8 tones 250 Hz 125 Bd`, `STANAG 4285: 8-PSK 2400 Bd 1800 Hz, frame 106.7 ms`, `idle: FSK 200 Hz, reversals only`, else the measurements alone (`PSK-8, 2400 Bd, 3 kHz`). Rules for every mode our types decode (NAVTEX, DSC, RTTY with its pairs, ALE, HFDL, fax, CW, WSJT, DRM, AM, SSB, MFSK modes, digital voice markers) and for the open military ones (75.4's frame periods).
- **Confirmation by our decoders**: when a rule names a mode we decode, a short trial with that type's receiver (DSC, NAVTEX's SITOR sync, ALE, HFDL, RTTY's pairs) makes it sure (`confirmed`) or drops it to `?`.

### 75.5 Step 3: the model (optional, later)

- A small CNN of Scholl's size (about 1–2 M parameters, IQ at 4 kHz, 1 s), trained on a desktop (PyTorch), exported to ONNX, run in ShellSDR with `tract` (already a dependency for DFN3, 72.10) behind a cargo feature `detect-model`, on its own thread.
- Each signal classified every few seconds in turn, at most N per second (from 75.7's figure), the label shown with its confidence and the top 3; the rules of 75.4 and the decoders' confirmation stay above it.
- **Training data** (in its own project, `../DBL-Detect`, not this repository):
  - Generated: every mode we have a modulator or an exact model for (DSC, NAVTEX/SITOR-B, RTTY pairs, ALE 2G, WSJT, fax, CW, PSK, MFSK/Olivia/MT63, AM, SSB from speech), and the open military specs (STANAG 4285 is unclassified, much of MIL-STD-188-110A/B and 188-141 is public, 4529 and 4539 from their published structure).
  - Recorded: the proprietary and undocumented modes (PACTOR 2–4, Clover, Codan, Link-11, the CIS modes) only from recordings: sigidwiki samples (each sample's licence checked), the user's own baseband recordings (ShellSDR's `Baseband` with ICMT, which carries the frequency and the VFO), public web receivers.
  - Channel: Watterson fading (CCIR 520 profiles), AWGN −10…+25 dB, impulses, ±500 Hz, sample rate ±1 %, AGC and filter skirts.
  - The test set is real recordings only, never generated, kept apart.
- If 75.8 brings a licensed model, it takes this step's place (its classes mapped to ours).

### 75.6 What the user sees

- **Overlay**: each found signal as a labelled box on the spectrum (above the bookmark lines; a label shortened to fit, `?` when unsure), the Detector's span shaded as a VFO's.
- **The Detector view** (the active VFO's panel, as NAVTEX's): a list of signals (frequency, width, SNR, label, confidence, measurements, first / last seen, duty), Detail for one (all its measurements and the reason of its label), filters (labels, new only, our types only).
- **One key to make a VFO** of the type a signal was named (NAVTEX, RTTY with its pair, DSC, ALE, HFDL, WSJT, Voice in AM/USB/LSB/CW) at its frequency; a bookmark from it.
- **Day file** `<profile>_detect_YYYY-MM-DD.ndjson` in the type's `Dir:` (no subfolder): a line when a signal is first found, when its label changes, when it goes; the Report counts labels and lists new signals (spec 61.2's newcomers); a `DETECT` log line and hook for labels the user watches.

### 75.7 Steps and CPU budgets

1. **Finding** (75.3) and the view's list, the overlay: a beta. Budget: the spectrum only, ≤ 2 % of a Pi 3 core at 192 kHz, ≤ 5 % at 2 MHz.
2. **Measuring** (75.4) with the rules and the decoders' confirmation: a beta. Budget: ≤ 0.5 % of a Pi 3 core per signal measured; 16 signals ≤ 8 %.
3. **Measured on the Pi** with `tools/detect-bench` (in `~/cwbench`, as before): the figures go into 75.2's estimate.
4. **The model** (75.5): only after 1–3, and after 75.8's answer. Budget to measure: one 1 s classification on a Pi 3 (expected 0.1–0.5 s with `tract`): N per second from it.

DSQrust: the measuring (75.4) could later be shared as `src/detect/` is (no service), for its recordings.

### 75.8 Asking for the 160-class model (TO DO: the user writes)

The user is to write to the author of the 160-class paper (research@panoradio-sdr.de) asking whether the trained model (or the training data) could be used in ShellSDR, under which licence, and whether it could run as ONNX. A draft: `../claude-scratch/email-scholl-160-classes.md`. The answer decides 75.5.
