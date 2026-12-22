use std::time::{Duration, Instant};

use yi_browser::Update;
use yi_types::acp_page::{AcpPageOpenParams, PageInput};

use super::super::{Drive, launch};
use super::{TestResult, WAIT, page_of, serving, walled};

/// Dies with a phone's page left at the engine's one pixel a point, or laid out or served as a
/// desktop's: a page at rest is drawn at the phone's own three.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_real_page_at_rest_is_drawn_at_a_phones_own_pixels() -> TestResult {
    let (origin, _) = serving(|_| page_of("<!doctype html><h1>No viewport tag</h1>"))?;
    let home = std::path::PathBuf::from(std::env::var("HOME")?);
    let yi = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/yi");
    let ask = AcpPageOpenParams {
        width: Some(402),
        height: Some(570),
        scale: Some(3),
        phone: true,
        ..AcpPageOpenParams::default()
    };
    let mut page = launch(&home, &yi, &ask, &format!("{origin}/"), &walled())?;
    let asked = "[innerWidth, screen.width, devicePixelRatio, navigator.platform].join(' ')";
    let ends = Instant::now() + WAIT;
    let (mut sides, mut says) = (None, serde_json::Value::Null);
    while (sides, says.as_str()) != (Some((1206, 1710)), Some("402 402 3 iPhone")) {
        if Instant::now() > ends {
            return Err(format!("never sharp: {sides:?} {says}").into());
        }
        let ask = serde_json::json!({"expression": asked, "returnByValue": true});
        page.router.raw("Runtime.evaluate", ask);
        for update in super::Drive::poll(&mut page) {
            match update {
                Update::Frame(data) => {
                    let png = yi_types::image::strict_base64(&data).unwrap_or_default();
                    sides = yi_types::image::image_side("image/png", &png);
                }
                Update::Answer(_, Ok(answer)) => says = answer["result"]["value"].clone(),
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// Dies with the pinned page engine not answering design's script: no element at a point, a
/// change that does not land or is kept or invented by a reset, a cap lifted, a field unnoticed.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn an_element_of_a_real_page_is_picked_changed_and_put_back() -> TestResult {
    let (origin, _) = serving(|_| {
        page_of(&format!(
            "<!doctype html><meta charset=utf-8><body style='margin:0'><button id=buy \
             style='position:absolute;left:20px;top:30px;width:200px;height:60px;\
             background-color:rgb(253, 236, 236)'>Käufe {}</button>\
             <p style='position:absolute;left:20px;top:195px;margin:0'><a id=more>More</a></p>\
             <input style='position:absolute;left:20px;top:300px;width:200px;height:30px'>",
            "é".repeat(5_000)
        ))
    })?;
    let home = std::path::PathBuf::from(std::env::var("HOME")?);
    let yi = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/yi");
    let judge = walled();
    let ask = AcpPageOpenParams::default();
    let page = launch(&home, &yi, &ask, &format!("{origin}/"), &judge)?;
    let page = std::cell::RefCell::new(page);
    let asked = |args: serde_json::Value| -> Result<serde_json::Value, String> {
        let mut page = page.try_borrow_mut().map_err(|e| e.to_string())?;
        let args = args.as_object().cloned().unwrap_or_default();
        let ends = Instant::now() + WAIT;
        while Instant::now() < ends {
            // The page may not have loaded yet: ask again until something is there.
            let raw = page.apply(&PageInput::Ask {
                id: 1,
                args: args.clone(),
            })?;
            let again = Instant::now() + Duration::from_secs(1);
            while Instant::now() < again {
                for update in Drive::poll(&mut *page) {
                    if let Update::Answer(id, answer) = update
                        && Some(id) == raw
                    {
                        let answer = answer?;
                        let value = &answer["result"]["value"];
                        if value.get("n").or(value.get("field")).is_some() {
                            return Ok(answer["result"]["value"].clone());
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(16));
            }
        }
        Err(format!("the page never answered {args:?}"))
    };
    let at =
        serde_json::json!({"op": "at", "x": 40, "y": 50, "words": 9_000_000, "html": 9_000_000});
    let found = asked(at)?;
    assert_eq!(found["name"], "button#buy");
    assert_eq!(
        (found["x"].as_f64(), found["now"]["w"].as_f64()),
        (Some(20.0), Some(200.0))
    );
    assert_eq!(found["now"]["fill"], "rgb(253, 236, 236)");
    let long = |cell: &serde_json::Value| cell.as_str().map(|text| text.chars().count());
    assert_eq!(
        long(&found["now"]["says"]),
        Some(yi_types::acp_page::ELEMENT_WORDS)
    );
    assert_eq!(long(&found["html"]), Some(yi_types::acp_page::ELEMENT_HTML));
    let set = asked(serde_json::json!({"op": "set", "p": "fill", "v": "#0a0b0c"}))?;
    assert_eq!(set["now"]["fill"], "rgb(10, 11, 12)");
    assert_eq!(set["was"]["fill"], "rgb(253, 236, 236)");
    let back = asked(serde_json::json!({"op": "reset"}))?;
    assert_eq!(back["now"]["fill"], "rgb(253, 236, 236)");
    // The engine answers a new size with the layout before it, which a reset must not keep.
    let mut seen = serde_json::Value::Null;
    for (ask, wide) in [
        (
            serde_json::json!({"op": "set", "p": "size", "a": 150, "b": 60}),
            150.0,
        ),
        (serde_json::json!({"op": "reset"}), 200.0),
    ] {
        seen = asked(ask)?;
        let ends = Instant::now() + WAIT;
        while seen["now"]["w"].as_f64() != Some(wide) && Instant::now() < ends {
            seen = asked(serde_json::json!({"op": "look"}))?;
        }
        assert_eq!(seen["now"]["w"].as_f64(), Some(wide));
    }
    assert_eq!(seen["was"], seen["now"], "a page put back has no change");
    // A browser ignores a width on words in a line, so a drag of a link's handle did nothing.
    let link = asked(serde_json::json!({"op": "at", "x": 25, "y": 205}))?;
    assert_eq!(link["name"], "a#more");
    let mut wide = asked(serde_json::json!({"op": "set", "p": "size", "a": 150, "b": 60}))?;
    let ends = Instant::now() + WAIT;
    while wide["now"]["w"].as_f64() != Some(150.0) && Instant::now() < ends {
        wide = asked(serde_json::json!({"op": "look"}))?;
    }
    assert_eq!(wide["now"]["w"].as_f64(), Some(150.0));
    let field = asked(serde_json::json!({"op": "field"}))?;
    assert_eq!(
        field,
        serde_json::json!({"field": false}),
        "no field has it"
    );
    page.try_borrow_mut()?
        .apply(&PageInput::Tap { x: 60, y: 315 })?;
    assert_eq!(asked(serde_json::json!({"op": "field"}))?["field"], true);
    Ok(())
}
