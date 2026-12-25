use std::sync::{Arc, Mutex};

use qmetaobject::{prelude::QObject, qt_base_class, qt_method};
use tokio::sync::oneshot;

#[derive(Debug)]
pub enum MessageBoxResult {
    OK,
}

pub type PendingReply = Arc<Mutex<Option<oneshot::Sender<MessageBoxResult>>>>;

#[derive(QObject)]
pub struct MessageBoxHelper {
    base: qt_base_class!(trait QObject),
    pending_reply: PendingReply,
    send_result: qt_method!(fn(&self, result: u8)),
}

impl MessageBoxHelper {
    pub fn new(pending_reply: PendingReply) -> Self {
        Self {
            base: Default::default(),
            pending_reply,
            send_result: Default::default(),
        }
    }

    fn send_result(&self, _result: u8) {
        if let Some(reply) = self.pending_reply.lock().unwrap().take() {
            let _ = reply.send(MessageBoxResult::OK);
        }
    }
}

impl Default for MessageBoxHelper {
    fn default() -> Self {
        Self {
            base: Default::default(),
            pending_reply: Arc::new(Mutex::new(None)),
            send_result: Default::default(),
        }
    }
}
