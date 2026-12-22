---
version: 0.1558.0
decisions: D912
issue: Refs #3068
growth: +20 the fix is two builder lines and a loopback guard; nothing was deleted, and no second mechanism was added, since the proxy decision already lived in proxy_for
decision: a request client never takes a proxy from its own environment, and a host on this machine is never proxied | ureq's implicit environment proxy captured 127.0.0.1, so a token refresh to a local endpoint went to the proxy and a user's local relay was unreachable | revert by restoring try_proxy_from_env(true) in both builders and dropping the loopback guard from proxy_for
raise: tests +120
raise: crate ai +19
raise: comments +2, crate oauth +1
---
Two wire tests failed on a machine with `HTTP_PROXY` set: `kimi_wire::every_agent_identifies_as_yi_and_a_profile_header_replaces_it` failed with `token request failed: http://127.0.0.1:55696/token: status code 501`, and `oauth::an_expired_claude_login_is_refreshed_before_it_is_sent` failed with `stale-tok` where `fresh-tok` was expected. Both pass with the proxy variables removed, so the failure was not in the code under test: the HTTP client was reading the environment itself.

Both builders now refuse the environment's proxy (`try_proxy_from_env(false)`), so the only proxy a request takes is the one Yi resolved and passed down. `ProxyConfig::proxy_for` also answers `None` for `localhost`, `127.*` and `::1`, whatever `no_proxy` says, because a relay behind a proxy cannot be reached at all. That second half is the user-visible one: a local model server such as `http://127.0.0.1:31337/v1` was being sent to the proxy whenever `HTTP_PROXY` was set.

The regression is the two wire tests, plus `proxy_bypass::a_configured_proxy_does_not_capture_a_loopback_request`, which sends a request to a loopback server through a configured proxy and requires the loopback server to answer.
