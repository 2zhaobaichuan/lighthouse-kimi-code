//! `lighthouse-tool` entry point: `hook <channel>` goes to lh-hook; everything else is
//! dispatched by `lh_cli::run`.

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let rest = &args[1..];
    let code = if rest.first().map(String::as_str) == Some("hook") {
        let channel = rest.get(1).map(String::as_str).unwrap_or("");
        lh_hook::run_process(channel)
    } else {
        lh_cli::run(rest)
    };
    std::process::exit(code);
}
