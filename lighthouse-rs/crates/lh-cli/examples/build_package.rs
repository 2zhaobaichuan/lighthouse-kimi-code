use std::io::Write;
use std::process;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (code, out, err) = lh_cli::package::run_build_package_cli(&args);
    if !out.is_empty() {
        let mut stdout = std::io::stdout();
        let _ = stdout.write_all(out.as_bytes());
        let _ = stdout.flush();
    }
    if !err.is_empty() {
        let mut stderr = std::io::stderr();
        let _ = stderr.write_all(err.as_bytes());
        let _ = stderr.flush();
    }
    process::exit(code);
}
