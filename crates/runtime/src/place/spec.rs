//! What a cell asks a box to be: the typed spec, and what in it needs a person's yes.

use serde_json::{Map, Value};

use super::{
    MAX_CPUS, MAX_MEMORY_MIB, NAME_MAX, free_port, random_hex, strings, valid_name, valid_rule,
};
use crate::args::Args;
use crate::node::Image;

pub(super) enum Egress {
    Open,
    Off,
    Only(Vec<String>),
}

pub(super) struct Spec {
    pub(super) name: String,
    pub(super) image: Image,
    pub(super) cpus: Option<u64>,
    pub(super) memory_mib: Option<u64>,
    pub(super) lane: bool,
    pub(super) env: Vec<(String, String)>,
    pub(super) ports: Vec<(u16, u16)>,
    pub(super) egress: Egress,
    pub(super) host: String,
}

impl Spec {
    pub(super) fn widening(&self) -> Vec<String> {
        let mut reasons = Vec::new();
        if self.host != crate::node::LOCAL_HOST {
            reasons.push(format!("it runs on {}, another machine", self.host));
        }
        if matches!(self.egress, Egress::Open) {
            reasons.push("it can reach the whole internet from inside".to_owned());
        }
        if !self.ports.is_empty() {
            let ports: Vec<String> = self
                .ports
                .iter()
                .map(|(host, _)| host.to_string())
                .collect();
            reasons.push(format!(
                "it publishes port {} on every interface of this machine, which the LAN can reach",
                ports.join(", ")
            ));
        }
        if self.memory_mib.is_some_and(|mib| mib > MAX_MEMORY_MIB) {
            reasons.push(format!(
                "it asks for more than {MAX_MEMORY_MIB} MiB of memory"
            ));
        }
        if self.cpus.is_some_and(|cpus| cpus > MAX_CPUS) {
            reasons.push(format!("it asks for more than {MAX_CPUS} cpus"));
        }
        reasons
    }
}

pub(super) fn spec_of(payload: &Map<String, Value>) -> Result<Spec, String> {
    let image = Image::new(payload.str_of("image").unwrap_or_default()).map_err(|why| {
        why.replace("isolation \"container:", "place image \"")
            .replace('"', "")
    })?;
    let name = match payload.str_of("name") {
        Some(name) if valid_name(name) => name.to_owned(),
        Some(name) => {
            return Err(format!(
                "place: name {name:?} takes letters, digits, '_', '.', '-', starting with a letter or digit, up to {NAME_MAX} characters"
            ));
        }
        None => format!("box-{}", random_hex(3)?),
    };
    let egress = match (payload.bool_of("network"), payload.get("allow_net")) {
        (Some(false), None) => Egress::Off,
        (Some(false), Some(_)) => return Err("place: allow_net needs the network on".to_owned()),
        (_, Some(_)) => {
            let rules = strings(payload, "allow_net")?;
            if let Some(bad) = rules.iter().find(|rule| !valid_rule(rule)) {
                return Err(format!(
                    "place: allow_net rule {bad:?} is not a host, *.suffix, IPv4 or CIDR"
                ));
            }
            match rules.is_empty() {
                true => Egress::Off,
                false => Egress::Only(rules),
            }
        }
        (_, None) => Egress::Open,
    };
    let mut env = Vec::new();
    for (key, value) in payload
        .get("env")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        let value = value.as_str().ok_or("place: env values are strings")?;
        let plain = !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !plain || value.contains('\0') {
            return Err(format!(
                "place: env name {key:?} takes letters, digits and '_'"
            ));
        }
        env.push((key.clone(), value.to_owned()));
    }
    let mut ports = Vec::new();
    for pair in payload
        .get("ports")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let (host, guest) = match pair.as_array().map(Vec::as_slice) {
            Some([host, guest]) => (host.as_u64(), guest.as_u64()),
            _ => (None, None),
        };
        let guest = guest
            .and_then(|port| u16::try_from(port).ok())
            .filter(|port| *port > 0);
        let host = host.and_then(|port| u16::try_from(port).ok());
        let (Some(host), Some(guest)) = (host, guest) else {
            return Err(
                "place: ports is a list of [host, box] pairs, host 0 for a free one".to_owned(),
            );
        };
        ports.push((if host == 0 { free_port()? } else { host }, guest));
    }
    Ok(Spec {
        name,
        image,
        cpus: payload
            .u64_of("cpus")
            .filter(|cpus| (1..=16).contains(cpus)),
        memory_mib: payload.u64_of("memory_mib").filter(|mib| *mib >= 128),
        lane: payload.bool_of("lane").unwrap_or(false),
        env,
        ports,
        egress,
        host: payload
            .str_of("on")
            .map_or_else(super::hosts::default_host, str::to_owned),
    })
}
