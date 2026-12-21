use crate::{
    state::{Metric, Scope, State},
    tactile::{Skin, rgb},
};
use rune::{Color, Cursor, El, LineCap, Path, Shape, ShapeGradient, canvas};

fn gap_after(time: u64, end: u64) -> u64 {
    if end - time > 300_000 { 15_000 } else { 3_000 }
}

// Integrate only adjacent readings. A minute of recent 1 Hz samples and a minute
// of older ten-second samples should carry the same weight in the average.
fn average(data: &[(u64, Option<f32>)]) -> Option<f32> {
    let end = data.last()?.0;
    let mut total = 0.;
    let mut duration = 0;
    for pair in data.windows(2) {
        if let [(t, Some(a)), (next, Some(b))] = pair {
            let elapsed = next - t;
            if elapsed <= gap_after(*t, end) {
                total += (a + b) * 0.5 * elapsed as f32;
                duration += elapsed;
            }
        }
    }
    if duration > 0 {
        Some(total / duration as f32)
    } else {
        let mut values = data.iter().filter_map(|p| p.1);
        let first = values.next()?;
        Some(values.clone().fold(first, |a, b| a + b) / (1 + values.count()) as f32)
    }
}

impl Metric {
    // The three traces sit behind glass in both appearances.
    pub fn lit(self) -> Color {
        match self {
            Self::Memory => rgb(0xb69aff),
            Self::Cpu => rgb(0xffab73),
            Self::Gpu => rgb(0x53e1ce),
        }
    }
}

pub struct Series {
    data: Vec<(u64, Option<f32>)>,
    pub peak: Option<f32>,
    pub mean: Option<f32>,
    floor: f32,
    ceiling: f32,
}

impl Series {
    pub fn new(s: &State, metric: Metric, scope: Option<&Scope>) -> Self {
        let data: Vec<_> = s
            .samples
            .iter()
            .map(|sample| {
                let usage = match scope {
                    Some(process) => process.lookup(sample),
                    None => Some(sample.system.usage),
                };
                (sample.time, usage.and_then(|u| metric.value(u)))
            })
            .collect();
        let values = data.iter().filter_map(|point| point.1);
        let peak = values.clone().reduce(f32::max);
        let min = values.clone().reduce(f32::min).unwrap_or_default();
        let mean = average(&data);
        let max = peak.unwrap_or(0.);
        let (floor, ceiling) = if metric == Metric::Memory {
            let span = (max - min).max(max * 0.012).max(8.);
            ((min - span * 0.55).max(0.), max + span * 0.32)
        } else {
            (0., (max / 10.).ceil().max(2.5) * 10.)
        };
        Self {
            data,
            peak,
            mean,
            floor,
            ceiling,
        }
    }

