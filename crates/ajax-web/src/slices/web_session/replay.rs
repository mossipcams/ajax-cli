use super::protocol::{
    PendingElicitation, PendingPermission, SessionChrome, SessionEventEnvelope, SessionSnapshot,
};
use super::transcript::TranscriptLog;
use std::collections::{HashMap, HashSet};

use super::SessionServerEvent;

pub(crate) const TAIL_EVENT_LIMIT: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ReplayPlan {
    pub reset: bool,
    pub from: usize,
}

pub(crate) fn plan_replay(client_cursor: Option<usize>, log: &TranscriptLog) -> ReplayPlan {
    let next = log.absolute_next_cursor();
    let dropped = log.dropped;
    let plan = |reset: bool, from: usize| ReplayPlan { reset, from };
    match client_cursor {
        Some(client) if client >= dropped && client <= next => plan(false, client),
        Some(_) => plan(true, dropped),
        None => plan(true, 0),
    }
}

pub(crate) struct TranscriptPage {
    pub events: Vec<SessionEventEnvelope>,
    pub from: usize,
    pub floor: usize,
}

pub(crate) fn build_attach(
    log: &TranscriptLog,
    model: String,
    busy: bool,
    client_cursor: Option<usize>,
    chrome: SessionChrome,
) -> (SessionSnapshot, Vec<SessionEventEnvelope>) {
    let plan = plan_replay(client_cursor, log);
    let (replayed, next) = log.read_from_enveloped(plan.from);
    let mut snapshot = SessionSnapshot::new(
        next,
        model,
        busy,
        plan.reset,
        pending_permission(log),
        pending_elicitation(log),
        chrome,
    );
    if plan.reset {
        snapshot = attach_inline_tail(snapshot, &replayed, next, log.dropped);
    }
    (snapshot, replayed)
}

pub(crate) fn attach_inline_tail(
    snapshot: SessionSnapshot,
    replayed: &[SessionEventEnvelope],
    next: usize,
    floor: usize,
) -> SessionSnapshot {
    let start = tail_start_index(
        replayed,
        snapshot.pending_permission.as_ref(),
        snapshot.pending_elicitation.as_ref(),
    );
    let transcript_from = Some(replayed.get(start).map(|env| env.cursor).unwrap_or(next));
    snapshot
        .with_transcript(
            compact_superseded_messages(replayed[start..].to_vec()),
            transcript_from,
        )
        .with_transcript_floor(floor)
}

fn tail_start_index(
    replayed: &[SessionEventEnvelope],
    pending_perm: Option<&PendingPermission>,
    pending_eli: Option<&PendingElicitation>,
) -> usize {
    let tail = replayed.len().saturating_sub(TAIL_EVENT_LIMIT);
    let request = replayed.iter().position(|env| match &env.payload {
        SessionServerEvent::PermissionRequest { request_id, .. } => {
            pending_perm.is_some_and(|pending| pending.request_id == *request_id)
        }
        SessionServerEvent::ElicitationRequest { request_id, .. } => {
            pending_eli.is_some_and(|pending| pending.request_id == *request_id)
        }
        _ => false,
    });
    let start = request.map_or(tail, |index| tail.min(index));
    user_message_boundary(replayed, start, TAIL_EVENT_LIMIT)
        .map(|idx| replayed[idx].cursor)
        .and_then(|cursor| replayed.iter().position(|env| env.cursor == cursor))
        .unwrap_or(start)
}

pub(crate) fn read_before(log: &TranscriptLog, before: usize, limit: usize) -> TranscriptPage {
    let end = before.clamp(log.dropped, log.absolute_next_cursor());
    let (envelopes, _) = log.read_from_enveloped(log.dropped);
    let mut start = end.saturating_sub(limit).max(log.dropped);
    let mut i0 = envelopes.partition_point(|env| env.cursor < start);
    if let Some(idx) = user_message_boundary(&envelopes, i0, limit) {
        start = envelopes[idx].cursor;
        i0 = idx;
    }
    let i1 = envelopes.partition_point(|env| env.cursor < end);
    let events = compact_superseded_messages(envelopes[i0..i1].to_vec());
    let from = if events.is_empty() && limit > 0 {
        start
    } else {
        events.first().map(|env| env.cursor).unwrap_or(end)
    };
    TranscriptPage {
        from,
        floor: log.dropped,
        events,
    }
}

fn user_message_boundary(
    replayed: &[SessionEventEnvelope],
    start: usize,
    bound: usize,
) -> Option<usize> {
    replayed[..start]
        .iter()
        .rposition(|env| {
            matches!(&env.payload, SessionServerEvent::Message { role, ..  } if role == "user")
        })
        .filter(|index| start - index <= bound)
}

fn compact_superseded_messages(events: Vec<SessionEventEnvelope>) -> Vec<SessionEventEnvelope> {
    let mut out: Vec<SessionEventEnvelope> = Vec::with_capacity(events.len());
    let mut first_seen: HashMap<String, usize> = HashMap::new();
    for env in events {
        if let SessionServerEvent::Message { item_id, .. } = &env.payload {
            if !item_id.is_empty() {
                if let Some(&pos) = first_seen.get(item_id) {
                    out[pos].payload = env.payload;
                    continue;
                }
                first_seen.insert(item_id.clone(), out.len());
            }
        }
        out.push(env);
    }
    out
}

pub(crate) fn pending_permission(log: &TranscriptLog) -> Option<PendingPermission> {
    let resolved: HashSet<&str> = log
        .events
        .iter()
        .filter_map(|event| match event {
            SessionServerEvent::PermissionResolved { request_id, .. } => Some(request_id.as_str()),
            _ => None,
        })
        .collect();
    log.events.iter().rev().find_map(|event| match event {
        SessionServerEvent::PermissionRequest {
            request_id,
            title,
            detail,
        } if !resolved.contains(request_id.as_str()) => Some(PendingPermission {
            request_id: request_id.clone(),
            title: title.clone(),
            detail: detail.clone(),
        }),
        _ => None,
    })
}

pub(crate) fn pending_elicitation(log: &TranscriptLog) -> Option<PendingElicitation> {
    log.events.iter().fold(None, |open, event| match event {
        SessionServerEvent::ElicitationRequest {
            request_id,
            message,
            schema,
        } => Some(PendingElicitation {
            request_id: request_id.clone(),
            message: message.clone(),
            schema: schema.clone(),
        }),
        SessionServerEvent::ElicitationResolved { request_id, .. }
            if open.as_ref().map(|pending| &pending.request_id) == Some(request_id) =>
        {
            None
        }
        _ => open,
    })
}
