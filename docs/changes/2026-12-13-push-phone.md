---
issue: Refs #2847
cut: none desktop/crates/phone/src/hosts.rs
---
The phone registers for pushes and opens the session a push names, once a gateway is named. After a host is joined and its link is up, the app gives it the Apple token with `_yi/push_register`, once per host and token and counted as given only when the host answers yes; a refusal is shown on the Hosts screen and tried again on the next link-up. A tapped alert carrying `yi://session/<host>/<id>` is recorded by `push::open` and acted on in the phone's poll once the app is unlocked: it joins that host if needed, matched by the name the host gave itself, and shows that session; joining another host by hand drops the tap. A link for a host this device is not paired with, one two hosts share, or with a malformed id, opens the Hosts screen with the reason. A push has no Allow button.

No gateway is named yet (#2846), so `push::GATEWAY` is none: the app asks for no token and registers nothing, because a host accepts any `https://` gateway and a guessed name would give its pushes to whoever registers it. The app's face-check lock gates both: a tap and a registration wait while it is shut, so a push tapped at launch is acted on only after the check. The host's half landed with #2868; this is the phone's.
