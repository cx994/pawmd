//! Times markdown::parse_file on one file: cargo run --release -p fdl_core --example md_parse_bench <file.md>
fn main() {
    let path = std::env::args().nth(1).expect("file");
    let t = std::time::Instant::now();
    let text = std::fs::read_to_string(&path).unwrap();
    let read = t.elapsed();
    for i in 0..3 {
        let t = std::time::Instant::now();
        let doc = fdl_core::markdown::parse_file(&text, "Big", std::path::Path::new(&path).parent());
        println!("run {i}: read {:.0} ms, parse {:.0} ms, {} blocks", read.as_secs_f64() * 1e3, t.elapsed().as_secs_f64() * 1e3, doc.blocks.len());
    }
}
