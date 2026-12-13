//! The turn to JPEG for a page that does not pack, and the client that never asked for it.

use std::sync::Arc;

use yi_browser::Update;

use super::super::BIG;
use super::{TestResult, WAIT, opened};

/// Dies with a photograph sent as PNG, a page at rest sent the same frame for ever, or a flat
/// page left as JPEG: only a new page view turns a page back, never a small frame.
#[test]
fn a_page_that_does_not_pack_turns_to_jpeg_until_its_next_page_view() -> TestResult {
    let page = opened(&Arc::default(), "phone", 1)?;
    let frame = |head: &str, bytes: usize| -> TestResult {
        let data = format!("{head}{}", "A".repeat(bytes - head.len()));
        page.updates.send(Update::Frame(data))?;
        let got = page.notes.recv_timeout(WAIT)?;
        assert_eq!(got.data.map(|data| data.len()), Some(bytes));
        page.input(got.seq, None)?;
        page.settled("sent")
    };
    frame("iVBOR", BIG)?;
    assert!(
        page.turned.try_recv().is_err(),
        "a PNG at the limit is sent as it is"
    );
    let picture = format!("iVBOR{}", "A".repeat(BIG - 4));
    page.updates.send(Update::Frame(picture))?;
    page.settled("no frame came")?;
    assert_eq!(
        page.turned.try_recv().ok(),
        Some(true),
        "one past it is a picture"
    );
    for bytes in [7_000, 24_000, BIG + 4] {
        frame("/9j/", bytes)?;
        assert!(
            page.turned.try_recv().is_err(),
            "a JPEG of {bytes} bytes turned the page"
        );
    }
    page.settled("at rest")?;
    assert!(
        page.notes.try_recv().is_err(),
        "a page at rest sent a frame"
    );
    page.updates
        .send(Update::Url("https://open.example/next".to_owned()))?;
    assert!(page.notes.recv_timeout(WAIT)?.url.is_some());
    assert_eq!(
        page.turned.try_recv().ok(),
        Some(false),
        "the next page starts as PNG"
    );
    Ok(())
}

/// Dies with a client that never said it reads JPEG sent one it cannot draw, or sent nothing
/// for a photograph: its page stays PNG at any size, as slow as that is.
#[test]
fn a_client_that_did_not_ask_for_jpeg_gets_every_frame_as_png() -> TestResult {
    let page = opened(&Arc::default(), "png-only", 1)?;
    page.updates
        .send(Update::Frame(format!("iVBOR{}", "A".repeat(BIG))))?;
    let got = page.notes.recv_timeout(WAIT)?;
    assert_eq!(got.data.map(|data| data.len()), Some(BIG + 5));
    assert!(page.turned.try_recv().is_err(), "the page turned to JPEG");
    Ok(())
}
