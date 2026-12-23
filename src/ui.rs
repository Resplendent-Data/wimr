use crate::{
    charts::{self, Series},
    model::{Battery, BatteryState, System},
    sampler::clock,
    state::{Metric, Row, Scope, Sort, State},
    tactile::{Skin, button, inset, rgb},
};
use rune::{
    ChromeInsets, Color, Cursor, Cx, El, GrowthSpec, LineCap, ScrollSpec, Shape, TextStyle, Tx,
    canvas, col, el, row, text, text_input,
};

pub const TITLE_HEIGHT: f32 = 58.;
const ROW: f32 = 40.;
const SIDE: f32 = 16.;
const GUTTER: f32 = 12.;
const GAP: f32 = 10.;

const SEARCH: &str = "M17 10a7 7 0 1 1-14 0 7 7 0 0 1 14 0 M15 15L21 21";
const CLOSE: &str = "M6 6L18 18M6 18L18 6";
const RIGHT: &str = "M9 5L16 12L9 19";
const BACK: &str = "M15 5L8 12L15 19";
const CLOCK: &str = "M3 12a9 9 0 1 0 3-6.7L3 8 M3 3V8H8 M12 7V12L15 14";
const CPU: &str =
    "M5 5H19V19H5ZM9 9H15V15H9ZM9 2V5M15 2V5M9 19V22M15 19V22M2 9H5M2 15H5M19 9H22M19 15H22";
const MEMORY: &str =
    "M2 6H22V16H2ZM5 16V19M9 16V19M15 16V19M19 16V19M6 10V12M10 10V12M14 10V12M18 10V12";
const GPU: &str = "M12 2L22 7.5L12 13L2 7.5ZM2 12L12 17.5L22 12M2 16.5L12 22L22 16.5";
const POWER: &str = "M14 2L4 14H11L10 22L20 10H13L14 2Z";
#[cfg(target_os = "macos")]
const TERMINAL: &str =
    "M5 3H19Q22 3 22 6V18Q22 21 19 21H5Q2 21 2 18V6Q2 3 5 3ZM7 8L11 12L7 16M13 16H17";
const UP: &str = "M12 20V4M5 11L12 4L19 11";
const DOWN: &str = "M12 4V20M5 13L12 20L19 13";

fn icon(svg: &str, size: f32, color: Color) -> El {
    canvas(
        Shape::new()
            .stroke_svg(svg, 1.8, LineCap::Round, color)
            .view_box(24., 24.),
    )
    .size(size, size)
    .a11y_hidden()
}

fn logo(t: Skin) -> El {
    let mark = Shape::new()
        .stroke_svg(
            "M2 3L7 16L12 3L17 16L22 3",
            3.6,
            LineCap::Round,
            rgb(0x522fa2),
        )
        .stroke_svg(
            "M2 2L7 15L12 2L17 15L22 2",
            3.6,
            LineCap::Round,
            rgb(0xbe9aff),
        );
    t.display(el().center().size(30., 30.), 8.)
        .child(canvas(mark.view_box(24., 18.)).size(20., 15.))
}

fn label(t: impl AsRef<str>, size: f32, weight: f32, color: Color) -> El {
    text(t.as_ref())
        .font(TextStyle::new(size, weight).features("'tnum' 1"))
        .color(color)
}

fn heading(title: &str, size: f32, color: Color) -> El {
    let style = TextStyle::new(size, 700.);
    #[cfg(target_os = "macos")]
    let style = style.family(rune::Family::Named("Avenir Next"));
    text(title).font(style).color(color)
}
fn space() -> El {
    el().grow(1.)
}

fn memory(mb: f32) -> String {
    if mb >= 1024. {
        format!("{:.2} GB", mb / 1024.)
    } else if mb >= 1. {
        format!("{mb:.1} MB")
    } else {
        format!("{:.0} KB", mb * 1024.)
    }
}
fn gb(mb: f32) -> String {
    format!("{:.1} GB", mb / 1024.)
}
fn pct(value: Option<f32>) -> String {
    value.map_or_else(|| "—".into(), |v| format!("{v:.1}%"))
}
#[cfg(target_os = "linux")]
fn app_icon(_: &State, scope: &Scope, t: Skin) -> El {
    let initial = scope
        .name()
        .chars()
        .find(|c| c.is_alphanumeric())
        .unwrap_or('?');
    let tint = t.series(Metric::ALL[initial as usize % 3]);
    el().size(25., 25.).center().child(
        el().size(22., 22.)
            .center()
            .radius(6.)
            .fill(tint.alpha(0.16))
            .border(1., tint.alpha(0.3))
            .child(heading(
                &initial.to_ascii_uppercase().to_string(),
                12.,
                t.ink,
            )),
    )
}

