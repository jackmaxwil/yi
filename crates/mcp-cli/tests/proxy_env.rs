#[path = "../../types/tests/support/threads.rs"]
mod threads;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

#[test]
fn the_shared_agent_honours_the_http_proxy_environment() -> Result<(), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    let request_line = Arc::new(Mutex::new(String::new()));
    let seen = Arc::clone(&request_line);
    let proxy = crate::threads::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let mut bytes = [0_u8; 2048];
        let Ok(count) = stream.read(&mut bytes) else {
            return;
        };
        if let Ok(mut line) = seen.lock() {
            *line = String::from_utf8_lossy(&bytes[..count]).into_owned();
        }
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
    });
    unsafe { std::env::set_var("http_proxy", format!("http://{address}")) };
    let result = yi_oauth::tls::agent()
        .build()
        .get("http://example.invalid/")
        .call();
    unsafe { std::env::remove_var("http_proxy") };
    let response = result?;
    proxy.join().map_err(|_| "proxy thread failed")?;
    assert_eq!(response.status(), 200);
    let line = request_line.lock().map_err(|_| "proxy request poisoned")?;
    assert!(line.starts_with("GET http://example.invalid/"), "{line}");
    Ok(())
}
