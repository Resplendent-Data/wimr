mod charts;
mod model;
mod sampler;
mod state;
mod tactile;
mod ui;

use rune::{App, AppSpec, ColorScheme, CpuFirst, Titlebar};
use state::State;

fn app() -> App<State> {
    App::new(AppSpec {
        min_size: Some((800., 530.)),
        setup: Some(State::setup),
        poll: Some(State::poll),
        #[cfg(feature = "tooling")]
        scenes: &[
            ("overview", state::previews::overview),
            ("history", state::previews::history),
        ],
        families: ("system-ui", "ui-monospace"),
        ..AppSpec::new("WIMR", (1080., 760.), State::new, ui::view)
    })
    .titlebar(Titlebar::new(ui::TITLE_HEIGHT).traffic_lights(20., 22.))
    .color_scheme(ColorScheme::System)
    .cpu_first(CpuFirst::Only)
    .frame_latency(1)
    .on_focus(State::focus)
    .on_visibility(State::visibility)
    .on_key_capture(State::key)
}

fn main() {
    rune::set_app_id("app.wimr.monitor");
    app().run();
}
