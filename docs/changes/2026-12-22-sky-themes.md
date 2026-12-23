---
version: 0.1575.0
issue: Closes #3164
shares: #3165 the phone's rustix feature and page answers there, the sky's clock and the Rune pin here; the lines merge cleanly
shares: #3141 the desktop's language crate there, the Rune pin here; the lines merge cleanly
ledger~: desktop app | a finished tool row is built once and kept until its call | seventeen themes draw a moving sky in the gradient's place (auroras, eclipses, planet limbs, dawns, eddies and galaxies), painted off the main thread and shared by every window, resting while no Yi window is in front and still under reduced motion; every tier of text keeps its WCAG target over every pixel of each (`theme::wash::tests::every_tier_of_text_keeps_its_contrast_over_every_pixel_of_the_sky`, `theme::wash::tests::a_sky_rests_while_no_window_is_in_front_and_goes_on_from_there`, T0); a finished tool row is built once and kept until its call
cut: none desktop/Cargo.toml
---

Settings, Theme lists sixteen skies on the Mac and the phone, and Yi Dark has one of its own. Each
is modelled on something real and is plain data in `theme/wash/scenes.rs`: a palette, a light, and
the bodies, glows, auroras and swirls it shines on. A worker paints the picture small four times a
second through a seamless eight-minute loop, with grain and dither so no edge or band is hard.

A theme names its sky with `wash.scene`; its colours are derived from the sky's palette. The sky's
brightness is capped so body text keeps 7:1, secondary text 4.5:1 and faint text 3:1 over every
pixel, and every word carries a soft halo of the sky's base colour, which is what lets a bright sky
stay bright. The halo is one new call in the Rune fork, pinned here.
