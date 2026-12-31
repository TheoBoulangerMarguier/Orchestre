//! Approval requests bound to one exact action.
//!
//! This records a request, binds it to a hash of the stripped action, and
//! accepts the first answer only. Eval mode denies every request and writes
//! that denial to the session log. A shell command is approved once. The hash
//! includes the exact command text.

use std::collections::{HashMap, HashSet};

use orchestre_protocol::{
    ActionKind, Decision, Envelope, Event, PermissionAction, PermissionDecision, PermissionRequest,
    Scope,
};

use crate::hash::sha256_hex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnswerError {
    Unknown,
    AlreadyDecided,
    ScopeRefused,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AskOutcome {
    Allowed,
    Denied,
    Waiting { request_id: String },
}

#[derive(Debug, Default)]
pub struct ApprovalBook {
    open: HashMap<String, PermissionRequest>,
    decided: HashSet<String>,
    grants: HashSet<String>,
    denied: HashSet<String>,
}

impl ApprovalBook {
    pub fn from_events(events: &[Envelope]) -> Self {
        let mut book = Self::default();
        for envelope in events {
            match &envelope.event {
                Event::PermissionRequest(request) => {
                    book.open
                        .insert(request.request_id.clone(), request.clone());
                }
                Event::PermissionDecision(decision) => {
                    book.decided.insert(decision.request_id.clone());
                    if let Some(request) = book.open.get(&decision.request_id) {
                        if decision.decision == Decision::Allow && decision.scope == Scope::Session
                        {
                            book.grants.insert(request.hash.clone());
                        }
                        if decision.decision == Decision::Deny {
                            book.denied.insert(request.hash.clone());
                        }
                    }
                    book.open.remove(&decision.request_id);
                }
                _ => {}
            }
        }
        book
    }

    pub fn has_open(&self) -> bool {
        !self.open.is_empty()
    }

    pub fn granted(&self, hash: &str) -> bool {
        self.grants.contains(hash)
    }

    pub fn denied(&self, hash: &str) -> bool {
        self.denied.contains(hash)
    }

    /// Drop session grants. Called after web content enters the session.
    pub fn clear_grants(&mut self) {
        self.grants.clear();
    }

    pub fn remember_open(&mut self, request: PermissionRequest) {
        self.open.insert(request.request_id.clone(), request);
    }

    pub fn remember_decision(
        &mut self,
        request: &PermissionRequest,
        decision: &PermissionDecision,
    ) {
        self.decided.insert(decision.request_id.clone());
        self.open.remove(&decision.request_id);
        if decision.decision == Decision::Allow && decision.scope == Scope::Session {
            self.grants.insert(request.hash.clone());
        }
        if decision.decision == Decision::Deny {
            self.denied.insert(request.hash.clone());
        }
    }

    pub fn answer(
        &self,
        request_id: &str,
        scope: Scope,
    ) -> Result<&PermissionRequest, AnswerError> {
        if self.decided.contains(request_id) {
            return Err(AnswerError::AlreadyDecided);
        }
        let Some(request) = self.open.get(request_id) else {
            return Err(AnswerError::Unknown);
        };
        if !request.scopes.contains(&scope) {
            return Err(AnswerError::ScopeRefused);
        }
        Ok(request)
    }
}

pub fn strip_action(action: &PermissionAction) -> PermissionAction {
    PermissionAction {
        kind: action.kind,
        title: strip_text(&action.title),
        program: action.program.as_deref().map(strip_text),
        args: action.args.iter().map(|arg| strip_text(arg)).collect(),
        cwd: action.cwd.as_deref().map(strip_text),
        url: action.url.as_deref().map(strip_text),
        warnings: action.warnings.iter().map(|w| strip_text(w)).collect(),
    }
}

pub fn action_hash(action: &PermissionAction) -> String {
    let bytes = serde_json::to_vec(action).unwrap_or_default();
    sha256_hex(&bytes)
}

pub fn scopes_for(kind: ActionKind) -> Vec<Scope> {
    match kind {
        // A shell or a network command is never granted for the rest of the session.
        ActionKind::Shell | ActionKind::NetworkShell => vec![Scope::Once],
        // Web calls and launches are approved one at a time. There is no session grant.
        ActionKind::WebSearch | ActionKind::WebFetch | ActionKind::LaunchApp => vec![Scope::Once],
        ActionKind::Git | ActionKind::Mcp => vec![Scope::Once, Scope::Session],
    }
}

pub fn new_request_id() -> String {
    let mut rnd = [0u8; 8];
    getrandom::fill(&mut rnd).expect("random");
    format!("apr-{}", hex::encode(rnd))
}

fn strip_text(text: &str) -> String {
    text.chars()
        .filter(|ch| {
            !ch.is_control()
                && !matches!(
                    *ch,
                    '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}'
                )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn action(title: &str) -> PermissionAction {
        PermissionAction {
            kind: ActionKind::Git,
            title: title.into(),
            program: Some("git".into()),
            args: vec!["status".into()],
            cwd: Some(".".into()),
            url: None,
            warnings: vec![],
        }
    }

    #[test]
    fn strip_drops_control_and_bidi() {
        let cleaned = strip_action(&action("git\u{202E}status\n"));
        assert_eq!(cleaned.title, "gitstatus");
    }

    #[test]
    fn hash_changes_when_the_action_changes() {
        let a = strip_action(&action("git status"));
        let mut b = a.clone();
        b.args.push("--short".into());
        assert_ne!(action_hash(&a), action_hash(&b));
    }

    #[test]
    fn second_answer_is_already_decided() {
        let mut book = ApprovalBook::default();
        let request = PermissionRequest {
            request_id: "apr-1".into(),
            turn: 1,
            tool_use_id: "t1".into(),
            action: action("git status"),
            hash: "abc".into(),
            scopes: vec![Scope::Once],
        };
        book.remember_open(request.clone());
        book.remember_decision(
            &request,
            &PermissionDecision {
                request_id: "apr-1".into(),
                decision: Decision::Deny,
                scope: Scope::Once,
                by: "user".into(),
            },
        );
        assert_eq!(
            book.answer("apr-1", Scope::Once),
            Err(AnswerError::AlreadyDecided)
        );
    }
}
