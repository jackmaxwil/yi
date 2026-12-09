//! Which OpenRouter hosts a route's next request names, folded from the session's own replies: a
//! host that read the route's cache entry is asked for first, a host a rule convicts is skipped.

/// Why a host is skipped; each is one arm of the [`rule`] table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// It wrote the prompt to the cache and read none of it back.
    CacheCold,
    /// It answered with an overload or a gateway error.
    Failing,
    /// Every tool call it sent failed validation.
    BadToolCalls,
}

/// Strikes in a row that convict a host, the window they must fall in, and the skip's length.
#[derive(Clone, Copy)]
struct Rule {
    fault: Fault,
    after: u32,
    within_ms: u64,
    hold_ms: u64,
    /// Convict only when another host served the route cleanly: the model may be at fault.
    contrast: bool,
    tag: &'static str,
    did: &'static str,
}

const MINUTE_MS: u64 = 60 * 1000;
const HOUR_MS: u64 = 60 * MINUTE_MS;

/// Hosts one route may skip at once, so the router always has some left.
const MAX_SKIPS: usize = 2;
/// Replies a host keeps per route, and the fewest that give it a price.
const SAMPLES: usize = 10;
const MIN_SAMPLES: usize = 3;
/// A host is preferred for price only when it costs at most this share of the current host's
/// price per prompt token and reads at least [`MIN_READ`] of its prompts from cache.
const CHEAPER: f64 = 0.75;
const MIN_READ: f64 = 0.8;

/// The rule table: one row per fault.
fn rule(fault: Fault) -> Rule {
    match fault {
        // Incident: Bedrock serving Kimi and Ergo through OpenRouter wrote the whole prompt on
        // every request and read none back, 329 requests and $199 in 30 days.
        Fault::CacheCold => Rule {
            fault,
            after: 2,
            within_ms: u64::MAX,
            hold_ms: HOUR_MS,
            contrast: false,
            tag: "cache",
            did: "wrote the whole prompt to the cache and read none of it back",
        },
        Fault::Failing => Rule {
            fault,
            after: 2,
            within_ms: 10 * MINUTE_MS,
            hold_ms: 30 * MINUTE_MS,
            contrast: false,
            tag: "route",
            did: "failed with an overload or a gateway error",
        },
        Fault::BadToolCalls => Rule {
            fault,
            after: 3,
            within_ms: u64::MAX,
            hold_ms: HOUR_MS,
            contrast: true,
            tag: "route",
            did: "sent only tool calls that failed validation",
        },
    }
}

/// A host named to a router for the route that earned it, until when.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Hold {
    upstream: String,
    route: String,
    until: u64,
}

