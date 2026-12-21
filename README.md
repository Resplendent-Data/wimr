# WIMR · Where Is My RAM?

WIMR (pronounced *Wimmer*) is a native macOS resource monitor. Drag back to a spike in memory, CPU or GPU usage and see which apps and processes were active at that moment.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/dark.png">
  <img src="docs/screenshots/light.png" alt="WIMR showing one minute of memory, CPU and GPU history above a list of apps sorted by memory use">
</picture>

[Light mode](docs/screenshots/light.png) · [Dark mode](docs/screenshots/dark.png) · [Process history](docs/screenshots/history.png) · All screenshots use sample data.

## Build and run

On a Mac with [Rust stable](https://rustup.rs/) and Xcode Command Line Tools:

```sh
git clone https://github.com/Resplendent-Data/wimr.git
cd wimr
make run
```

`make run` builds, ad-hoc signs and opens `dist/WIMR.app`. Use `make app` to build without launching. The first build downloads dependencies. WIMR is read-only and runs without administrator access.

## Find what's growing

1. Pick **1m**, **5m**, **15m** or **1h**. Sort by **RAM Δ** to find the apps that gained the most memory since the first visible reading. **New** means there was no baseline for that row.
2. Drag a chart or the bottom timeline to move all three readouts and the process list together. Use **←** and **→** to step through samples.
3. Click an app to see its processes, then a process to isolate its history. **⌘F** searches by name or PID.

![WIMR paused at a CPU and GPU spike, with browser processes sorted by memory growth](docs/screenshots/history.png)

In this example, one browser renderer accounts for most of the memory growth. Sorting by **RAM Δ** puts it at the top, even when other processes started out using more RAM.

**Live** pauses the view and **Go live** resumes it. Space toggles when no control is focused. **Esc** clears search, resumes live updates or goes back, in that order.

Sampling continues once per second while paused. History stays in memory for the session: every second for five minutes, then one snapshot every ten seconds up to an hour. Short peaks between older snapshots may be missed. Quitting clears history.

## Reading the counters

- **Grouping:** **Grouped** combines processes by outer `.app` bundle, falling back to executable name. **By PID** lists them individually.
- **Memory:** The system estimate combines non-purgeable internal pages, wired pages and compressed storage. Rows use physical footprint. For restricted processes WIMR calls `/bin/ps` with just those PIDs; `~` marks totals that include resident memory (RSS). Shared memory and kernel accounting mean rows may not add up to system use. Sizes use powers of 1024.
- **CPU:** The top-level percentage covers all cores. In the table and app details, 100% means one fully busy core. Rates need two samples.
- **GPU:** Device, renderer and tiler utilization come from the first IOKit `IOAccelerator`. Rows show elapsed GPU time reported by each client's `AppUsage` counters per sampling interval. Clients can overlap and driver support varies; these percentages can exceed 100% and do not partition device utilization. `—` means no reading was available. Groups sum available counters.
- **History:** Graphs scale independently. App averages are time-weighted across continuous readings. Gaps indicate missing data. Hover the PID count for the number of unavailable processes.

## Development

Rust handles sampling, history and the interface. [Rune](https://github.com/anomalyco/rune) provides the native window and CPU renderer. A small Objective-C bridge reads IOKit counters and loads app icons.

- `make test` runs formatting checks, Clippy and the tests, including a live counter check.
- `make screenshots` renders the README images at 2× using Rune's `tooling` feature. The scenes use fixed readings and load app icons from macOS. Icons may differ depending on what is installed.
