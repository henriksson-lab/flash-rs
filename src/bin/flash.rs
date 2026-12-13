fn main() -> std::process::ExitCode {
    flash::run_cli(std::env::args_os())
}
