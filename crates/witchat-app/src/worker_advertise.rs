//! Advertising from the worker: the first start, the retries that
//! [`crate::advertise`] schedules, and what the GUI and diagnostics hear.

use crate::mesh_worker::{send, UiEvent, Worker};
use std::time::Instant;

impl Worker {
    /// Try to advertise now and report the role either way.
    pub(crate) async fn start_advertising(&mut self) {
        let Some(central) = self.out.central().cloned() else { return };
        let status = match central.start_peripheral().await {
            Ok(status) => {
                self.advertise.started();
                status
            }
            Err(err) => {
                self.advertise.failed(Instant::now(), err.is_transient());
                format!("central-only: {err}")
            }
        };
        tracing::info!(%status, retry = self.advertise.pending(), "BLE role");
        self.report_role(status);
    }

    pub(crate) fn report_role(&mut self, status: String) {
        let advertising = self.advertise.up();
        send(&self.evt_tx, UiEvent::Radio { advertising, retrying: self.advertise.pending() });
        send(&self.evt_tx, UiEvent::Status(status.clone()));
        self.diag.advertising = advertising;
        self.diag.role = status;
    }

    /// On a timer: retry a failed start once its delay is up, or start again
    /// after the radio came back.
    pub(crate) async fn check_advertising(&mut self) {
        if self.advertise.due(Instant::now()) {
            self.start_advertising().await;
        }
    }
}
