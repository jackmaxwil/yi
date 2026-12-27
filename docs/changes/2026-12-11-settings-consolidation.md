---
version: 0.1434.0
issue: 2895
ledger~: console settings pane | a Session tab over the session's live ACP options | the Session tab is gone: the tab that owns a value shows this session's live one, Enter writes the session, d writes the default, and a daemon option with no row is listed on the Models tab as this session's (`drive::the_models_tab_sets_this_session_then_the_default`, T2)
cut: crates/console/src/settings.rs | pub const SESSION: usize = 0; | the Session tab is gone; each value sits on the tab that owns it
cut: crates/console/src/settings.rs | if settings.tab == SESSION { | the page no longer draws a table over the daemon's live options
cut: crates/console/tests/drive.rs | fn the_session_tab_sets_the_live_option_and_makes_it_the_default() -> TestResult { | replaced by the Models tab test that sets this session and then the default
cut: none crates/console/src/settings/models.rs
shares: #2818 the settings gear's action arm is the one line this branch changes in app.rs
---
The console's settings page drew the same three values twice: the Session tab listed this session's model, thinking level and permission mode, and the Models and Permissions tabs held the defaults those start from, so one setting had two places and one click on the first silently stepped a model.

The Session tab is gone. A value lives on the tab that owns it: the row or card shows the session's live value when it differs from the stored one, Enter writes this session, `d` writes the default, and a daemon option the page has no row for is listed on the Models tab as this session's rather than disappearing with the tab that used to list everything.

The branch cuts 8 lines of code over src and tests, and the whole diff is flat once this note is counted. The card renderer needed the session value threaded through four signatures, which is where the larger saving went.
