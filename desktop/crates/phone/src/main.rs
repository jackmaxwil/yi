//! Yi on iPhone and iPad.
#![forbid(unsafe_code)]
#![deny(clippy::string_slice)]

fn main() {
    yi_phone::root::app(true).run();
}
