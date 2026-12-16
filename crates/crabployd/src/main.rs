mod store;
mod util;

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("crabployd {}", env!("CARGO_PKG_VERSION"));
    }
}
