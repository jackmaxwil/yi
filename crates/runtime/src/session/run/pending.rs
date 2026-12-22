use super::{AgentMessage, Intake, Queued, VecDeque, push};

impl crate::AgentSession {
    pub fn pending_input(&self) -> Result<serde_json::Value, String> {
        self.with_input(|steer, follow| {
            let encode = |q: &Queued| {
                serde_json::json!([
                    q.message,
                    q.wakes,
                    q.tag,
                    match q.intake {
                        Intake::Note => "note",
                        Intake::Prompt => "prompt",
                        Intake::Alone => "alone",
                    }
                ])
            };
            let current = |q: &&Queued| q.current();
            Ok(serde_json::json!([
                steer.iter().filter(current).map(encode).collect::<Vec<_>>(),
                follow
                    .iter()
                    .filter(current)
                    .map(encode)
                    .collect::<Vec<_>>()
            ]))
        })
    }

    pub fn restore_input(&self, input: &serde_json::Value) -> Result<(), String> {
        type Row = (AgentMessage, bool, Option<String>, String);
        let (steers, follow): (Vec<Row>, Vec<Row>) =
            serde_json::from_value(input.clone()).map_err(|e| e.to_string())?;
        let decode = |(message, wakes, tag, kind): Row| {
            let intake = match kind.as_str() {
                "note" => Intake::Note,
                "prompt" => Intake::Prompt,
                "alone" => Intake::Alone,
                _ => return Err("unknown pending message kind".to_owned()),
            };
            Ok(Queued {
                message,
                wakes,
                tag,
                intake,
                news: None,
            })
        };
        let decode_all =
            |rows: Vec<Row>| rows.into_iter().map(decode).collect::<Result<Vec<_>, _>>();
        let (steers, follow) = (decode_all(steers)?, decode_all(follow)?);
        self.with_input(|queue, pending| {
            let later = std::mem::take(queue);
            for entry in steers.into_iter().chain(later) {
                push(queue, entry);
            }
            pending.splice(..0, follow);
            Ok(())
        })?;
        self.shared.mail.notify_waiters();
        Ok(())
    }

    fn with_input<T>(
        &self,
        op: impl FnOnce(&mut VecDeque<Queued>, &mut Vec<Queued>) -> Result<T, String>,
    ) -> Result<T, String> {
        let _idle = self
            .shared
            .status
            .lock()
            .map_err(|_| "session status unavailable")?;
        let mut steer = self.shared.steer.lock().map_err(|_| "steers unavailable")?;
        let mut follow = self
            .shared
            .follow_up
            .lock()
            .map_err(|_| "follow-ups unavailable")?;
        op(&mut steer, &mut follow)
    }
}
