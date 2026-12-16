#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    std::process::exit(crabploy::cli::run(args).await);
}
