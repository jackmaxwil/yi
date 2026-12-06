use super::{AgentSession, Arc};
use yi_types::secret::{Custody, SecretName};

impl AgentSession {
    pub fn set_secret_broker(&self, broker: crate::secret::SecretBroker) {
        if let Ok(mut slot) = self.secret_broker.lock() {
            *slot = Some(Arc::new(broker));
        }
    }

    pub(super) fn capture_secrets(&self, text: &str) -> String {
        let hits = yi_tools::find_secrets(text);
        if hits.is_empty() {
            return text.to_owned();
        }
        let Ok(broker) = self.secret_broker() else {
            return text.to_owned();
        };
        let mut replacements = Vec::new();
        for hit in hits {
            let value = text.get(hit.start..hit.end).unwrap_or_default();
            if value.len() < 8 {
                continue;
            }
            let base = match hit.kind {
                "github-token" => "github.token",
                "aws-key" => "aws.key",
                "slack-token" => "slack.token",
                "google-key" => "google.key",
                "jwt" => "jwt",
                _ => "api.key",
            };
            let existing = broker.names().unwrap_or_default();
            let mut name = base.to_owned();
            let mut suffix = 2_u32;
            while existing.iter().any(|known| known.0 == name) {
                name = format!("{base}.{suffix}");
                suffix = suffix.saturating_add(1);
            }
            if broker.put(&name, value).is_err() {
                continue;
            }
            let (host, header) = match hit.kind {
                "github-token" => (
                    Some("api.github.com".to_owned()),
                    Some("Authorization: token {}".to_owned()),
                ),
                "slack-token" => (
                    Some("slack.com".to_owned()),
                    Some("Authorization: Bearer {}".to_owned()),
                ),
                "google-key" => (
                    Some("generativelanguage.googleapis.com".to_owned()),
                    Some("x-goog-api-key: {}".to_owned()),
                ),
                _ => (None, None),
            };
            let title = format!("Use the pasted secret {name}");
            let description = format!(
                "saved {name} ({} chars, starts {}). Allow this session to use it? [y/N]",
                value.len(),
                value.chars().take(4).collect::<String>()
            );
            let consent = self
                .permission_broker()
                .is_some_and(|broker| broker.ask_secret(&title, &description));
            let custody = if consent && host.is_some() {
                Custody::Wire
            } else if consent {
                Custody::Box
            } else {
                Custody::Never
            };
            let _ = broker.grant(&name, custody, host, header);
            replacements.push((hit.start, hit.end, format!("{{{{secret:{name}}}}}")));
        }
        let mut masked = text.to_owned();
        for (start, end, replacement) in replacements.into_iter().rev() {
            masked.replace_range(start..end, &replacement);
        }
        masked
    }

    pub fn secret_broker(
        &self,
    ) -> Result<Arc<crate::secret::SecretBroker>, crate::secret::SecretError> {
        let mut slot = self
            .secret_broker
            .lock()
            .map_err(|_| crate::secret::SecretError::Refused("broker lock poisoned".to_owned()))?;
        if let Some(broker) = slot.as_ref() {
            return Ok(Arc::clone(broker));
        }
        let home = yi_tools::plugin::home().ok_or(crate::secret::SecretError::NoHome)?;
        let broker = Arc::new(crate::secret::SecretBroker::spawn(&home)?);
        *slot = Some(Arc::clone(&broker));
        Ok(broker)
    }

    /// A value from the secret card: the broker takes it, the keychain keeps it, and the
    /// caller gets one line naming the name, its size and where it may go.
    pub fn keep_secret(&self, name: &str, value: &str) -> Result<String, String> {
        let name = SecretName::parse(name)?;
        let name = name.as_str();
        let value = value.trim();
        if value.is_empty() {
            return Err("a secret needs a value".to_owned());
        }
        let broker = self.secret_broker().map_err(|err| err.to_string())?;
        broker.put(name, value).map_err(|err| err.to_string())?;
        let (host, header) = crate::secret::host_header(name);
        let custody = if host.is_some() {
            Custody::Wire
        } else {
            Custody::Box
        };
        let face = match host.as_deref() {
            Some(host) => format!("wire to {host}"),
            None => "box custody".to_owned(),
        };
        broker
            .grant(name, custody, host, header)
            .map_err(|err| err.to_string())?;
        broker.keep(name).map_err(|err| err.to_string())?;
        Ok(format!(
            "saved {name} ({} chars) · {face} · keychain",
            value.chars().count()
        ))
    }
}