impl Hold {
    fn live(&self, now: u64, route: &str) -> bool {
        self.route == route && now < self.until
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Sample {
    route: String,
    upstream: String,
    prompt: u64,
    read: u64,
    cost: f64,
    at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Strike {
    fault: Fault,
    route: String,
    upstream: String,
    count: u32,
    first_at: u64,
}

/// The holds a session has earned: one preferred host and at most [`MAX_SKIPS`] skipped hosts
/// per route. A skip outlives a compaction and a route change; the preference does not.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HostBook {
    prefer: Option<Hold>,
    /// Each host's last [`SAMPLES`] replies per route: what it costs and whether it reads.
    samples: Vec<Sample>,
    skips: Vec<(Fault, Hold)>,
    strikes: Vec<Strike>,
    /// Hosts that served a route cleanly, per fault: the contrast a [`Rule::contrast`] needs.
    clean: Vec<(Fault, String, String)>,
    warned: Vec<(Fault, String)>,
    /// Faults a second host repeated on a route, until when: the route's own, so no host is
    /// convicted of them meanwhile.
    blamed: Vec<(Fault, String, u64)>,
}

impl HostBook {
    /// The host `route`'s request at `now` asks for first.
    pub fn preferred(&self, now: u64, route: &str) -> Option<&str> {
        self.prefer
            .as_ref()
            .filter(|hold| hold.live(now, route))
            .map(|hold| hold.upstream.as_str())
    }

    /// The hosts `route`'s request at `now` asks the router to skip.
    pub fn skipped(&self, now: u64, route: &str) -> Vec<&str> {
        self.skips
            .iter()
            .filter(|(_, hold)| hold.live(now, route))
            .map(|(_, hold)| hold.upstream.as_str())
            .collect()
    }

    /// Asks for `upstream` first on `route` for `hold_ms`, unless it is skipped there; `why`
    /// names the evidence in no more than a clause.
    pub fn prefer(
        &mut self,
        route: &str,
        upstream: &str,
        at: u64,
        hold_ms: u64,
        why: &str,
    ) -> Option<String> {
        if self.skipped(at, route).contains(&upstream) || self.preferred(at, route).is_some() {
            return None;
        }
        self.prefer = Some(hold(route, upstream, at, hold_ms));
        Some(format!(
            "[route] {route} {why}; for the next {} minutes it asks OpenRouter for {upstream} first, fallbacks allowed, unless the routing config sets its own order.",
            hold_ms / MINUTE_MS,
        ))
    }

    pub fn is_empty(&self) -> bool {
        self.prefer.is_none() && self.skips.is_empty() && self.samples.is_empty()
    }

    /// A whole reply from `upstream`: its price and reads join the host's samples, and a host
    /// that reads its cache and costs at most [`CHEAPER`] of this one's price is asked for first.
    pub fn served(
        &mut self,
        route: &str,
        upstream: &str,
        (prompt, read): (u64, u64),
        cost: f64,
        at: u64,
    ) -> Option<String> {
        self.samples.push(Sample {
            route: route.to_owned(),
            upstream: upstream.to_owned(),
            prompt,
            read,
            cost,
            at,
        });
        self.trim_samples();
        let current = self.price(route, upstream)?;
        let skipped = self.skipped(at, route);
        let best = (self.samples.iter())
            .filter(|sample| sample.route == route && sample.upstream != upstream)
            .map(|sample| sample.upstream.as_str())
            .filter(|host| !skipped.contains(host))
            .filter_map(|host| self.price(route, host).map(|price| (host, price)))
            .filter(|(_, (_, reads))| *reads >= MIN_READ)
            .min_by(|a, b| a.1.0.total_cmp(&b.1.0))?;
        let (host, (per_million, _)) = best;
        if per_million > current.0 * CHEAPER || self.preferred(at, route) == Some(host) {
            return None;
        }
        let host = host.to_owned();
        self.prefer = Some(hold(route, &host, at, HOUR_MS));
        Some(format!(
            "[route] {route} cost ${:.3} per million prompt tokens on {upstream} and ${per_million:.3} on {host}, which reads its cache; for the next 60 minutes it asks OpenRouter for {host} first, fallbacks allowed, unless the routing config sets its own order.",
            current.0,
        ))
    }

    /// Dollars per million prompt tokens and the share read from cache, once `upstream` has
    /// [`MIN_SAMPLES`] replies on `route`.
    fn price(&self, route: &str, upstream: &str) -> Option<(f64, f64)> {
        let (count, prompt, read, cost) = (self.samples.iter())
            .filter(|sample| sample.route == route && sample.upstream == upstream)
            .fold((0usize, 0u64, 0u64, 0.0f64), |(n, p, r, c), sample| {
                (
                    n.saturating_add(1),
                    p.saturating_add(sample.prompt),
                    r.saturating_add(sample.read),
                    c + sample.cost,
                )
            });
        let prompt = (count >= MIN_SAMPLES && prompt > 0).then_some(prompt as f64)?;
        Some((cost / prompt * 1e6, read as f64 / prompt))
    }

    /// Keeps each host's newest [`SAMPLES`] replies per route.
    fn trim_samples(&mut self) {
        self.samples.sort_by(|a, b| b.at.cmp(&a.at));
        let mut kept: Vec<(String, String, usize)> = Vec::new();
        self.samples.retain(|sample| {
            let index = kept
                .iter()
                .position(|(r, u, _)| *r == sample.route && *u == sample.upstream);
            match index.and_then(|index| kept.get_mut(index)) {
                Some((_, _, n)) if *n >= SAMPLES => false,
                Some((_, _, n)) => {
                    *n = n.saturating_add(1);
                    true
                }
                None => {
                    kept.push((sample.route.clone(), sample.upstream.clone(), 1));
                    true
                }
            }
        });
    }

    /// Takes `other`'s live skips at `now` and its samples: another session's evidence about a
    /// host holds here.
    pub fn adopt(&mut self, other: &HostBook, now: u64) {
        self.samples.extend(other.samples.iter().cloned());
        self.trim_samples();
        for clean in &other.clean {
            if !self.clean.contains(clean) {
                self.clean.push(clean.clone());
            }
        }
        for (fault, hold) in &other.skips {
            let known = (self.skips.iter())
                .any(|(_, held)| held.route == hold.route && held.upstream == hold.upstream);
            if now < hold.until && !known && self.skipped(now, &hold.route).len() < MAX_SKIPS {
                self.skips.push((*fault, hold.clone()));
            }
        }
    }

    pub fn drop_prefer(&mut self) {
        self.prefer = None;
    }

    /// A clean outcome of the kind `fault` watches: the host's strikes start over, and it now
    /// stands as the route's contrast.
    pub fn clean(&mut self, fault: Fault, route: &str, upstream: &str) {
        self.strikes.retain(|strike| {
            !(strike.fault == fault && strike.route == route && strike.upstream == upstream)
        });
        let known = (self.clean.iter()).any(|(f, r, u)| *f == fault && r == route && u == upstream);
        if !known {
            self.clean
                .push((fault, route.to_owned(), upstream.to_owned()));
        }
    }

    /// A bad outcome; the notice when it convicts the host, or when a conviction is withheld.
    pub fn strike(&mut self, fault: Fault, route: &str, upstream: &str, at: u64) -> Option<String> {
        let rule = rule(fault);
        let index = self.strikes.iter().position(|strike| {
            strike.fault == fault && strike.route == route && strike.upstream == upstream
        });
        let strike = match index.and_then(|index| self.strikes.get_mut(index)) {
            Some(strike) if at.saturating_sub(strike.first_at) <= rule.within_ms => {
                strike.count = strike.count.saturating_add(1);
                strike.clone()
            }
            Some(strike) => {
                (strike.count, strike.first_at) = (1, at);
                strike.clone()
            }
            None => {
                let strike = Strike {
                    fault,
                    route: route.to_owned(),
                    upstream: upstream.to_owned(),
                    count: 1,
                    first_at: at,
                };
                self.strikes.push(strike.clone());
                strike
            }
        };
        if strike.count < rule.after {
            return None;
        }
        // Invariant: every verdict spends its run, so a withheld one is judged again after
        // `after` more strikes rather than never.
        self.strikes.retain(|held| {
            !(held.fault == fault && held.route == route && held.upstream == upstream)
        });
        self.convict(rule, &strike, at)
    }

    /// Invariant: a fault a second host repeats is the route's, not a host's, so it lifts the
    /// first skip rather than adding one; a route never skips more than [`MAX_SKIPS`] hosts.
    fn convict(&mut self, rule: Rule, strike: &Strike, at: u64) -> Option<String> {
        let (route, upstream) = (strike.route.as_str(), strike.upstream.as_str());
        let same =
            (self.skips.iter()).any(|(fault, hold)| *fault == rule.fault && hold.live(at, route));
        let blamed = (self.blamed.iter())
            .any(|(fault, blamed, until)| *fault == rule.fault && blamed == route && at < *until);
        if blamed {
            return None;
        }
        if same {
            self.skips.retain(|(fault, hold)| {
                *fault != rule.fault || !hold.live(at, route) || hold.upstream == upstream
            });
            self.blamed.push((
                rule.fault,
                route.to_owned(),
                at.saturating_add(rule.hold_ms),
            ));
            return None;
        }
        let contrast =
            (self.clean.iter()).any(|(f, r, u)| *f == rule.fault && r == route && u != upstream);
        if rule.contrast && !contrast {
            let first = !self
                .warned
                .iter()
                .any(|(f, r)| *f == rule.fault && r == route);
            self.warned.push((rule.fault, route.to_owned()));
            return first.then(|| format!(
                "[{}] On {route}, {upstream} {} {} times in a row; no other host served this route cleanly, so the model may be at fault and the host is not skipped.",
                rule.tag, rule.did, rule.after,
            ));
        }
        if self.skipped(at, route).len() >= MAX_SKIPS {
            return None;
        }
        if self.preferred(at, route) == Some(upstream) {
            self.prefer = None;
        }
        self.skips
            .push((rule.fault, hold(route, upstream, at, rule.hold_ms)));
        Some(format!(
            "[{}] On {route}, {upstream} {} {} times in a row; for the next {} minutes OpenRouter is asked to skip it, unless the routing config names its own hosts.",
            rule.tag,
            rule.did,
            rule.after,
            rule.hold_ms / MINUTE_MS,
        ))
    }
}

fn hold(route: &str, upstream: &str, at: u64, hold_ms: u64) -> Hold {
    Hold {
        upstream: upstream.to_owned(),
        route: route.to_owned(),
        until: at.saturating_add(hold_ms),
    }
}