#[cfg(target_os = "macos")]
fn app_icon(s: &State, scope: &Scope, t: Skin) -> El {
    if let Some(path) = scope.process.bundle.as_deref() {
        let mut cache = s.icons.borrow_mut();
        if cache.len() > 256 {
            cache.clear();
        }
        if !cache.contains_key(path) {
            cache.insert(path.to_owned(), crate::sampler::icon(path));
        }
        if let Some(Some(pixels)) = cache.get(path) {
            return el().size(25., 25.).pixels(pixels);
        }
    }
    el().size(25., 25.).center().child(
        el().size(21., 21.)
            .radius(6.)
            .fill(t.track)
            .center()
            .child(icon(TERMINAL, 15., t.dim)),
    )
}

fn duration(minutes: u32) -> String {
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m}m"),
        (h, 0) => format!("{h}h"),
        (h, m) => format!("{h}h {m:02}m"),
    }
}

fn battery_indicator(b: Battery, system: &System, t: Skin) -> El {
    use BatteryState::*;
    let mut status = match (b.state, b.minutes) {
        (Charging, Some(m)) => format!("~{} to full", duration(m)),
        (Discharging, Some(m)) => format!("~{} left", duration(m)),
        (Charging, _) => "Charging".into(),
        (Discharging, _) => "On battery".into(),
        (Full, _) => "Full".into(),
        (Idle, _) => "Not charging".into(),
    };
    let tint = match b.state {
        Discharging if b.percent <= 15 => rgb(0xff926c),
        Charging | Full => Metric::Gpu.lit(),
        _ => Metric::Power.lit(),
    };
    let mut help = match b.watts {
        Some(w) => format!(
            "{w:.1} W {} the battery. Time varies with load and charging speed.",
            if b.state == Charging { "into" } else { "from" }
        ),
        None => "Battery status reported by the system.".into(),
    };
    if b.state != Discharging
        && let Some(minutes) = b
            .remaining_wh
            .zip(system.watts)
            .and_then(|(wh, w)| Battery::duration(wh, w))
    {
        if b.state == Full {
            status = format!("Full · ~{} unplugged", duration(minutes));
        }
        help.push_str(&format!(
            " About {} on battery at the current system draw.",
            duration(minutes)
        ));
    }
    let gauge = row()
        .center_y()
        .gap(1.)
        .child(
            el().size(20., 11.)
                .border(1., tint)
                .radius(3.)
                .padding(2.)
                .child(
                    el().h_full()
                        .w_frac(b.percent as f32 / 100.)
                        .radius(1.)
                        .fill(tint),
                ),
        )
        .child(el().size(2., 5.).radius(1.).fill(tint));
    t.display(row().key("battery").h(28.).px(10.).center_y().gap(7.), 7.)
        .child(gauge)
        .child(label(format!("{}%", b.percent), 12., 650., tint))
        .child(label(status, 12., 540., rgb(0xe0e0ef)))
        .help(help)
}

fn with_battery(bar: El, s: &State, t: Skin) -> El {
    if let Some(system) = s.current().map(|s| &s.system)
        && let Some(battery) = system.battery
    {
        bar.child(battery_indicator(battery, system, t))
    } else {
        bar
    }
}

