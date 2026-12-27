use std::cell::Cell;
use std::error::Error;

use rune::{Cx, El, Env, Runtime, col};

use super::{BadPicture, MAX_PIXELS, MAX_SIDE, Screen, decode, decode_jpeg, surface};
use crate::screen::input::{Input, Point};

struct State {
    screen: Screen,
    views: Cell<u32>,
    seen: Vec<Input>,
}

fn view(state: &State, _cx: &mut Cx<State>) -> El {
    state.views.set(state.views.get().saturating_add(1));
    let on = |s: &mut State, input: Input| s.seen.push(input);
    col()
        .w_full()
        .h_full()
        .pl(40.0)
        .pt(30.0)
        .child(surface("screen", &state.screen, on))
}

fn runtime(size: (f32, f32)) -> Runtime<State> {
    let state = State {
        screen: Screen::default(),
        views: Cell::new(0),
        seen: Vec::new(),
    };
    Runtime::new(state, view, size, Env::new(true, 1.0))
}

#[test]
fn a_frame_pushed_from_a_thread_reaches_the_surface_without_a_view_run()
-> Result<(), Box<dyn Error>> {
    let mut rt = runtime((440.0, 330.0));
    // The first layout reports the box's size, which runs the view once more.
    rt.frame(0.016);
    rt.frame(0.016);
    let views = rt.state.views.get();
    let screen = rt.state.screen.clone();
    let pushed = std::thread::spawn(move || screen.push(4, 2, vec![255; 32]));
    pushed.join().map_err(|_| "the pushing thread died")??;
    rt.frame(0.016);
    assert_eq!(rt.state.screen.size(), Some((4, 2)));
    assert_eq!(
        rt.state.views.get(),
        views,
        "a picture must not run the view"
    );
    Ok(())
}

#[test]
fn a_picture_of_the_wrong_length_is_refused_not_drawn() -> Result<(), Box<dyn Error>> {
    let screen = Screen::default();
    let refused = screen.push(4, 2, vec![0; 31]);
    assert_eq!(
        refused,
        Err(BadPicture::Length {
            wanted: 32,
            got: 31
        })
    );
    assert_eq!(
        screen.push(0, 2, Vec::new()),
        Err(BadPicture::Size {
            width: 0,
            height: 2
        })
    );
    assert_eq!(screen.size(), None);
    Ok(())
}

/// The box is the window less the 40 by 30 offset; a 200 by 100 picture is fitted inside it.
#[test]
fn a_press_inside_the_fitted_picture_maps_to_its_page_point() -> Result<(), Box<dyn Error>> {
    for (window, scale) in [((440.0, 330.0), 2.0), ((240.0, 230.0), 1.0)] {
        let mut rt = runtime(window);
        rt.state.screen.push(200, 100, vec![255; 200 * 100 * 4])?;
        rt.frame(0.016);
        rt.state.seen.clear();
        let (x, y) = (40.0 + 150.25 * scale, 30.0 + 60.25 * scale);
        rt.pointer_down(x, y);
        rt.frame(0.016);
        rt.pointer_up(x, y);
        rt.frame(0.016);
        let pressed = rt.state.seen.iter().find(|i| matches!(i, Input::Press(_)));
        assert_eq!(
            pressed,
            Some(&Input::Press(Point { x: 150, y: 60 })),
            "at {window:?}"
        );
    }
    Ok(())
}

/// A frame Chrome wrote: a 40 by 30 page of four colour blocks, by headless Chrome's screenshot.
const QUAD: &[u8] = include_bytes!("quad.png");
/// A 400 by 240 page at 2x: a gradient, text and bars, by headless Chrome's screenshot.
const PAGE: &[u8] = include_bytes!("page.png");

#[test]
fn a_chrome_frame_decodes_to_the_colours_it_shows() -> Result<(), Box<dyn Error>> {
    let frame = decode(QUAD)?;
    assert_eq!((frame.width, frame.height), (40, 30));
    let at = |x: usize, y: usize| frame.rgba.get((y * 40 + x) * 4..(y * 40 + x) * 4 + 4);
    assert_eq!(at(5, 5), Some(&[255, 0, 0, 255][..]));
    assert_eq!(at(30, 5), Some(&[0, 255, 0, 255][..]));
    assert_eq!(at(5, 20), Some(&[0, 0, 255, 255][..]));
    assert_eq!(at(30, 20), Some(&[255, 255, 255, 255][..]));
    Ok(())
}

