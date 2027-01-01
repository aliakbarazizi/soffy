//! What the core tells the UI while sessions run. The shell forwards each
//! event to the web view under `channel()` with `payload()` as its body.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::types::{ConnectStage, ForwardStatus, Transfer};

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    TermData {
        session_id: String,
        data: Vec<u8>,
    },
    /// How far the connection for a terminal has got, while it is opening.
    TermPhase {
        session_id: String,
        stage: ConnectStage,
    },
    TermExit {
        session_id: String,
        reason: Option<String>,
    },
    SftpTransfer(Transfer),
    SftpTransfersCleared,
    ForwardStatus(ForwardStatus),
}

impl Event {
    pub fn channel(&self) -> &'static str {
        match self {
            Event::TermData { .. } => "term:data",
            Event::TermPhase { .. } => "term:phase",
            Event::TermExit { .. } => "term:exit",
            Event::SftpTransfer(_) => "sftp:transfer",
            Event::SftpTransfersCleared => "sftp:transfersCleared",
            Event::ForwardStatus(_) => "forward:status",
        }
    }

    pub fn payload(&self) -> Value {
        match self {
            Event::TermData { session_id, data } => {
                json!({ "sessionId": session_id, "data": data })
            }
            Event::TermPhase { session_id, stage } => {
                json!({ "sessionId": session_id, "stage": stage })
            }
            Event::TermExit { session_id, reason } => {
                json!({ "sessionId": session_id, "reason": reason })
            }
            Event::SftpTransfer(transfer) => json!(transfer),
            Event::SftpTransfersCleared => Value::Null,
            Event::ForwardStatus(status) => json!(status),
        }
    }
}

pub type Emit = Arc<dyn Fn(Event) + Send + Sync>;