fn titlebar(s: &State, insets: ChromeInsets, t: Skin, compact_scope: bool) -> El {
    let mut title = row()
        .key("titlebar")
        .h(TITLE_HEIGHT)
        .center_y()
        .gap(10.)
        // Follow the traffic lights immediately, including on exit from full screen.
        .instant_changes()
        .pl(insets.leading + SIDE)
        .pr(insets.trailing + SIDE)
        .window_drag();
    if let Some(scope) = s.stack.last() {
        let mut identity = row()
            .key("scope")
            .grow(1.)
            .min_w(0.)
            .center_y()
            .gap(10.)
            .child(
                t.key(button("back", "Back"), false, 2.)
                    .size(30., 30.)
                    .child(icon(BACK, 16., t.ink))
                    .on_press(State::back),
            )
            .child(app_icon(s, scope, t).key("scope-icon"))
            .child(
                heading(scope.name(), 15., t.ink)
                    .truncate()
                    .min_w(0.)
                    .help(scope.name())
                    .key("scope-name"),
            );
        if !scope.grouped {
            identity = identity.child(
                label(format!("PID {}", scope.process.pid), 12., 500., t.dim).key("scope-pid"),
            );
        }
        title = title.child(identity);
    } else {
        title = title
            .child(logo(t).key("logo"))
            .child(space().key("spacer"));
    }
    if !compact_scope {
        title = with_battery(title, s, t);
    }
    let mut ranges = t.tabs("ranges");
    for (seconds, name) in [(60, "1m"), (300, "5m"), (900, "15m"), (3600, "1h")] {
        let active = s.seconds == seconds;
        ranges = ranges.child(
            t.tab(&format!("range-{name}"), name, active)
                .w(44.)
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    let time = s.selected.map(|i| s.samples[i].time);
                    s.seconds = seconds;
                    s.refresh(time);
                    tx.instant();
                }),
        );
    }
    let live = s.selected.is_none();
    let play = if live {
        "M8 5V19M16 5V19"
    } else {
        "M6 4L19 12L6 20Z"
    };
    let status = if live { "Live" } else { "Go live" };
    if !live {
        let gold = rgb(0xfac951);
        title = title.child(
            t.display(row().key("time").h(28.).px(9.).center_y().gap(6.), 7.)
                .child(icon(CLOCK, 14., gold))
                .child(label(clock(s.current().unwrap().time), 13., 620., gold)),
        );
    }
    title.child(ranges).child(
        t.key(
            button("live", if live { "Pause view" } else { "Return to live" }),
            true,
            2.,
        )
        .h(32.)
        .w(91.)
        .gap(7.)
        .help("Freeze the display while collection continues. Space to toggle.")
        .child(
            el().size(7., 7.)
                .radius(4.)
                .fill(if live { rgb(0x8dffda) } else { rgb(0xfac951) })
                .shadow(0., 6., Color::WHITE.alpha(0.35)),
        )
        .child(label(status, 12.5, 650., Color::WHITE).text_shadow(
            0.,
            -1.,
            0.,
            Color::BLACK.alpha(0.22),
        ))
        .child(icon(play, 14., Color::WHITE))
        .on_press(State::toggle_live),
    )
}

