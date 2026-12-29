use std::collections::HashMap;
use std::time::{Duration, Instant};
use witchat_crypto::{NoiseRole, NoiseSession};
use witchat_protocol::PeerId;

/// iOS `NoiseSecurityConstants.sessionTimeout`: a session this old is not
/// used again.
pub const SESSION_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
/// iOS `needsRenegotiation` (#1675) rekeys at 90 % of the timeout, so a busy
/// session that never idles still gets fresh keys before the cutoff.
pub const REKEY_AFTER: Duration = Duration::from_secs(24 * 60 * 60 * 9 / 10);

#[derive(Default)]
pub struct SessionTable {
    sessions: HashMap<String, NoiseSession>,
    /// When each session's handshake began (iOS `sessionStartTime`).
    started: HashMap<String, Instant>,
}

impl SessionTable {
    pub fn get(&self, peer: &PeerId) -> Option<&NoiseSession> {
        self.sessions.get(&peer.hex)
    }

    pub fn get_mut(&mut self, peer: &PeerId) -> Option<&mut NoiseSession> {
        self.sessions.get_mut(&peer.hex)
    }

    pub fn insert(&mut self, peer: PeerId, session: NoiseSession) {
        self.started.insert(peer.hex.clone(), Instant::now());
        self.sessions.insert(peer.hex, session);
    }

    pub fn remove(&mut self, peer: &PeerId) {
        self.sessions.remove(&peer.hex);
        self.started.remove(&peer.hex);
    }

    pub fn ensure(
        &mut self,
        peer: PeerId,
        role: NoiseRole,
        local_static: &[u8; 32],
    ) -> Result<&mut NoiseSession, String> {
        if !self.sessions.contains_key(&peer.hex) {
            let session = NoiseSession::new(role, local_static).map_err(|e| e.to_string())?;
            self.started.insert(peer.hex.clone(), Instant::now());
            self.sessions.insert(peer.hex.clone(), session);
        }
        Ok(self.sessions.get_mut(&peer.hex).unwrap())
    }

    /// Drop any in-progress handshake and start again with `role`.
    pub fn reset(
        &mut self,
        peer: PeerId,
        role: NoiseRole,
        local_static: &[u8; 32],
    ) -> Result<&mut NoiseSession, String> {
        self.remove(&peer);
        self.ensure(peer, role, local_static)
    }

    pub fn is_ready(&self, peer: &PeerId) -> bool {
        self.sessions.get(&peer.hex).is_some_and(|s| s.is_transport())
    }

    pub fn ready_count(&self) -> usize {
        self.sessions.values().filter(|s| s.is_transport()).count()
    }

    /// Established sessions whose handshake began at least `age` before
    /// `now`, with that age.
    pub fn transport_older_than(&self, age: Duration, now: Instant) -> Vec<(PeerId, Duration)> {
        self.sessions
            .iter()
            .filter(|(_, s)| s.is_transport())
            .filter_map(|(hex, _)| {
                let elapsed = now.saturating_duration_since(*self.started.get(hex)?);
                (elapsed >= age).then(|| (PeerId::from_hex(hex.clone()), elapsed))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_is_rekeyed_at_ninety_percent_of_its_life() {
        assert_eq!(REKEY_AFTER, Duration::from_secs(77_760));
        assert_eq!(SESSION_MAX_AGE, Duration::from_secs(86_400));
    }

    #[test]
    fn an_inserted_session_is_held_and_dated() {
        let mut table = SessionTable::default();
        let peer = PeerId::from_hex("ab".repeat(8));
        let before = Instant::now();
        table.insert(peer.clone(), NoiseSession::new(NoiseRole::Initiator, &[7; 32]).unwrap());
        assert!(table.get(&peer).is_some());
        assert!(table.started[&peer.hex] >= before);
    }
}
