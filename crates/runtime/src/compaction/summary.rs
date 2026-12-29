use std::sync::atomic::Ordering;

use yi_context::{
    Charge, CompiledView, FitRules, OverheadTooLarge, Preparation, RequestParts, Tokens,
    budget_for, compose_summary, excerpt_text, fit_window, output_cap, prompts,
    serialize_conversation,
};
use yi_loop::interrupt::InterruptSignal;
use yi_types::message::AgentMessage;
use yi_types::model::{Effort, LlmContext, Model, Reuse};

use crate::provider::ProviderStream;

use super::{
    COMPACTION_NOTICE, Compactor, Elision, LoopRequest, carried, complete_text,
    context_error_numbers, digest_of, is_context_error, tools_json,
};

impl Compactor {
    #[allow(clippy::too_many_arguments)]
    fn replacement_room(
        &self,
        window: Tokens,
        cap: Tokens,
        model: &Model,
        charge: Charge,
        loop_request: &LoopRequest,
        tools: &str,
        minimum: Tokens,
    ) -> Result<(Tokens, Tokens), OverheadTooLarge> {
        let system_scaffold = charge.text(&loop_request.system_prompt);
        let base_scaffold = system_scaffold.saturating_add(charge.text(tools));
        let tail_scaffold = base_scaffold.saturating_add(charge.messages(&loop_request.tail));
        let reserve_limit = window.saturating_sub(self.settings.reserve_for(model));
        let wall = window.saturating_sub(cap);
        let scaffold = if wall.saturating_sub(tail_scaffold) >= minimum {
            tail_scaffold
        } else if wall.saturating_sub(base_scaffold) >= minimum {
            base_scaffold
        } else {
            system_scaffold
        };
        let limit = if reserve_limit.saturating_sub(scaffold) >= minimum {
            reserve_limit
        } else {
            wall
        };
        let available =
            budget_for(limit, Tokens(0), scaffold, minimum).map_err(|_| OverheadTooLarge {
                window,
                output_cap: cap,
                scaffold,
                minimum,
            })?;
        Ok((available, scaffold))
    }
    pub(super) fn fit_replacement(
        &self,
        composed: String,
        (lead, tail): (Option<AgentMessage>, Vec<AgentMessage>),
        tokens_before: u64,
        model: &Model,
        loop_request: &LoopRequest,
    ) -> Result<(String, Vec<AgentMessage>), OverheadTooLarge> {
        let charge = self.charge();
        let window = Tokens(if model.usable_context_window() == 0 {
            4_000_000
        } else {
            model.usable_context_window()
        });
        let cap = Tokens(output_cap(model));
        let tools = tools_json(loop_request.tools.as_ref());
        let minimum = charge.text("[… compacted]");
        let (available, scaffold) =
            self.replacement_room(window, cap, model, charge, loop_request, &tools, minimum)?;
        let summary_cost = |text: &str| {
            charge.message(&AgentMessage::CompactionSummary {
                summary: text.to_owned(),
                tokens_before,
                timestamp: 0,
            })
        };
        let mut composed = composed;
        if summary_cost(&composed) > available {
            let Some(short) = excerpt_text(&composed, available, charge) else {
                return Err(OverheadTooLarge {
                    window,
                    output_cap: cap,
                    scaffold,
                    minimum,
                });
            };
            composed = short;
        }
        if summary_cost(&composed) > available {
            return Err(OverheadTooLarge {
                window,
                output_cap: cap,
                scaffold,
                minimum,
            });
        }
        let remaining = available.saturating_sub(summary_cost(&composed));
        let fit = fit_window(&tail, remaining, charge);
        // The recent work comes first: what is carried over takes only the room it leaves.
        let lead = lead.filter(|lead| {
            let with = charge
                .messages(&fit.kept)
                .saturating_add(charge.message(lead));
            fit.dropped == 0 && fit.truncated == 0 && with <= remaining
        });
        Ok((composed, lead.into_iter().chain(fit.kept).collect()))
    }