fn summary(s: &State, metric: Metric, width: f32, t: Skin) -> El {
    let sample = s.current().unwrap();
    let system = &sample.system;
    let scope = s
        .stack
        .last()
        .filter(|_| metric != Metric::Power || system.app_power);
    let app_power = metric == Metric::Power && scope.is_some();
    let compact = width < 225.;
    let value = metric.reading(sample, scope);
    let series = Series::new(s, metric, scope);
    let (glyph, suffix, big) = match (metric, value) {
        (Metric::Memory, Some(mb)) if mb >= 1024. => (MEMORY, "GB", format!("{:.1}", mb / 1024.)),
        (Metric::Memory, Some(mb)) => (MEMORY, "MB", format!("{mb:.1}")),
        (Metric::Memory, None) => (MEMORY, "", "—".into()),
        (Metric::Power, Some(w)) if app_power && w < 1. => {
            (POWER, "mW", format!("{:.0}", w * 1000.))
        }
        (Metric::Power, Some(w)) => (POWER, "W", format!("{w:.1}")),
        (Metric::Power, None) => (POWER, "", "—".into()),
        _ => (
            if metric == Metric::Cpu { CPU } else { GPU },
            if value.is_some() { "%" } else { "" },
            value.map_or_else(|| "—".into(), |v| format!("{v:.1}")),
        ),
    };
    let details = match (metric, scope) {
        (Metric::Power, _) | (_, Some(_)) => {
            let format = |v: Option<f32>| {
                if metric == Metric::Memory {
                    v.map_or("—".into(), memory)
                } else if metric == Metric::Power {
                    v.map_or("—".into(), |w| {
                        if app_power && w < 1. {
                            format!("{:.0} mW", w * 1000.)
                        } else {
                            format!("{w:.1} W")
                        }
                    })
                } else {
                    pct(v)
                }
            };
            [
                ("Average", format(series.mean)),
                ("Peak", format(series.peak)),
            ]
        }
        #[cfg(target_os = "macos")]
        (Metric::Memory, None) => [
            ("Wired", gb(system.details.wired)),
            ("Compressed", gb(system.details.compressed)),
        ],
        #[cfg(target_os = "linux")]
        (Metric::Memory, None) => [
            ("Available", gb(system.details.available)),
            ("Cached", gb(system.details.cached)),
        ],
        (Metric::Cpu, None) => [("User", pct(system.user)), ("System", pct(system.system))],
        #[cfg(target_os = "macos")]
        (Metric::Gpu, None) => [
            ("Renderer", pct(system.details.renderer)),
            ("Tiler", pct(system.details.tiler)),
        ],
        #[cfg(target_os = "linux")]
        (Metric::Gpu, None) => [
            (
                "VRAM used",
                system.details.vram_used.map_or("—".into(), memory),
            ),
            (
                "VRAM total",
                system.details.vram_total.map_or("—".into(), memory),
            ),
        ],
    };
    let glass_ink = rgb(0xf2f2fb);
    let glass_dim = rgb(0xbdbdd9);
    let mut heading = row()
        .center_y()
        .gap(7.)
        .child(icon(glyph, 18., metric.lit()))
        .child(
            text(metric.name().to_uppercase())
                .font(TextStyle::new(11., 720.).tracking(1.))
                .color(glass_ink),
        )
        .child(space());
    if let Some(scope) = scope.filter(|_| metric != Metric::Power) {
        if metric != Metric::Gpu
            && sample
                .group(scope.process.group_key())
                .iter()
                .any(|r| r.process.rss && (scope.grouped || r.process.pid == scope.process.pid))
        {
            let note = if metric == Metric::Memory {
                "Includes RSS · 10s"
            } else {
                "Includes 10s avg"
            };
            heading = heading
                .child(label(if compact { "10s" } else { note }, 11.5, 480., glass_dim).help(note));
        }
    } else {
        let extra = match metric {
            Metric::Power if app_power => {
                heading = heading.help(CPU_POWER_HELP);
                "CPU est.".into()
            }
            #[cfg(target_os = "linux")]
            Metric::Power if system.details.battery_draw => {
                heading = heading.help("Battery discharge in watts. Unavailable while charging.");
                "Battery".into()
            }
            Metric::Power => {
                heading = heading.help("Whole-system power draw in watts. A dash means no sensor reading is available.");
                "System".into()
            }
            Metric::Memory if compact => format!("{:.0} GB", s.machine.memory_mb / 1024.),
            Metric::Memory => format!("{:.0} GB total", s.machine.memory_mb / 1024.),
            Metric::Cpu => format!("{} cores", s.machine.cores),
            #[cfg(target_os = "macos")]
            Metric::Gpu => system
                .details
                .gpu_cores
                .map_or_else(String::new, |n| format!("{n} cores")),
            #[cfg(target_os = "linux")]
            Metric::Gpu => system.details.gpu_source.unwrap_or("Unavailable").into(),
        };
        heading = heading.child(label(extra, 11.5, 500., glass_dim).min_w(0.).truncate());
    }
    let mut stats = row().center_y();
    for (i, (name, value)) in details.into_iter().enumerate() {
        if i == 1 {
            stats = stats.child(t.divider().h(28.));
        }
        let name = match (compact, name) {
            (true, "Compressed") => "Comp.",
            (true, "VRAM used") => "Used",
            (true, "VRAM total") => "Total",
            _ => name,
        };
        stats = stats.child(
            col().grow(1.).center().gap(4.).child(t.legend(name)).child(
                t.display(
                    el().h(23.)
                        .min_w(if compact { 64. } else { 76. })
                        .px(if compact { 3. } else { 7. })
                        .center(),
                    6.,
                )
                .child(label(
                    value,
                    if compact { 11.5 } else { 13. },
                    650.,
                    metric.lit(),
                )),
            ),
        );
    }
    let display = t
        .display(col().px(13.).pt(12.).pb(9.).gap(4.), 12.)
        .child(heading)
        .child(
            row()
                .h(39.)
                .center_y()
                .gap(if matches!(metric, Metric::Memory | Metric::Power) {
                    6.
                } else {
                    2.
                })
                .child(label(big, if compact { 29. } else { 35. }, 640., glass_ink))
                .child(label(suffix, 18., 560., metric.lit()).mt(9.)),
        )
        .child(charts::chart(&series, metric, s.selected, width - 46.));
    t.bezel()
        .key(format!("card-{}", metric.name()))
        .grow(1.)
        .min_w(0.)
        .padding(10.)
        .gap(9.)
        .child(display)
        .child(stats)
}

