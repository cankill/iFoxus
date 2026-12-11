use crate::{Period, activity::Summary};
use resvg::{tiny_skia, usvg};
use std::{
    f64::consts::{FRAC_PI_2, TAU},
    fmt::Write,
    io,
    sync::{Arc, OnceLock},
};

const KEY: &str = "#3b82f6";
const MOUSE: &str = "#f97316";
const TOTAL: &str = "#10b981";
const PRESENT: &str = "#16a34a";
const AXIS: &str = "#1e293b";
const GRID: &str = "#e2e8f0";

struct Chart(String);
fn point(radius: f64, fraction: f64) -> (f64, f64) {
    let angle = TAU * fraction - FRAC_PI_2;
    (450. + radius * angle.cos(), 450. + radius * angle.sin())
}
impl Chart {
    fn circle(&mut self, r: f64, color: &str, width: f64) {
        write!(self.0,r#"<circle cx="450" cy="450" r="{r}" fill="none" stroke="{color}" stroke-width="{width}"/>"#).unwrap();
    }
    fn ray(&mut self, f: f64, from: f64, to: f64, color: &str, width: f64) {
        let (x, y) = point(from, f);
        let (xx, yy) = point(to, f);
        write!(
            self.0,
            r#"<path d="M{x:.2} {y:.2}L{xx:.2} {yy:.2}" stroke="{color}" stroke-width="{width}"/>"#
        )
        .unwrap();
    }
    fn text(&mut self, x: f64, y: f64, size: u8, text: &str, anchor: &str) {
        write!(self.0,r#"<text x="{x:.2}" y="{y:.2}" text-anchor="{anchor}" font-family="sans-serif" font-size="{size}" fill="{AXIS}">{text}</text>"#).unwrap();
    }
    fn legend(&mut self, y: f64, label: &str, color: &str) {
        write!(
            self.0,
            r#"<rect x="18" y="{}" width="14" height="14" rx="4" fill="{color}"/>"#,
            y - 11.
        )
        .unwrap();
        self.text(40., y + 1., 11, label, "start");
    }
    fn clock(&mut self, period: Period, exact: bool) {
        let count = match period {
            Period::Hour if exact => 60,
            Period::Hour => 12,
            Period::Day => 24,
            Period::Week => 7,
        };
        let inner = if exact { 105. } else { 70. };
        for i in 0..count {
            let f = f64::from(i) / f64::from(count);
            let grid = !exact || count != 60 || i % 5 == 0;
            let major = count == 7 || i % (count / 4) == 0;
            if grid {
                self.ray(f, inner, 365., GRID, 1.);
            }
            self.ray(
                f,
                if major { 375. } else { 382. },
                390.,
                AXIS,
                if major { 2.5 } else { 1. },
            );
            if major {
                let label = if count == 7 {
                    ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"][i as usize].to_string()
                } else {
                    format!("{:02}", if count == 12 { i * 5 } else { i })
                };
                let (x, y) = point(415., f);
                self.text(x, y + 5., 13, &label, "middle");
            }
        }
        self.circle(390., AXIS, 2.);
    }
}

pub(crate) fn percent(value: f64) -> String {
    if value > 0. && value < 10. {
        format!("{value:.1}%")
    } else {
        format!("{value:.0}%")
    }
}

pub(crate) fn png(summary: &Summary) -> io::Result<Vec<u8>> {
    let mut c = Chart(String::from(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="900" height="900"><rect width="900" height="900" fill="#f8fafc"/>"##,
    ));
    let total = summary.buckets.iter().map(|b| b.total()).sum::<u64>();
    let exact = summary.samples > 0 || total == 0;
    c.clock(summary.period, exact);
    let (center, subtitle) = if exact {
        for radius in [105., 225., 245., 365.] {
            c.circle(radius, GRID, 1.);
        }
        for (i, kind) in summary.directions.iter().enumerate() {
            let f = i as f64 / summary.directions.len() as f64;
            if kind & 1 != 0 {
                c.ray(f, 105., 225., KEY, 3.);
            }
            if kind & 2 != 0 {
                c.ray(f, 245., 365., MOUSE, 3.);
            }
        }
        (summary.samples.to_string(), "input reports")
    } else {
        let peak = summary.buckets.iter().map(|b| b.total()).max().unwrap_or(1);
        for step in 1..=4 {
            let r = 70. + 295. * step as f64 / 4.;
            c.circle(r, GRID, 1.);
            let seconds = (peak * step).div_ceil(4);
            let label = if seconds >= 3600 && seconds % 3600 == 0 {
                format!("{}h", seconds / 3600)
            } else if seconds >= 60 {
                format!("{}m", seconds / 60)
            } else {
                format!("{seconds}s")
            };
            let (x, y) = point(r, 0.125);
            c.text(x + 5., y + 4., 13, &label, "start");
        }
        let widths = match summary.period {
            Period::Hour => [30., 20., 10.],
            Period::Day => [16., 10., 5.],
            Period::Week => [38., 25., 12.],
        };
        for (i, b) in summary.buckets.iter().enumerate() {
            let mut series = [
                (b.total(), TOTAL),
                (
                    u64::from(b.keyboard_only_seconds) + u64::from(b.both_seconds),
                    KEY,
                ),
                (
                    u64::from(b.mouse_only_seconds) + u64::from(b.both_seconds),
                    MOUSE,
                ),
            ];
            series.sort_by_key(|&(v, _)| std::cmp::Reverse(v));
            for ((v, color), width) in series.into_iter().zip(widths) {
                if v > 0 {
                    c.ray(
                        i as f64 / summary.buckets.len() as f64,
                        70.,
                        70. + (295. * v as f64 / peak as f64).max(1.),
                        color,
                        width,
                    );
                }
            }
        }
        (percent(total as f64 * 100. / 28800.), "of 8h workday")
    };
    for &(a, b) in &summary.presence {
        if b - a >= 1. {
            c.circle(373., PRESENT, 7.);
            continue;
        }
        let (x, y) = point(373., a);
        let (xx, yy) = point(373., b);
        write!(c.0,r#"<path d="M{x:.2} {y:.2}A373 373 0 {} 1 {xx:.2} {yy:.2}" stroke="{PRESENT}" fill="none" stroke-linecap="round" stroke-width="7"/>"#,u8::from(b-a>0.5)).unwrap();
    }
    c.circle(58., AXIS, 2.);
    c.text(450., 447., 34, &center, "middle");
    c.text(450., 470., 11, subtitle, "middle");
    let mut y = 28.;
    if !exact {
        c.legend(y, "Total", TOTAL);
        y += 23.;
    }
    for (label, color) in [("Keyboard", KEY), ("Mouse", MOUSE), ("Presence", PRESENT)] {
        c.legend(y, label, color);
        y += 23.;
    }
    c.0.push_str("</svg>");
    static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    let fonts = FONTS.get_or_init(|| {
        let mut db = usvg::fontdb::Database::new();
        db.load_system_fonts();
        db.set_sans_serif_family("Helvetica");
        Arc::new(db)
    });
    let options = usvg::Options {
        fontdb: fonts.clone(),
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(&c.0, &options).map_err(io::Error::other)?;
    let mut pix = tiny_skia::Pixmap::new(900, 900)
        .ok_or_else(|| io::Error::other("chart allocation failed"))?;
    resvg::render(&tree, tiny_skia::Transform::identity(), &mut pix.as_mut());
    pix.encode_png().map_err(io::Error::other)
}
