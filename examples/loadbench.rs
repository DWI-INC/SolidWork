//! Times opening every part file in a folder: `cargo run --release --example loadbench -- <dir>`
use freo::app::App;
use std::time::Instant;

fn main() {
    let dir = std::env::args().nth(1).expect("folder");
    let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "pfprt" || e == "pfasm")).collect();
    files.sort();
    for p in files {
        let mut app = App::new(None);
        let t = Instant::now();
        let s = std::fs::read_to_string(&p).unwrap();
        let t_read = t.elapsed();
        let d: Result<freo::model::features::ModelData, _> = serde_json::from_str(&s);
        let t_parse = t.elapsed();
        drop(d);
        let t0 = Instant::now();
        app.load(p.clone());
        let total = t0.elapsed();
        let t1 = Instant::now();
        app.rebuild_buffers();
        let t = &app.result.topo;
        let mut h = 0u64; for p in &t.polys { for &i in p { h = h.wrapping_mul(31).wrapping_add(i as u64); } }
        println!("TOPO {} polys {} verts {} faces {} chains {} drawedges {} hash {h:x}", p.file_name().unwrap().to_string_lossy(), t.polys.len(), t.positions.len(), t.faces.len(), t.chains.len(), t.draw_edges.len());
        println!("{:>8.0} ms open  (read {:.0} ms, json {:.0} ms)  buffers {:>5.0} ms  regen {:>6.0} ms  {}", total.as_secs_f64() * 1e3, t_read.as_secs_f64() * 1e3, (t_parse - t_read).as_secs_f64() * 1e3, t1.elapsed().as_secs_f64() * 1e3, app.result.time * 1e3, p.file_name().unwrap().to_string_lossy());
    }
}
