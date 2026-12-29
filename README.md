# WIMR · Where Is My RAM?

WIMR (pronounced *Wimmer*) is a native resource monitor for **macOS and Linux**, written in [Blood](https://github.com/anomalyco/blood). Drag back to a spike in power draw, memory use, or CPU or GPU activity to see which apps and processes were active at that moment.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/dark.png">
  <img src="docs/screenshots/light.png" alt="WIMR showing one minute of memory, CPU, GPU and power history above a list of apps sorted by memory use">
</picture>

[macOS light](docs/screenshots/light.png) · [macOS dark](docs/screenshots/dark.png) · [Linux](docs/screenshots/linux.png) · [Process history](docs/screenshots/history.png) · All screenshots use sample data.

## Build and run

WIMR builds with [Blood 0.0.19](https://github.com/anomalyco/blood/releases/tag/v0.0.19). The compiler is pre-alpha. Extract the release for your OS and CPU and keep `blood`, `share` and `std-store` together. Put that directory on `PATH`, extract it under `target/blood-sdk/`, or pass `BLOOD=/absolute/path/to/blood` to Make. Verify with `blood --version` if using `PATH`.

- **macOS:** Apple Silicon, macOS 15 or newer, Xcode Command Line Tools.
- **Linux:** ARM64 or x86-64, Clang 19 or newer on `PATH` as `clang`, Make, pkg-config and GTK 3 development headers. For Debian/Ubuntu use `build-essential clang-19 pkg-config libgtk-3-dev fonts-dejavu-core` and, if needed, `export PATH=/usr/lib/llvm-19/bin:$PATH`. At runtime GTK 3 uses the session's Wayland or X11 backend.

Then run:

```sh
git clone https://github.com/Resplendent-Data/wimr.git
cd wimr
make run
```

`make run` builds and opens `dist/wimr` on Linux or the ad-hoc signed `dist/WIMR.app` on macOS. Use `make app` to build without launching. WIMR is read-only and runs without administrator access. For a quick check without opening a window, run `target/wimr --sample` after building.

On Linux, `make install` installs the executable, desktop launcher and icon under `~/.local`. Make sure `~/.local/bin` is on your desktop session's `PATH`. Packagers can set `PREFIX` and `DESTDIR`.

## Find what's growing

1. Pick **1m**, **5m**, **15m** or **1h**. Sort by **RAM Δ** to find the apps that gained the most memory since the first visible reading. **New** means there was no baseline for that row.
2. Drag a chart or the bottom timeline to move all four readouts and the process list together. Use **←** and **→** to step through samples.
3. Click an app to see its processes, then a process to isolate its history. Search by name or PID with **⌘F** on macOS or **Ctrl+F** on Linux.
4. On supported Macs, sort by **CPU W** to find the apps using the most CPU power. Click a row to see its estimated CPU watts over time. Go back to the overview for total system power.

![WIMR paused at a CPU and GPU spike, with browser processes sorted by memory growth](docs/screenshots/history.png)

In this example, one browser renderer accounts for most of the memory growth. Sorting by **RAM Δ** puts it at the top, even when other processes started out using more RAM.

**Live** pauses the view and **Go live** resumes it. Space toggles when no control is focused. **Esc** clears search, resumes live updates or goes back, in that order.

WIMR samples once per second, even while paused or hidden. The live window refreshes every second in focus and every three seconds when another window has focus. Window updates stop when the system reports the window is hidden.

On macOS, the menu bar shows system-wide CPU and GPU usage, RAM used and power draw (PWR). These readings stay live while you browse history or hide the window. Click the readings to bring WIMR forward.

History stays in memory for the session: every second for five minutes, then one snapshot every ten seconds up to an hour. Snapshots share process names and paths. Pausing keeps the displayed history and collects a separate rolling hour until you resume. Short peaks between older snapshots may be missed. Quitting clears history.

## Reading the counters

- **Grouping:** **Grouped** combines processes by executable name on Linux, or by outer `.app` bundle on macOS with executable name as a fallback. **By PID** lists them individually.
- **Memory:** Sizes use powers of 1024. Shared memory and kernel accounting mean rows may not add up to system use.
- **CPU:** The top-level percentage covers all cores. In the table and app details, 100% means one fully busy core. Rates need two samples.
- **GPU:** Driver support varies. `—` means no reading was available. Groups sum available counters. Work can overlap, so process percentages can exceed 100% and do not partition device utilization.
- **Power:** The large number shows watts at the selected time. **Average** and **Peak** cover the visible time range. **System** shows the machine's draw, which can differ from a meter at the wall. **CPU est.** shows CPU power for the selected app or PID. It excludes GPU, display and other shared power, so rows won't add up to the system total. `—` means no reading was available.
- **Battery:** The battery indicator shows charge percentage and approximate time left or time to full. WIMR divides remaining energy or the energy needed to fill the battery by the current discharge or net charging rate. Estimates change with workload, battery health and charging taper. At full charge, the indicator estimates unplugged runtime at the current system load when available. If the battery is idle or data is missing, WIMR shows the available status. Scrubbing shows the estimate at the selected time.
- **History:** Graphs scale independently. Averages are time-weighted across continuous readings. Gaps indicate missing data. The PID count includes a separate count of unavailable processes when known.

### Linux

- WIMR reads `/proc/stat`, `/proc/meminfo` and individual process stats. Used RAM is `MemTotal − MemAvailable`. Process rows show resident memory (RSS), which can count the same shared pages multiple times. The footer shows the 10-second average of time when at least one task stalled on memory, if the kernel reports it.
- The GPU panel uses the first DRM card exposing `gpu_busy_percent`, or the first NVIDIA GPU through the installed NVML driver library. VRAM appears when the driver reports it.
- Power uses a system-labeled `hwmon` sensor if available. Otherwise, **Battery** shows discharge from system batteries using `power_now` or current × voltage. Charging and idle batteries alone provide no draw reading. Battery time uses `power_supply` energy or charge counters. Linux keeps the machine reading in app views because these sensors don't report per-process energy.
- Process GPU usage comes from accessible [DRM client engine times](https://docs.kernel.org/gpu/drm-usage-stats.html) in `/proc/<pid>/fdinfo`. Newly opened handles can take a few seconds to appear. When device utilization is unavailable, **DRM estimate** shows the busiest engine's observed utilization across visible clients. Permissions and driver support can limit coverage even when the system GPU reading works.

### macOS

- The system memory estimate combines non-purgeable internal pages, wired pages and compressed storage. Rows use physical footprint. `~` marks totals that include restricted processes. Every ten seconds WIMR reads PID, resident memory (RSS) and cumulative CPU time in one `/bin/ps` scan. For restricted processes it holds the latest RSS and interval-average CPU between scans, checking PID and start time every second. Short-lived restricted processes can be missed. Direct counters still update every second.
- Device, renderer and tiler utilization come from the first IOKit `IOAccelerator`. Rows show elapsed GPU time from each client's `AppUsage` counters per sampling interval.
- Power uses the AppleSMC `PSTR` system sensor on supported Macs. The fallback is `PowerTelemetryData.SystemLoad` from `AppleSmartBattery`, which can update more slowly. Both measure system load separately from battery charging and work without `sudo`.
- **CPU W** uses the change in `ri_energy_nj` from `proc_pid_rusage` divided by elapsed time. Groups sum the processes with available readings. Restricted processes and new PIDs without a baseline show `—`. Macs without process energy counters keep the system reading in app views.
- Battery estimates use `AppleSmartBattery` capacity, voltage and current. WIMR can use system draw while discharging or fall back to a valid time estimate from macOS.

## Development

The [Blood code](blood/) handles the event loop, counter deltas, aggregation, history, search, sorting, layout, charts and controls. Its [FFI service](blood/host.blood) exchanges flat records and drawing commands with the [native adapters](blood/native/). Both platforms render on the CPU. On macOS, the Objective-C adapter reads counters through Mach, IOKit and libproc and draws into an IOSurface for AppKit to display. On Linux, the C adapter uses procfs, sysfs, optional NVML and GTK/Cairo/Pango.

- `make test` runs Blood check, tests, lint, a release build and a live counter check. macOS also checks changing frames, cached gradients, resizing and hiding on the AppKit layer. Linux runs native fixtures for procfs, DRM and power sensors.
- `make screenshots` renders the current platform's README images at 2× using [synthetic readings](blood/preview.blood). No live process names are included.
- Run Blood commands inside `blood/`. On Linux, run `make blood/lib/libwimr.a` from the repository root first to build the GTK adapter with the distribution's include paths.