fn search(s: &State, t: Skin) -> El {
    let mut field = t
        .well(row(), 10.)
        .key("search-field")
        .h(34.)
        .w(222.)
        .center_y()
        .px(9.)
        .gap(6.)
        .fill(if s.search.focused {
            t.surface
        } else {
            rgb(if t.dark { 0x101021 } else { 0xf5f5f9 })
        })
        .border(
            1.,
            if s.search.focused {
                t.accent
            } else {
                Color::TRANSPARENT
            },
        )
        .child(icon(SEARCH, 15., t.dim))
        .child(
            text_input(&s.search, TextStyle::new(13., 420.))
                .key("search")
                .grow(1.)
                .min_w(0.)
                .single_line()
                .color(t.ink)
                .label("Search name or PID")
                .placeholder("Search name or PID", t.hint)
                .caret(t.accent, t.primary.alpha(0.24))
                .on_edit(|s: &mut State| &mut s.search)
                .on_input_change(State::reset_list),
        );
    field = if s.search.text.is_empty() {
        field.child(
            t.key(el().h(19.).px(5.).radius(5.).center(), false, 1.)
                .child(t.engraved(label(
                    if cfg!(target_os = "linux") {
                        "Ctrl F"
                    } else {
                        "⌘F"
                    },
                    11.,
                    550.,
                    t.dim,
                ))),
        )
    } else {
        field.child(
            t.key(button("clear", "Clear search"), false, 1.)
                .size(19., 19.)
                .child(icon(CLOSE, 13., t.dim))
                .on_press(|s: &mut State, tx: &mut Tx| {
                    s.search.clear();
                    s.reset_list(tx);
                    tx.focus("search", false);
                }),
        )
    };
    field
}

fn toolbar(s: &State, t: Skin, compact_scope: bool) -> El {
    let mut bar = row()
        .key("toolbar")
        .h(58.)
        .center_y()
        .gap(10.)
        .px(SIDE)
        .child(heading("Processes", 18., t.ink))
        .child(t.well(el().h(22.).px(8.).center(), 7.).child(label(
            s.rows.len().to_string(),
            12.,
            600.,
            t.dim,
        )))
        .child(space());
    if s.stack.is_empty() {
        let mut modes = t.tabs("mode");
        for (mode, name) in [(true, "Grouped"), (false, "By PID")] {
            let active = s.grouped == mode;
            modes = modes.child(t.tab(name, name, active).px(12.).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    s.grouped = mode;
                    s.reset_list(tx);
                },
            ));
        }
        bar = bar.child(modes);
    } else if compact_scope {
        bar = with_battery(bar, s, t);
    }
    bar.child(search(s, t))
}

fn cell(width: f32) -> El {
    row().w(width).center_y().justify_end()
}

#[derive(Copy, Clone)]
struct Columns {
    ram: f32,
    rate: f32,
    history: f32,
    app_power: bool,
}

const CPU_POWER_HELP: &str = "Estimated CPU power from process energy counters. Excludes GPU, display and other shared power. Groups sum available readings. — means unavailable.";

impl Columns {
    fn new(width: f32, app_power: bool) -> Self {
        if width >= 980. {
            Self {
                app_power,
                ram: if app_power && width < 1040. {
                    96.
                } else {
                    188.
                },
                rate: if app_power { 82. } else { 94. },
                history: 135.,
            }
        } else {
            Self {
                app_power,
                ram: 96.,
                rate: if app_power { 67. } else { 76. },
                history: 114.,
            }
        }
    }
}