    fn draw(&self, color: Color, selected: Option<usize>, w: f32, h: f32, small: bool) -> Shape {
        let mut shape = Shape::new();
        let pad = if small { 1.5 } else { 5. };
        let Some(&(end, _)) = self.data.last() else {
            return shape;
        };
        let start = self.data[0].0;
        let x = |time| {
            if end == start {
                w - pad
            } else {
                pad + (w - pad * 2.) * (time - start) as f32 / (end - start) as f32
            }
        };
        let y = |v| h - pad - (h - 2. * pad) * (v - self.floor) / (self.ceiling - self.floor);
        let mut segments = vec![];
        let mut segment: Vec<[f32; 2]> = Vec::with_capacity(self.data.len());
        let mut previous = start;
        for &(time, value) in &self.data {
            if (time - previous > gap_after(previous, end) || value.is_none())
                && !segment.is_empty()
            {
                segments.push(std::mem::take(&mut segment));
            }
            if let Some(v) = value {
                let point = [x(time), y(v)];
                // A run of equal readings only needs its two endpoints.
                if let [.., a, b] = segment.as_mut_slice()
                    && a[1] == point[1]
                    && b[1] == point[1]
                {
                    *b = point;
                } else {
                    segment.push(point);
                }
            }
            previous = time;
        }
        if !segment.is_empty() {
            segments.push(segment);
        }
        if !small {
            // Draw strips below the trace, then fade the whole plot in one pass.
            // A gradient on every triangle of a long curve is expensive to rasterize.
            let mut triangles = Vec::new();
            for points in &mut segments {
                if points.len() < 2 {
                    continue;
                }
                if points.windows(2).all(|pair| pair[1][0] - pair[0][0] > 4.) {
                    let mut path = Path::new().move_to(points[0]);
                    for pair in points.windows(2) {
                        let [[ax, ay], [bx, by]] = [pair[0], pair[1]];
                        let dx = ((bx - ax) * 0.3).min(8.);
                        path = path.cubic_to([ax + dx, ay], [bx - dx, by], [bx, by]);
                    }
                    *points = path.subpaths.remove(0).points;
                }
                for pair in points.windows(2) {
                    let (a, b) = (pair[0], pair[1]);
                    let (bottom_a, bottom_b) = ([a[0], h], [b[0], h]);
                    triangles.extend([a, bottom_a, b, b, bottom_a, bottom_b]);
                }
            }
            if !triangles.is_empty() {
                shape = shape
                    .triangles(triangles, [color.alpha(0.32)])
                    .rect_gradient(
                        [0., 0., w, h],
                        ShapeGradient::linear(
                            [0., 0.],
                            [0., h],
                            [(0., rgb(0x0a0a1c).alpha(0.)), (1., rgb(0x0a0a1c))],
                        ),
                    );
            }
            for i in 0..=3 {
                let y = pad + (h - pad * 2.) * i as f32 / 3.;
                shape = shape.segment(
                    [0., y],
                    [w, y],
                    0.7,
                    LineCap::Butt,
                    Color::WHITE.alpha(0.085),
                );
            }
            for i in 0..=12 {
                let x = pad + (w - pad * 2.) * i as f32 / 12.;
                shape = shape.segment(
                    [x, pad],
                    [x, h - pad],
                    0.6,
                    LineCap::Butt,
                    Color::WHITE.alpha(0.05),
                );
            }
        }
        for points in segments {
            if points.len() == 1 {
                shape = dot(shape, points[0], 2., color);
                continue;
            }
            // Rune can paint opaque polylines and individual segments directly.
            // Translucent polylines require tessellating all overlapping turns.
            if !small {
                for pair in points.windows(2) {
                    let [[x, y], [u, v]] = [pair[0], pair[1]];
                    shape = shape.segment(
                        [x, y + 2.],
                        [u, v + 2.],
                        3.,
                        LineCap::Round,
                        Color::BLACK.alpha(0.23),
                    );
                }
            }
            shape = shape.stroke(points, if small { 1.45 } else { 2. }, color);
        }
        if !small {
            let index = selected.unwrap_or(self.data.len() - 1);
            let (t, v) = self.data[index];
            let px = x(t);
            if selected.is_some() {
                shape = shape.line(
                    [px, 0.],
                    [px, h],
                    1.,
                    LineCap::Butt,
                    Color::WHITE.alpha(0.55),
                );
            }
            if let Some(v) = v {
                let p = [px, y(v)];
                shape = dot(shape, p, 10., color.alpha(0.22));
                shape = dot(shape, p, 6., color);
                shape = dot(shape, [p[0], p[1] - 0.6], 2.5, Color::WHITE.alpha(0.75));
            }
        }
        shape.view_box(w, h)
    }
}

fn dot(shape: Shape, p: [f32; 2], size: f32, color: Color) -> Shape {
    shape.line(p, [p[0] + 0.01, p[1]], size, LineCap::Round, color)
}

pub fn chart(series: &Series, metric: Metric, selected: Option<usize>, width: f32) -> El {
    let h = 66.;
    canvas(series.draw(metric.lit(), selected, width, h, false))
        .key(format!("chart-{}", metric.name()))
        .h(h)
        .w_full()
        .role("img")
        .label(format!("{} history", metric.name()))
        .help("Click or drag to inspect a sample. Use ← and → to step, Esc to resume.")
        .cursor(Cursor::Crosshair)
        .on_drag(|s: &mut State, d, tx| {
            s.scrub((d.x - 5.) / (d.w - 10.).max(1.));
            tx.instant();
        })
}

pub fn sparkline(s: &State, scope: &Scope, skin: Skin) -> El {
    let series = Series::new(s, s.trend, Some(scope));
    canvas(series.draw(skin.series(s.trend), None, 100., 22., true)).size(100., 22.)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn averages_account_for_resolution_and_gaps() {
        let mut data = vec![(0, Some(10.)), (10_000, Some(10.)), (20_000, None)];
        data.extend((400..=410).map(|s| (s * 1000, Some(30.))));
        assert_eq!(average(&data), Some(20.));
        assert_eq!(average(&[(0, None)]), None);
        assert_eq!(average(&[(0, None), (1_000, Some(1.))]), Some(1.));
    }
}
