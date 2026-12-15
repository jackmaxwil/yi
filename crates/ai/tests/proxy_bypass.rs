//! Invariant: a proxy configured for the world never captures a request to this machine.

use std::error::Error;

#[test]
fn a_configured_proxy_does_not_capture_a_loopback_request() -> Result<(), Box<dyn Error>> {
    let body = r#"{"ok":true}"#;
    let reply = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    let (port, _, served) = crate::loopback_server::serve([reply])?;
    let proxy = yi_ai::request::ProxyConfig::from_values(Some("http://127.0.0.1:9/"), None, None)?
        .ok_or("the fixture proxy did not build")?;
    let url = format!("http://127.0.0.1:{port}/api/v1/models");
    let answer = yi_ai::request::get_json(&url, &[], Some(&proxy), 1 << 20);
    let _ = served.join();
    let value = answer?;
    assert_eq!(
        value["ok"], true,
        "the proxy captured a loopback request: {value}"
    );
    Ok(())
}

#[test]
fn a_world_host_still_takes_the_proxy() -> Result<(), Box<dyn Error>> {
    let proxy = yi_ai::request::ProxyConfig::from_values(
        Some("http://proxy.example:8080/"),
        None,
        Some("localhost,internal"),
    )?
    .ok_or("the fixture proxy did not build")?;
    assert!(proxy.proxy_for("api.openai.com").is_some());
    assert!(proxy.proxy_for("localhost").is_none());
    assert!(proxy.proxy_for("127.0.0.1").is_none());
    assert!(proxy.proxy_for("box.internal").is_none());
    Ok(())
}

#[test]
fn a_bracketed_ipv6_loopback_is_never_proxied_and_a_dns_name_is_not_loopback()
-> Result<(), Box<dyn Error>> {
    assert_eq!(yi_ai::request::host_of("http://[::1]:8080/v1"), "[::1]");
    let proxy =
        yi_ai::request::ProxyConfig::from_values(Some("http://proxy.example:8080/"), None, None)?
            .ok_or("the fixture proxy did not build")?;
    assert!(proxy.proxy_for("[::1]").is_none());
    assert!(proxy.proxy_for("::1").is_none());
    assert!(proxy.proxy_for("127.attacker.example").is_some());
    Ok(())
}

#[test]
fn shorthand_loopback_bypasses_the_proxy() -> Result<(), Box<dyn Error>> {
    let proxy = yi_ai::request::ProxyConfig::from_values(Some("http://127.0.0.1:9"), None, None)?
        .ok_or("the fixture proxy did not build")?;
    for host in [
        "127.1",
        "127.0.1",
        "127.65536",
        "0x7f000001",
        "2130706433",
        "0177.1",
        "127.0.0.1.",
    ] {
        assert!(proxy.proxy_for(host).is_none(), "{host} was proxied");
    }
    for host in [
        "128.1",
        "127.attacker.example",
        "127.256.1.1",
        "127.1@evil.example",
    ] {
        assert!(proxy.proxy_for(host).is_some(), "{host} bypassed the proxy");
    }
    let (port, _, served) = crate::loopback_server::serve([
        "HTTP/1.1 200 OK\r\ncontent-length: 11\r\nconnection: close\r\n\r\n{\"ok\":true}",
    ])?;
    let url = format!("http://127.1:{port}/api/v1/models");
    let answer = yi_ai::request::get_json(&url, &[], Some(&proxy), 1 << 20)?;
    let _ = served.join();
    assert_eq!(answer["ok"], true);
    Ok(())
}
