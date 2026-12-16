fn main() {
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("crabploy {}", env!("CARGO_PKG_VERSION"));
    }
}