/// The reference is the same file turned to BMP by macOS `sips`, its RGB bytes hashed (FNV-1a).
#[test]
fn a_life_sized_frame_matches_a_second_decoder_byte_for_byte() -> Result<(), Box<dyn Error>> {
    let frame = decode(PAGE)?;
    assert_eq!((frame.width, frame.height), (400, 240));
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for pixel in frame.rgba.as_chunks::<4>().0 {
        for byte in pixel.iter().take(3) {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    assert_eq!(hash, 0x54f5_b574_23d6_412c);
    Ok(())
}

#[test]
fn a_cut_or_damaged_frame_is_refused_not_read_past() -> Result<(), Box<dyn Error>> {
    let half = PAGE.get(..PAGE.len() / 2).ok_or("short fixture")?;
    let screen = Screen::default();
    assert!(screen.push_picture(half).is_err());
    let mut flipped = PAGE.to_vec();
    if let Some(byte) = flipped.get_mut(PAGE.len() / 2) {
        *byte ^= 0xff;
    }
    let _ = screen.push_picture(&flipped);
    let gif = screen.push_picture(b"GIF89a");
    assert!(matches!(gif, Err(BadPicture::Damaged(_))), "{gif:?}");
    screen.push_picture(QUAD)?;
    assert_eq!(screen.size(), Some((40, 30)));
    Ok(())
}

/// A frame that is only its header: 8-bit RGBA of `width` by `height`, with a true checksum.
fn claims(width: u32, height: u32) -> Vec<u8> {
    let mut chunk = b"IHDR".to_vec();
    chunk.extend(width.to_be_bytes());
    chunk.extend(height.to_be_bytes());
    chunk.extend([8, 6, 0, 0, 0]);
    let mut crc = u32::MAX;
    for byte in &chunk {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\r".to_vec();
    png.extend(chunk);
    png.extend((!crc).to_be_bytes());
    png
}

/// The cap is on what the header claims, so nothing is allocated for a frame past it: one at
/// the cap is read on (and found cut short), one row past it is refused for its size.
#[test]
fn a_frame_one_row_past_the_pixel_cap_is_refused_for_its_size() -> Result<(), Box<dyn Error>> {
    let rows = u32::try_from(MAX_PIXELS / u64::from(MAX_SIDE))?;
    assert_eq!(u64::from(MAX_SIDE) * u64::from(rows), MAX_PIXELS);
    let at = decode(&claims(MAX_SIDE, rows));
    assert!(
        matches!(at, Err(BadPicture::Damaged(_))),
        "at the cap: {at:?}"
    );
    let (width, height) = (MAX_SIDE, rows + 1);
    let past = decode(&claims(width, height));
    assert_eq!(past, Err(BadPicture::Size { width, height }));
    let (width, height) = (MAX_SIDE + 1, 1);
    let wide = decode(&claims(width, height));
    assert_eq!(wide, Err(BadPicture::Size { width, height }));
    Ok(())
}

/// One JPEG frame of a 390 by 700 page that is a photograph, as the pinned page engine sent it
/// to a far client: written by `yi-runtime`'s journey `a_tap_on_a_photo_page_is_answered_over_a_held_link`.
const PHOTO: &[u8] = include_bytes!("photo.jpg");

/// Dies with a JPEG frame drawn in the wrong colours, size or channel order. The reference
/// is the same file turned to BMP by macOS `sips`: its channel sums, whole and for one block.
#[test]
fn a_jpeg_frame_decodes_to_what_a_second_decoder_shows() -> Result<(), Box<dyn Error>> {
    let frame = decode_jpeg(PHOTO)?;
    assert_eq!((frame.width, frame.height), (390, 700));
    assert_eq!(frame.rgba.len(), 390 * 700 * 4);
    let (mut sums, mut block) = ([0u64; 3], [0u64; 3]);
    for (at, pixel) in frame.rgba.as_chunks::<4>().0.iter().enumerate() {
        let (x, y) = (at % 390, at / 390);
        assert_eq!(pixel[3], 255, "a frame is opaque");
        for (channel, value) in pixel.iter().take(3).enumerate() {
            sums[channel] += u64::from(*value);
            if (300..316).contains(&x) && (500..516).contains(&y) {
                block[channel] += u64::from(*value);
            }
        }
    }
    for (ours, theirs) in sums.iter().zip([36_756_476u64, 35_781_435, 45_232_604]) {
        assert!(ours.abs_diff(theirs) * 200 < theirs, "sums {sums:?}");
    }
    for (ours, theirs) in block.iter().zip([49_623u64, 41_827, 41_323]) {
        assert!(ours.abs_diff(theirs) < 3 * 256, "block {block:?}");
    }
    Ok(())
}

/// Dies with a JPEG cut short drawn as a picture, a frame's kind read from anything but its
/// own first bytes, or a JPEG that claims more than a screen may hold decoded anyway.
#[test]
fn a_frame_is_read_as_what_its_bytes_say_and_a_bad_jpeg_is_refused() -> Result<(), Box<dyn Error>> {
    let screen = Screen::default();
    screen.push_picture(PHOTO)?;
    assert_eq!(screen.size(), Some((390, 700)));
    screen.push_picture(QUAD)?;
    assert_eq!(screen.size(), Some((40, 30)), "a PNG after a JPEG");
    let cut = PHOTO.get(..PHOTO.len() / 2).ok_or("short fixture")?;
    let damaged = screen.push_picture(cut);
    assert!(matches!(damaged, Err(BadPicture::Damaged(_))));
    let said = damaged.map_err(|why| why.to_string());
    assert!(said.is_err_and(|why| why.starts_with("the picture did not read: ")));
    assert_eq!(
        screen.size(),
        Some((40, 30)),
        "a refused frame draws nothing"
    );
    // The frame segment's height and width, both set past what a side may be.
    let at = PHOTO
        .windows(2)
        .position(|pair| pair == [0xFF, 0xC0])
        .ok_or("no frame segment")?;
    let mut huge = PHOTO.to_vec();
    for byte in huge.get_mut(at + 5..at + 9).ok_or("short segment")? {
        *byte = 0xFF;
    }
    assert!(decode_jpeg(&huge).is_err(), "65,535 a side was decoded");
    Ok(())
}

/// A finger's drag was presses and moves, which a page on a phone's host has no use for: it
/// never scrolled.
#[test]
fn a_finger_scrolls_what_it_drags_and_presses_only_where_it_did_not_travel()
-> Result<(), Box<dyn Error>> {
    use rune::TouchPhase::{Ended, Moved, Started};
    let mut rt = runtime((440.0, 330.0));
    rt.state.screen.push(200, 100, vec![255; 200 * 100 * 4])?;
    rt.frame(0.016);
    rt.state.seen.clear();
    let touch = |rt: &mut Runtime<State>, id, points: &[(f32, f32)]| {
        for (at, (x, y)) in points.iter().enumerate() {
            let phase = match at {
                0 => Started,
                at if at + 1 == points.len() => Ended,
                _ => Moved,
            };
            rt.touch(id, phase, *x, *y, id as f64 + at as f64 * 0.02);
            rt.frame(0.016);
        }
        std::mem::take(&mut rt.state.seen)
    };
    let dragged = touch(
        &mut rt,
        1,
        &[
            (140.0, 200.0),
            (141.0, 170.0),
            (140.0, 130.0),
            (140.0, 130.0),
        ],
    );
    let scrolled = dragged.iter().filter_map(|input| match input {
        Input::Wheel { dx, dy } => Some((*dx, *dy)),
        _ => None,
    });
    let scrolled = scrolled.fold((0, 0), |sum, by| (sum.0 + by.0, sum.1 + by.1));
    assert_eq!(scrolled, (0, -70), "all the way it went: {dragged:?}");
    let presses = |seen: &[Input]| seen.iter().any(|i| matches!(i, Input::Press(_)));
    assert!(!presses(&dragged), "a scroll presses nothing: {dragged:?}");

    let at = Point { x: 50, y: 85 };
    let tapped = touch(
        &mut rt,
        2,
        &[(140.0, 200.0), (142.0, 201.0), (140.0, 200.0)],
    );
    assert!(
        tapped.ends_with(&[Input::Press(at), Input::Release(at)]),
        "{tapped:?}"
    );
    Ok(())
}

/// Dies with a page's marks and taps jumping when a sharper frame of it comes, or with a page
/// drawn at one pixel a point on a display that has three.
#[test]
fn a_page_keeps_its_points_however_sharp_its_frame_is() -> Result<(), Box<dyn Error>> {
    let screen = Screen::default();
    screen.push_page(QUAD, 20)?;
    assert_eq!(
        screen.size(),
        Some((20, 15)),
        "40 by 30 pixels, two a point"
    );
    screen.push_page(PHOTO, 20)?;
    assert_eq!(screen.size().map(|(wide, _)| wide), Some(20));
    assert_eq!(screen.glass(), 0, "not laid out yet");
    let state = State {
        screen,
        views: Cell::new(0),
        seen: Vec::new(),
    };
    let mut rt = Runtime::new(state, view, (440.0, 330.0), Env::new(true, 3.0));
    rt.frame(0.016);
    rt.frame(0.016);
    let all = rt.elements();
    let page = all.iter().find(|e| e.key.as_deref() == Some("screen"));
    let wide = page.ok_or("no surface")?.rect[2];
    assert_eq!(rt.state.screen.glass(), (wide * 3.0).round() as u32);
    Ok(())
}
