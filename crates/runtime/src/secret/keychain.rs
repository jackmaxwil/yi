//! The values kept in the system's keychain, each read at its first need, and what it refused.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use yi_types::secret::{SecretName, SecretValue};

use super::{BrokerState, SecretError, forget};

pub fn keychain_service(name: &str) -> String {
    format!("yi.secret.{name}")
}

/// The longest value kept. The tool's command line holds 4,095 bytes, and this one takes two hex
/// digits a byte; past its end the tool prints what it was given.
const VALUE_MAX: usize = 1024;

/// Keeps one value in the OS keychain, the whole command on the tool's stdin, so no process list
/// shows it. Incident: asked by `-w`, the tool reads the terminal when there is one, not its stdin.
pub fn keychain_keep(name: &str, value: &str) -> Result<(), SecretError> {
    let size = value.len();
    if size > VALUE_MAX {
        return Err(SecretError::Refused(format!(
            "a secret is at most {VALUE_MAX} bytes, and this one is {size}"
        )));
    }
    if !crate::roots::security_tool().exists() {
        return Err(SecretError::Refused(
            "persistence uses the OS keychain and is available on macOS only".to_owned(),
        ));
    }
    let hex = yi_types::pairing::hex(value.as_bytes());
    let plain = value.bytes().all(|byte| (b' '..=b'~').contains(&byte));
    let given = match plain && !value.starts_with(DIGITS) {
        true => format!("-X {hex}"),
        false => format!("-w {DIGITS}{hex}"),
    };
    let service = keychain_service(name);
    // Incident: kept for `yi` alone, by `-T`, macOS asked the person at each agent's read, since it
    // is the tool that reads. What the tool makes it may read, so any program of the person's may too.
    let line = format!("add-generic-password -a yi -s {service} {given}\n");
    may_ask_again(name);
    let kept = security(&["-i"], Some(line), ANSWER, None);
    kept.map(|_| ()).map_err(|why| {
        SecretError::Refused(match why.contains("already exists") {
            true => format!(
                "{name} is kept already, and Yi may ask the keychain for it again now. This value did not take its place: `yi secret rm {name}` removes the kept one, and then another can be given."
            ),
            false => why,
        })
    })
}

pub fn keychain_forget(name: &str) -> Result<bool, SecretError> {
    may_ask_again(name);
    let service = keychain_service(name);
    match security(
        &["delete-generic-password", "-s", &service],
        None,
        ANSWER,
        None,
    ) {
        Ok(_) => Ok(true),
        Err(why) if why.contains(MISSING) => Ok(false),
        Err(why) => Err(SecretError::Refused(why)),
    }
}

/// How long the person has to answer what the keychain asks, a little under the console's wait.
const ANSWER: Duration = Duration::from_secs(100);
/// How a reason opens when nobody answered, which is no refusal.
const UNANSWERED: &str = "no answer in ";
/// Of the item: a process with no keychain at all is told that a "default keychain" could not be.
const MISSING: &str = "item could not be found";
/// Opens a value kept as its digits: the tool prints one that is not plain ASCII as bare hex,
/// and a token that is hex itself would read the same.
const DIGITS: &str = "yi-hex:";

fn unanswered() -> String {
    format!("{UNANSWERED}{} seconds", ANSWER.as_secs())
}

/// Runs the keychain's tool, `line` on its stdin; what it printed, or why it refused.
fn security(
    args: &[&str],
    line: Option<String>,
    wait: Duration,
    stop: Option<&yi_tools::CancelFlag>,
) -> Result<String, String> {
    let mut tool = yi_tools::command(crate::roots::security_tool());
    tool.args(args);
    let line = line.map(String::into_bytes);
    let ran = yi_tools::run_captured_until(tool, line, stop, wait, yi_tools::OUTPUT_CAP)?;
    if ran.cancelled {
        return Err(unanswered());
    }
    if ran.exit_code == Some(0) {
        return Ok(ran.stdout);
    }
    let why = ran.stderr.lines().next().unwrap_or("it gave no reason");
    Err(why.rsplit(": ").next().unwrap_or(why).to_owned())
}

fn keychain_read(
    name: &str,
    wait: Duration,
    stop: &yi_tools::CancelFlag,
) -> Result<SecretValue, String> {
    let service = keychain_service(name);
    let asked = ["find-generic-password", "-s", &service, "-w"];
    let held = security(&asked, None, wait, Some(stop))?;
    let held = held.strip_suffix('\n').unwrap_or(&held);
    let Some(digits) = held.strip_prefix(DIGITS) else {
        return Ok(SecretValue::new(held));
    };
    let byte = |at: usize| u8::from_str_radix(digits.get(at..at.saturating_add(2))?, 16).ok();
    let bytes: Option<Vec<u8>> = (0..digits.len()).step_by(2).map(byte).collect();
    let value = bytes.and_then(|bytes| String::from_utf8(bytes).ok());
    value
        .map(SecretValue)
        .ok_or_else(|| "it is not a value Yi kept".to_owned())
}