fn header(s: &State, columns: Columns, t: Skin) -> El {
    let mut header = row()
        .h(32.)
        .px(SIDE)
        .center_y()
        .fill(if t.dark { t.face } else { t.frame })
        .gradient(
            Color::WHITE.alpha(if t.dark { 0.03 } else { 0.35 }),
            Color::BLACK.alpha(0.02),
        )
        .box_shadow(inset(1., 0., t.lip));
    for (name, sort, width, help) in [
        (
            "Name",
            Sort::Name,
            0.,
            "Inspect a row to see its history and individual processes.",
        ),
        (
            if s.groups() { "PIDs" } else { "PID" },
            Sort::Id,
            62.,
            "Process count in grouped view, or process ID.",
        ),
        (
            "Memory",
            Sort::Usage(Metric::Memory),
            columns.ram,
            if cfg!(target_os = "linux") {
                "Resident memory (RSS). Shared pages can count toward multiple processes."
            } else {
                "Physical footprint. ~ includes restricted processes whose RSS and CPU refresh every 10 seconds."
            },
        ),
        (
            "RAM Δ",
            Sort::Growth,
            100.,
            "Memory change since the first sample on the chart. New means no starting reading was available.",
        ),
        (
            "CPU",
            Sort::Usage(Metric::Cpu),
            columns.rate,
            "100% is one fully busy core. Multiple cores can exceed 100%.",
        ),
        (
            "GPU",
            Sort::Usage(Metric::Gpu),
            columns.rate,
            "Reported GPU time per second. Work may overlap. A dash means no counter is available.",
        ),
        (
            "CPU W",
            Sort::Usage(Metric::Power),
            columns.rate,
            CPU_POWER_HELP,
        ),
    ] {
        if sort == Sort::Usage(Metric::Power) && !columns.app_power {
            continue;
        }
        let active = sort == s.sort;
        let color = if active { t.accent } else { t.dim };
        let mut item = if width == 0. {
            row().grow(1.).center_y()
        } else {
            cell(width)
        };
        item = item
            .key(format!("sort-{name}"))
            .h_full()
            .gap(4.)
            .role("button")
            .label(format!("Sort by {name}"))
            .focusable(true)
            .help(help)
            .hover_fill(t.hover)
            .press_offset(0., 1.)
            .on_press(move |s: &mut State, tx: &mut Tx| s.sort_by(sort, tx))
            .child(t.engraved(label(name, 12., if active { 680. } else { 560. }, color)));
        if active {
            item = item.child(icon(if s.descending { DOWN } else { UP }, 13., color));
        }
        header = header.child(item);
    }
    header
        .child(cell(columns.history).child(t.engraved(label(
            if s.trend == Metric::Power {
                "CPU W history".into()
            } else {
                format!("{} history", s.trend.name())
            },
            12.,
            550.,
            t.dim,
        ))))
        .child(el().w(32.))
}

