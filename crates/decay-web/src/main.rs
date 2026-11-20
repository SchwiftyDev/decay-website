//! Process entry point for the Decay website.
#![forbid(unsafe_code)]

#[tokio::main]
async fn main() -> std::process::ExitCode {
    match decay_web::cli::run().await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("decay-web: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