/// One file for each value the keychain refused, saying why. Every chat reads them, so one refusal
/// holds for all; the last Yi to end leaves them for the next to clear.
fn refusals(home: &Path) -> PathBuf {
    home.join(".yi/secrets.refused")
}

/// Held for as long as a Yi runs. One that finds no other running clears what was refused.
pub fn running(home: &Path) -> Option<std::fs::File> {
    yi_session::create_owner_only_dir(&home.join(".yi")).ok()?;
    let held = yi_session::try_lock_file(&home.join(".yi/secrets.lock")).ok()?;
    if held.is_ok() {
        let _none_were_refused = std::fs::remove_dir_all(refusals(home));
    }
    let held = held.unwrap_or_else(|others| others);
    held.lock_shared().ok()?;
    Some(held)
}

/// The person took `name` up by hand, so its next need may ask them.
fn may_ask_again(name: &str) {
    if let Some(home) = yi_tools::plugin::home() {
        let _none_was_refused = std::fs::remove_file(refusals(&home).join(name));
    }
}

/// A message of the person's own lets what they were asked while away be asked again. Agents that
/// go on alone send none: no question follows another while nobody is there to answer.
pub(crate) fn heard(message: &yi_types::message::AgentMessage) {
    if message.attribution() != yi_types::message::Attribution::User {
        return;
    }
    let refused = yi_tools::plugin::home().and_then(|home| std::fs::read_dir(refusals(&home)).ok());
    let asked = refused.into_iter().flatten();
    for file in asked.flatten().map(|entry| entry.path()) {
        if std::fs::read_to_string(&file).is_ok_and(|why| why.starts_with(UNANSWERED)) {
            let _may_ask_again = std::fs::remove_file(file);
        }
    }
}

/// Has the value of `name` read at its first need. Incident: read at each start, every secret put
/// a question on the person's screen; now one is asked at a time, and none again once refused.
pub(super) fn ready(
    shared: &Mutex<BrokerState>,
    name: &SecretName,
    stop: &yi_tools::CancelFlag,
) -> Result<(), SecretError> {
    let aborted = || Err(SecretError::Refused("[command aborted]".to_owned()));
    let state = || {
        shared
            .lock()
            .map_err(|_| SecretError::Refused("broker lock poisoned".to_owned()))
    };
    let home = state()?.home.clone();
    if !state()?.unread(name) {
        return Ok(());
    }
    let (label, refused) = (&name.0, refusals(&home));
    let until = Instant::now() + ANSWER;
    // The system frees the lock of a reader that dies.
    let one_at_a_time = loop {
        match yi_session::try_lock_file(&refused.join(".lock"))? {
            Ok(held) => break Some(held),
            Err(_) if stop() => return aborted(),
            Err(_) if Instant::now() < until => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => break None,
        }
    };
    if !state()?.unread(name) {
        return Ok(());
    }
    let refused = refused.join(label);
    let why = match std::fs::read_to_string(&refused) {
        Ok(why) => why,
        Err(_) if one_at_a_time.is_none() => unanswered(),
        Err(_) => match keychain_read(label, until.saturating_duration_since(Instant::now()), stop)
        {
            Ok(value) => {
                state()?.values.insert(name.clone(), value);
                return Ok(());
            }
            // Stopped by Esc, it is no refusal of the person's: the next need asks again.
            Err(_) if stop() => return aborted(),
            Err(why) if why.contains(MISSING) => {
                forget(&home, label)?;
                state()?.registry.entries.remove(name);
                return Err(SecretError::Refused(format!(
                    "{label} is not in the keychain; the person can give it with /secret {label}"
                )));
            }
            Err(why) => {
                std::fs::write(&refused, &why)?;
                why
            }
        },
    };
    let again = match why.starts_with(UNANSWERED) {
        true => "Yi may ask again once the person sends a message".to_owned(),
        false => format!(
            "Yi asks for it again only once the person gives /secret {label} or starts Yi anew; `yi secret rm {label}` removes it"
        ),
    };
    Err(SecretError::Refused(format!(
        "the keychain did not give {label}: {}. {again}.",
        why.trim_end_matches('.')
    )))
}