    #[allow(unused_assignments, clippy::too_many_arguments)]
    pub(super) async fn summarize_fitted(
        &self,
        messages: &[AgentMessage],
        summarizer: &Model,
        warm: bool,
        loop_request: &LoopRequest,
        prepared: &Preparation,
        instructions: Option<&str>,
        inputs: &[yi_types::message::UserContent],
        provider: &ProviderStream,
        store: Option<&yi_session::SharedSession>,
        signal: &InterruptSignal,
    ) -> Result<String, String> {
        let charge = self.charge();
        let rules = FitRules::default();
        let raw_window = summarizer.usable_context_window();
        let window = Tokens(if raw_window == 0 {
            4_000_000
        } else {
            raw_window
        });
        let cap = Tokens(output_cap(summarizer));
        let base_prompt =
            prompts::build_summarization_prompt(instructions, prepared.previous_summary.as_deref());
        let tools_warm = tools_json(loop_request.tools.as_ref());
        let minimum = charge.text("[… compacted]");
        let key_full = yi_context::user_key(messages, inputs);
        let error_overhead = |scaffold: Tokens| OverheadTooLarge {
            window,
            output_cap: cap,
            scaffold,
            minimum,
        };
        let build = |factor: u64,
                     warm_now: bool|
         -> Result<(LlmContext, Tokens), OverheadTooLarge> {
            let tools_text = if warm_now {
                tools_warm.clone()
            } else {
                String::new()
            };
            let scaffold = charge
                .text(&loop_request.system_prompt)
                .saturating_add(charge.text(&tools_text));
            let available = budget_for(window, cap, scaffold, minimum)?;
            let budget = Tokens(available.0.saturating_mul(factor) / 1_000);
            let base_cost = charge.text(&base_prompt);
            let marker_reserve = charge.text(
                "[… 99 of 99 messages omitted or excerpted for this summary (read(\"history://self/since/0\"))]",
            );
            if budget
                < base_cost
                    .saturating_add(minimum)
                    .saturating_add(marker_reserve)
            {
                return Err(error_overhead(scaffold.saturating_add(base_cost)));
            }
            let key =
                excerpt_text(&key_full, FitRules::share(budget, 10), charge).unwrap_or_default();
            let previous = prepared.previous_summary.as_deref().and_then(|summary| {
                excerpt_text(
                    summary,
                    FitRules::share(budget, rules.previous_share),
                    charge,
                )
            });
            let mut msg_budget = budget
                .saturating_sub(base_cost)
                .saturating_sub(marker_reserve)
                .saturating_sub(charge.text(&key))
                .saturating_sub(
                    previous
                        .as_deref()
                        .map_or(Tokens(0), |summary| charge.text(summary)),
                );
            let fit1 = fit_window(messages, msg_budget, charge);
            let mut fit = fit1.clone();
            let mut digest = String::new();
            if fit1.dropped > 0 {
                let share = FitRules::share(msg_budget, rules.digest_share);
                digest = digest_of(&fit1.dropped_messages, share, charge);
                let dcost = charge.text(&digest);
                if dcost.0 > 0 && dcost < msg_budget {
                    msg_budget = msg_budget.saturating_sub(dcost);
                    fit = fit_window(messages, msg_budget, charge);
                }
            }
            let mut converted = if warm_now {
                (loop_request.convert)(&fit.kept)
            } else {
                let text = serialize_conversation(&yi_context::convert_to_llm(&fit.kept));
                let capped = excerpt_text(&text, msg_budget, charge).unwrap_or(text);
                vec![AgentMessage::task(&capped, 0)]
            };
            let mut directive = String::new();
            if let Some(previous) = &previous {
                directive.push_str(previous);
                directive.push_str("\n</previous-summary>\n\n");
            }
            if !key.is_empty() {
                directive.push_str(&key);
                directive.push('\n');
            }
            directive.push_str(&base_prompt);
            if !digest.is_empty() {
                directive.push_str("\n<digest>\n");
                directive.push_str(&digest);
                directive.push_str("\n</digest>");
            }
            if fit.dropped > 0 || fit.truncated > 0 {
                directive.push_str(&format!(
                    "\n[… {} of {} messages omitted or excerpted for this summary (read(\"history://self/since/0\"))]",
                    fit.dropped.saturating_add(fit.truncated),
                    fit.total
                ));
            }
            converted.push(AgentMessage::task(&directive, 0));
            let context = LlmContext {
                cache_ttl: yi_types::model::Ttl::Min5,
                cache_tail: true,
                system_prompt: loop_request.system_prompt.clone(),
                messages: converted,
                transient: Vec::new(),
                schema: None,
                shared_through: None,
                reuse: if warm_now {
                    Reuse::ReadOnly
                } else {
                    Reuse::OneShot
                },
                tools: loop_request.tools.clone().filter(|_| warm_now),
                tool_choice: None,
            };
            let raw = Charge::new(yi_context::DEFAULT_ALPHA_MILLI).request(&RequestParts {
                system_prompt: &loop_request.system_prompt,
                tools: &tools_text,
                tail: &[],
                extra: &[],
                messages: &context.messages,
            });
            Ok((context, raw))
        };
        let mut factor = 1_000u64;
        let mut warm_now = warm;
        let mut non_space_left = 2u32;
        let mut space_left = 4u32;
        let mut calls = 0u32;
        let mut last_error: Option<String> = None;
        loop {
            let mut built = None;
            for _ in 0..4 {
                let (context, raw_charge) = match build(factor, warm_now) {
                    Ok(built) => built,
                    Err(error) => return Err(error.to_string()),
                };
                let tools_text = if warm_now {
                    tools_warm.clone()
                } else {
                    String::new()
                };
                let charged = charge.request(&RequestParts {
                    system_prompt: &loop_request.system_prompt,
                    tools: &tools_text,
                    tail: &[],
                    extra: &[],
                    messages: &context.messages,
                });
                let allowed = window.saturating_sub(cap);
                if charged <= allowed {
                    built = Some((context, raw_charge, charged));
                    break;
                }
                if factor <= 80 {
                    break;
                }
                let next = factor
                    .saturating_mul(allowed.0.max(1))
                    .checked_div(charged.0.max(1))
                    .unwrap_or(factor / 2);
                factor = next
                    .saturating_mul(95)
                    .checked_div(100)
                    .unwrap_or(next)
                    .clamp(50, factor.saturating_sub(25).max(50));
            }
            let Some((context, raw_charge, charged)) = built else {
                if warm_now {
                    warm_now = false;
                    non_space_left = non_space_left.saturating_sub(1);
                    factor = factor
                        .saturating_mul(50)
                        .checked_div(100)
                        .unwrap_or(50)
                        .max(50);
                    continue;
                }
                let scaffold = charge
                    .text(&loop_request.system_prompt)
                    .saturating_add(charge.text(&base_prompt));
                return Err(error_overhead(scaffold).to_string());
            };
            if charged > window.saturating_sub(cap) {
                if warm_now {
                    warm_now = false;
                    non_space_left = non_space_left.saturating_sub(1);
                    continue;
                }
                let scaffold = charge
                    .text(&loop_request.system_prompt)
                    .saturating_add(charge.text(&base_prompt));
                return Err(error_overhead(scaffold).to_string());
            }
            calls = calls.saturating_add(1);
            let effort = if warm_now {
                loop_request.effort
            } else {
                summarizer.clamp_effort(Effort::Off)
            };
            let (reply, usage) =
                complete_text(provider, summarizer, &context, effort, signal).await;
            if let Some(store) = store {
                crate::spend::book_side_call(store, "side:compact", usage.clone()).ok();
            }
            if !usage.unknown {
                let actual = Tokens(
                    u64::try_from(usage.input.max(0))
                        .unwrap_or(0)
                        .saturating_add(u64::try_from(usage.cache_read.max(0)).unwrap_or(0))
                        .saturating_add(u64::try_from(usage.cache_write.max(0)).unwrap_or(0)),
                );
                if actual.0 > 0 {
                    let observed = charge.observe(actual, raw_charge);
                    self.alpha_milli
                        .store(observed.alpha_milli(), Ordering::Relaxed);
                }
            }
            match reply {
                Ok(text) if !text.trim().is_empty() => return Ok(text),
                Ok(_) => last_error = Some("the summarizer returned no text".to_owned()),
                Err(error) => {
                    last_error = Some(error.clone());
                    if is_context_error(&error) {
                        space_left = space_left.saturating_sub(1);
                        if let Some((w, r, o)) = context_error_numbers(&error) {
                            let usable_w = w.saturating_sub(o);
                            let usable_r = r.saturating_sub(o).max(1);
                            let scaled = factor
                                .saturating_mul(usable_w.min(usable_r))
                                .checked_div(usable_r)
                                .unwrap_or(factor / 2)
                                .saturating_mul(95)
                                .checked_div(100)
                                .unwrap_or(factor / 2);
                            factor = scaled.clamp(50, factor.saturating_sub(50).max(50));
                            let observed = charge.observe(Tokens(r.saturating_sub(o)), raw_charge);
                            self.alpha_milli
                                .store(observed.alpha_milli(), Ordering::Relaxed);
                        } else {
                            factor = (factor / 2).max(50);
                        }
                        if calls < 4 && space_left > 0 {
                            continue;
                        }
                    }
                }
            }
            if warm_now {
                warm_now = false;
                non_space_left = non_space_left.saturating_sub(1);
                factor = factor
                    .saturating_mul(50)
                    .checked_div(100)
                    .unwrap_or(50)
                    .max(50);
                continue;
            }
            non_space_left = non_space_left.saturating_sub(1);
            if non_space_left == 0 || calls >= 4 {
                return Err(last_error.unwrap_or_default());
            }
            factor = factor
                .saturating_mul(50)
                .checked_div(100)
                .unwrap_or(50)
                .max(50);
        }
    }
    pub(super) fn over_wall(
        &self,
        messages: &[AgentMessage],
        model: &Model,
        loop_request: &LoopRequest,
    ) -> bool {
        let charge = self.charge();
        let tools = tools_json(loop_request.tools.as_ref());
        let charged = charge.request(&RequestParts {
            system_prompt: &loop_request.system_prompt,
            tools: &tools,
            tail: &loop_request.tail,
            extra: &[],
            messages,
        });
        let window = Tokens(model.usable_context_window());
        let wall = window.saturating_sub(Tokens(output_cap(model)));
        charged > wall || self.sent(messages) > wall
    }