fn process_row(s: &State, index: usize, columns: Columns, t: Skin) -> El {
    let Row {
        scope,
        id,
        usage,
        rss,
        growth,
    } = &s.rows[index];
    let ram = format!("{}{}", if *rss { "~" } else { "" }, memory(usage.mb));
    let mut name = row()
        .grow(1.)
        .min_w(0.)
        .center_y()
        .gap(10.)
        .child(app_icon(s, scope, t))
        .child(
            label(scope.name(), 13.5, 530., t.ink)
                .truncate()
                .help(scope.name()),
        );
    if *rss {
        name = name.help(
            "~ includes restricted processes. Their RSS and average CPU refresh every 10 seconds.",
        );
    }
    let mut ram_cell = cell(columns.ram);
    if columns.ram > 96. {
        let bar = t.well(el().size(74., 7.).padding(1.), 4.).child(
            el().size((72. * usage.mb / s.max_mb.max(1.)).clamp(0., 72.), 5.)
                .radius(3.)
                .fill(t.primary)
                .gradient(Color::WHITE.alpha(0.24), Color::BLACK.alpha(0.09))
                .shadow(1., 1., t.primary.alpha(0.3)),
        );
        ram_cell = ram_cell.child(bar);
    }
    let (change, tint) = match growth {
        None => ("New".into(), t.hint),
        Some(n) if n.abs() < 0.05 => ("0 MB".into(), t.hint),
        Some(n) => (
            format!("{}{}", if *n > 0. { "+" } else { "−" }, memory(n.abs())),
            if *n >= 100. { t.gold } else { t.dim },
        ),
    };
    let mut item = row()
        .grow(1.)
        .px(SIDE)
        .center_y()
        .child(name)
        .child(cell(62.).child(label(id.to_string(), 12.5, 460., t.dim)))
        .child(ram_cell.child(cell(96.).child(label(ram, 13., 560., t.ink))))
        .child(cell(100.).child(label(change, 12., 450., tint)))
        .child(cell(columns.rate).child(label(
            pct(usage.cpu),
            13.,
            460.,
            if usage.cpu.is_some() { t.ink } else { t.hint },
        )))
        .child(cell(columns.rate).child(label(
            pct(usage.gpu),
            13.,
            460.,
            if usage.gpu.is_some() { t.ink } else { t.hint },
        )));
    if columns.app_power {
        let value = match usage.cpu_watts {
            None => "—".into(),
            Some(w) if w > 0. && w < 0.01 => "<0.01".into(),
            Some(w) => format!("{w:.2}"),
        };
        item = item.child(cell(columns.rate).child(label(
            value,
            13.,
            500.,
            if usage.cpu_watts.is_some() {
                t.ink
            } else {
                t.hint
            },
        )));
    }
    item = item.child(cell(columns.history).child(charts::sparkline(s, scope, t)));
    if s.stack.last().is_none_or(|sc| sc.grouped) {
        let target = scope.clone();
        item = item
            .child(cell(32.).child(icon(RIGHT, 13., t.hint)))
            .role("button")
            .focusable(true)
            .hover_fill(t.hover)
            .press_fill(t.track)
            .on_press(move |s: &mut State, tx: &mut Tx| s.inspect(target.clone(), tx));
    } else {
        item = item.child(el().w(32.));
    }
    col()
        .key(format!("row-{}", scope.process.pid))
        .h(ROW)
        .w_full()
        .child(item)
        .child(el().h(1.).mx(SIDE).fill(t.ink.alpha(0.075)))
}

fn table(s: &State, columns: Columns, t: Skin) -> El {
    if s.rows.is_empty() {
        let message = if !s.search.text.trim().is_empty() {
            "No matching processes"
        } else {
            "No processes at this time"
        };
        return el()
            .key("empty")
            .grow(1.)
            .center()
            .child(label(message, 14., 480., t.dim));
    }
    col()
        .key("processes")
        .grow(1.)
        .min_h(0.)
        .scroll(ScrollSpec::default())
        .child(
            col()
                .key("rows")
                .growth(GrowthSpec::default())
                .no_scroll_anchor()
                .virtual_rows(
                    s.rows.len(),
                    ROW,
                    |s: &State, i| format!("pid-{}", s.rows[i].scope.process.pid).into(),
                    move |s, i| process_row(s, i, columns, t),
                ),
        )
}

fn timeline(s: &State, t: Skin) -> El {
    let (start, end) = s.range();
    let time = s.current().unwrap().time;
    let frac = if end > start {
        (time - start) as f32 / (end - start) as f32
    } else {
        1.
    };
    let thumb = t
        .key(row().size(16., 18.).center().radius(4.).gap(2.), false, 2.)
        .absolute_frac(frac, 0.5)
        .ml(-8.)
        .mt(-10.)
        .child(t.divider().h(9.))
        .child(t.divider().h(9.));
    let track = t
        .well(el().grow(1.).h(7.), 4.)
        .child(
            el().h_full()
                .w_frac(frac)
                .radius(4.)
                .fill(t.primary)
                .gradient(Color::WHITE.alpha(0.22), Color::BLACK.alpha(0.08)),
        )
        .child(thumb);
    row()
        .grow(1.)
        .gap(10.)
        .center_y()
        .mx(10.)
        .child(t.engraved(label(clock(start), 11.5, 560., t.dim)))
        .child(
            row()
                .key("timeline")
                .grow(1.)
                .min_w(60.)
                .h(28.)
                .px(8.)
                .center_y()
                .role("slider")
                .label("History")
                .range_value(
                    s.selected.unwrap_or(s.samples.len() - 1) as f64,
                    0.,
                    (s.samples.len() - 1).max(1) as f64,
                )
                .range_step(1.)
                .a11y_value(clock(time))
                .on_set_value(|s: &mut State, value, tx| {
                    s.select_sample(value.round() as usize);
                    tx.instant();
                })
                .on_step(|s: &mut State, steps, tx| {
                    s.step(steps as isize);
                    tx.instant();
                })
                .focusable(true)
                .cursor(Cursor::Grab)
                .help("Drag to inspect a sample. Use ← and → to step, Esc to resume.")
                .on_drag(|s: &mut State, d, tx| {
                    s.scrub((d.x - 8.) / (d.w - 16.).max(1.));
                    tx.instant();
                })
                .child(track),
        )
        .child(t.engraved(label(clock(end), 11.5, 560., t.dim)))
}

