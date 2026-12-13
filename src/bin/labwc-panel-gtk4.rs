#[path = "../panel/mod.rs"]
mod panel;
fn main() -> std::process::ExitCode {
    match panel::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("labwc-panel-gtk4: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