    pub(super) fn elide(
        &self,
        messages: &[AgentMessage],
        model: &Model,
        loop_request: &LoopRequest,
        prepared: &Preparation,
    ) -> Result<Option<(String, Vec<AgentMessage>, Elision)>, OverheadTooLarge> {
        if !self.over_wall(messages, model, loop_request) {
            return Ok(None);
        }
        let charge = self.charge();
        let rules = FitRules::default();
        let window = Tokens(if model.usable_context_window() == 0 {
            4_000_000
        } else {
            model.usable_context_window()
        });
        let cap = Tokens(output_cap(model));
        let tools = tools_json(loop_request.tools.as_ref());
        let minimum = charge.text("[… compacted]");
        let (available, scaffold) =
            self.replacement_room(window, cap, model, charge, loop_request, &tools, minimum)?;
        let (start, earlier_raw) = match messages.first() {
            Some(AgentMessage::CompactionSummary { summary, .. }) => {
                (1, carried(summary).to_owned())
            }
            _ => (0, String::new()),
        };
        let earlier = if earlier_raw.is_empty() {
            String::new()
        } else {
            excerpt_text(
                &earlier_raw,
                FitRules::share(available, rules.previous_share),
                charge,
            )
            .unwrap_or_default()
        };
        let opening = self.opening.lock().ok().and_then(|slot| slot.clone());
        let first = messages[start..]
            .iter()
            .position(|message| matches!(message, AgentMessage::User { .. }))
            .map(|offset| start.saturating_add(offset));
        let run = opening
            .and_then(|opening| messages.iter().rposition(|message| *message == opening))
            .filter(|run| Some(*run) != first);
        let pinned_indices: Vec<usize> = first.into_iter().collect();
        let pinned_share = FitRules::share(available, rules.pinned_share);
        let per_pin =
            Tokens(pinned_share.0 / u64::try_from(pinned_indices.len().max(1)).unwrap_or(1));
        let mut pinned_messages = Vec::new();
        let mut pinned_cost = Tokens(0);
        for index in &pinned_indices {
            if let Some(message) = messages.get(*index) {
                let kept = if charge.message(message) <= per_pin {
                    Some(message.clone())
                } else {
                    yi_context::excerpt_message(message, per_pin, charge)
                };
                if let Some(message) = kept {
                    pinned_cost = pinned_cost.saturating_add(charge.message(&message));
                    pinned_messages.push(message);
                }
            }
        }
        let marker_estimate = "[compaction elided 999 earlier messages from the model's view: summary failed; kept 999 of 999 (context_window 999 tokens); the transcript keeps them: read(\"history://self/since/0\")]";
        let base_body = if earlier.is_empty() {
            marker_estimate.to_owned()
        } else {
            format!("{earlier}\n\n{marker_estimate}")
        };
        let (bare_probe, _) =
            compose_summary(&base_body, &prepared.file_ops, &CompiledView::default());
        let summary_reserve = charge.text(&bare_probe);
        let candidates: Vec<AgentMessage> = messages
            .iter()
            .enumerate()
            .filter(|(index, _)| *index >= start && !pinned_indices.contains(index))
            .map(|(_, message)| message.clone())
            .collect();
        let message_budget = available
            .saturating_sub(pinned_cost)
            .saturating_sub(summary_reserve);
        let mut fit = fit_window(&candidates, message_budget, charge);
        if fit.dropped > 0 || fit.truncated > 0 {
            let marker_reserve = charge.text(marker_estimate);
            if let Some(reduced) = message_budget.0.checked_sub(marker_reserve.0) {
                let fit2 = fit_window(&candidates, Tokens(reduced), charge);
                if fit2.dropped > 0 || fit2.truncated > 0 {
                    fit = fit2;
                }
            }
        }
        let mut late_pinned = Vec::new();
        if let Some(run) = run
            && run >= start
            && !fit
                .kept
                .iter()
                .any(|message| Some(message) == messages.get(run))
            && let Some(message) = messages.get(run)
        {
            let excerpt = if charge.message(message) <= per_pin {
                Some(message.clone())
            } else {
                yi_context::excerpt_message(message, per_pin, charge)
            };
            if let Some(message) = excerpt {
                late_pinned.push(message);
            }
        }
        if fit.dropped == 0 && fit.truncated == 0 && late_pinned.is_empty() {
            return Ok(None);
        }
        let elided = fit.dropped;
        let kept_besides_marker = pinned_messages
            .len()
            .saturating_add(late_pinned.len())
            .saturating_add(fit.kept.len());
        let elision = Elision {
            messages: elided,
            total: kept_besides_marker.saturating_add(elided),
            window,
        };
        let marker = elision.to_string();
        let mut tail = pinned_messages;
        tail.extend(late_pinned);
        tail.push(AgentMessage::host_note(
            COMPACTION_NOTICE,
            marker.clone(),
            0,
        ));
        tail.extend(fit.kept);
        let body = if earlier.is_empty() {
            marker
        } else {
            format!("{earlier}\n\n{marker}")
        };
        let (bare_summary, _) =
            compose_summary(&body, &prepared.file_ops, &CompiledView::default());
        let (full, _) = compose_summary(&body, &prepared.file_ops, &prepared.view);
        let tail_cost = charge.messages(&tail);
        if tail_cost >= available {
            return Err(OverheadTooLarge {
                window,
                output_cap: cap,
                scaffold,
                minimum,
            });
        }
        let summary_budget = available.saturating_sub(tail_cost);
        let candidate = if charge.text(&full) <= summary_budget {
            full
        } else {
            bare_summary
        };
        let summary = if charge.text(&candidate) <= summary_budget {
            candidate
        } else {
            excerpt_text(&candidate, summary_budget, charge).ok_or(OverheadTooLarge {
                window,
                output_cap: cap,
                scaffold,
                minimum,
            })?
        };
        Ok(Some((summary, tail, elision)))
    }
}