fn footer(s: &State, t: Skin, width: f32) -> El {
    let sample = s.current().unwrap();
    #[cfg(target_os = "macos")]
    let (pressure, tint) = match sample.system.details.pressure {
        Some(1) => ("Normal", t.series(Metric::Gpu)),
        Some(2) => ("Elevated", t.gold),
        Some(4) => ("Critical", rgb(0xe0457b)),
        _ => ("Unknown", t.hint),
    };
    #[cfg(target_os = "macos")]
    let status_label = format!("Memory pressure: {pressure}");
    #[cfg(target_os = "linux")]
    let (status_label, tint) = match sample.system.details.stall {
        Some(stall) => (
            format!("RAM stalls (10s): {stall:.2}%"),
            t.series(Metric::Gpu),
        ),
        None => (
            format!("Available: {}", gb(sample.system.details.available)),
            t.hint,
        ),
    };
    let mut status = row()
        .h(44.)
        .center_y()
        .gap(9.)
        .px(SIDE + 2.)
        .child(el().size(3., 12.).radius(2.).fill(tint))
        .child(t.engraved(label(status_label, 11.5, 530., t.dim)))
        .child(t.divider())
        .child(t.engraved(label(
            format!("Swap: {}", sample.system.swap.map_or("—".into(), gb)),
            11.5,
            530.,
            t.dim,
        )));
    if let Some(err) = s.error {
        status = status
            .child(space())
            .child(label(err, 12., 520., t.gold))
            .child(space());
    } else {
        status = status.child(timeline(s, t));
    }
    let help = format!(
        "{} processes sampled, {} unavailable.",
        sample.readings.len(),
        sample.inaccessible
    );
    if width >= 860. {
        status = status
            .child(
                t.engraved(label(&s.machine.chip, 11.5, 550., t.dim))
                    .truncate()
                    .max_w(175.),
            )
            .child(t.divider());
    }
    status.child(
        t.engraved(label(
            format!("{} PIDs", sample.readings.len()),
            11.5,
            530.,
            t.dim,
        ))
        .help(help),
    )
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let t = Skin::new(cx.system_dark());
    cx.foreground(t.ink);
    cx.focus_ring(1., 0., t.accent);
    let width = cx.window_size().0;
    let compact_scope = !s.stack.is_empty() && width < 980.;
    let root = t
        .grain(
            col()
                .key("wimr")
                .role("window")
                .w_full()
                .h_full()
                .fill(t.frame),
        )
        .child(titlebar(s, cx.chrome_insets(), t, compact_scope));
    if s.current().is_none() {
        return root.child(el().key("loading").grow(1.).center().child(label(
            s.error.unwrap_or("Reading system counters…"),
            14.,
            500.,
            t.dim,
        )));
    }
    let mut cards = row().px(GUTTER).gap(GAP).pb(14.);
    let count = Metric::ALL.len() as f32;
    let card_width = (width - 2. * GUTTER - (count - 1.) * GAP) / count;
    for m in Metric::ALL {
        cards = cards.child(summary(s, m, card_width, t));
    }
    let columns = Columns::new(width, s.current().unwrap().system.app_power);
    let sheet = t
        .island()
        .key("sheet")
        .mx(GUTTER)
        .grow(1.)
        .min_h(0.)
        .pb(8.)
        .child(toolbar(s, t, compact_scope))
        .child(t.seam())
        .child(header(s, columns, t))
        .child(t.seam())
        .child(table(s, columns, t));
    root.child(cards).child(sheet).child(footer(s, t, width))
}
