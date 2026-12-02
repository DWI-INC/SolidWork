//! Frame time of the Startseite and the other workspaces: `cargo run --release --example homebench`
use eframe::egui::{self, Pos2, Rect};
use freo::app::App;
use std::time::Instant;

fn bench(name: &str, app: &mut App) {
    let ctx = egui::Context::default();
    let mut ts = vec![];
    for k in 0..60 {
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1440.0, 900.0))), time: Some(k as f64 / 60.0), ..Default::default() };
        let t = Instant::now();
        let out = ctx.run(input, |ctx| eframe::App::update(app, ctx, &mut eframe::Frame::_new_kittest()));
        ctx.tessellate(out.shapes, out.pixels_per_point);
        if k >= 10 {
            ts.push(t.elapsed().as_secs_f64() * 1e3);
        }
    }
    ts.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!("{name:<12} mean {:6.2} ms  p50 {:6.2}  max {:6.2}", ts.iter().sum::<f64>() / ts.len() as f64, ts[ts.len() / 2], ts[ts.len() - 1]);
}

fn main() {
    let mut app = App::new(None);
    app.go_home();
    bench("home", &mut app);
    for (name, tab) in [("model", freo::app::Tab::Model), ("tools", freo::app::Tab::Tools)] {
        let mut app = App::new(None);
        app.data = freo::app::demo::bracket();
        app.regenerate(false);
        app.tab = tab;
        bench(name, &mut app);
    }
}
