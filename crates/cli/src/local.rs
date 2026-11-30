use yi_runtime::local::{ENGINES, status, verb};

pub(crate) fn early() {
    if std::env::args().nth(1).as_deref() != Some("local") {
        return;
    }
    let home = match crate::update::absolute_home() {
        Ok(home) => home,
        Err(complaint) => {
            eprintln!("error: {complaint}");
            std::process::exit(2);
        }
    };
    let args: Vec<String> = std::env::args().skip(2).collect();
    if args.iter().map(String::as_str).eq(["status", "--json"]) {
        let rows: Vec<serde_json::Value> = ENGINES
            .into_iter()
            .map(|e| status(&home, e).json())
            .collect();
        println!("{}", serde_json::Value::Array(rows));
        std::process::exit(0);
    }
    let reply = verb(&home, &args.join(" "));
    match reply.strip_prefix("error: ") {
        Some(error) => {
            eprintln!("error: {error}");
            std::process::exit(if error.starts_with("usage") { 2 } else { 1 });
        }
        None => {
            println!("{reply}");
            std::process::exit(0);
        }
    }
}
