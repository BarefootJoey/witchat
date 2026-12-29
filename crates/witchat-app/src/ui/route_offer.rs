//! When we may send our Nostr route (Noise `0x22`) and what a received one
//! does (iOS `isEligibleForNostrRouteExchange`, `handleNostrRouteExchangePayload`).

use super::App;
use crate::inbox::{Conversation, Inbox};
use crate::mesh_worker::Command;
use crate::social::Social;

/// We favorite or verified the peer, or both sides wrote in our 1:1 chat;
/// never a blocked peer or one whose fingerprint we do not know.
pub(super) fn route_eligible(social: &Social, inbox: &Inbox, id: &str, fingerprint: Option<&str>) -> bool {
    let Some(fp) = fingerprint else { return false };
    !social.is_blocked(fp)
        && (social.is_favorite(fp) || social.is_verified(fp) || inbox.has_mutual_dm(&Conversation::Dm(id.to_string())))
}

/// iOS refuses a route claiming an npub another contact already holds.
pub(super) fn route_accepted(social: &Social, fingerprint: &str, npub: &str) -> bool {
    social.npub_owner(npub).is_none_or(|owner| owner == fingerprint)
}

impl App {
    /// Ask the worker to send our route; it sends once per connection and
    /// only over a ready session.
    pub(super) fn offer_route(&self, id: &str) {
        let fingerprint = self.fingerprint_of(id);
        if route_eligible(&self.social, &self.inbox, id, fingerprint.as_deref()) {
            self.send(Command::RouteExchange(id.to_string()));
        }
    }

    /// A route the worker verified: an npub another contact holds is refused
    /// (iOS "claiming another peer's npub"); otherwise it is stored on this
    /// contact and ours goes back when the peer is eligible.
    pub(super) fn on_nostr_route(&mut self, id: String, fingerprint: String, npub: String) {
        if !route_accepted(&self.social, &fingerprint, &npub) {
            tracing::warn!(peer = %id, "nostr route: npub already belongs to another contact; dropped");
            return;
        }
        self.sync_contact(&id, &fingerprint, Some(npub));
        self.offer_route(&id);
    }
}

#[cfg(test)]
mod tests {
    use super::{route_accepted, route_eligible};
    use crate::inbox::Inbox;
    use crate::social::Social;
    use witchat_core::ChatLine;
    use witchat_protocol::PeerId;

    fn dm(inbox: &mut Inbox, is_self: bool) {
        let line = ChatLine {
            id: "x".into(),
            from: "bob".into(),
            peer_id: Some(PeerId::from_hex("aa")),
            content: "hi".into(),
            timestamp_ms: 1,
            is_self,
            is_private: true,
        };
        inbox.push(line, &crate::inbox::Conversation::Mesh);
    }

    #[test]
    fn eligible_when_favorite_verified_or_both_wrote_never_when_blocked() {
        let mut social = Social::default();
        let mut inbox = Inbox::default();
        assert!(!route_eligible(&social, &inbox, "aa", None), "unknown fingerprint");
        assert!(!route_eligible(&social, &inbox, "aa", Some("fp")));

        dm(&mut inbox, true);
        assert!(!route_eligible(&social, &inbox, "aa", Some("fp")), "only we wrote");
        inbox.push_system(&crate::inbox::Conversation::Dm("aa".into()), "notice".into());
        assert!(!route_eligible(&social, &inbox, "aa", Some("fp")), "a notice is not their line");
        dm(&mut inbox, false);
        assert!(route_eligible(&social, &inbox, "aa", Some("fp")), "both wrote");
        assert!(!route_eligible(&social, &inbox, "bb", Some("fp")), "another chat");

        let empty = Inbox::default();
        Social::set(&mut social.favorites, "fp", true);
        assert!(route_eligible(&social, &empty, "aa", Some("fp")), "favorite");
        Social::set(&mut social.favorites, "fp", false);
        Social::set(&mut social.verified, "fp", true);
        assert!(route_eligible(&social, &empty, "aa", Some("fp")), "verified");
        Social::set(&mut social.blocked, "fp", true);
        assert!(!route_eligible(&social, &inbox, "aa", Some("fp")), "blocked");
    }

    #[test]
    fn a_route_may_not_take_another_contacts_npub() {
        let mut social = Social::default();
        assert!(route_accepted(&social, "fp", "npub1x"), "nobody holds it");
        social.upsert_contact("fp", "bob", "aa", Some("npub1x".into()));
        assert!(route_accepted(&social, "fp", "npub1x"), "the same contact again");
        assert!(!route_accepted(&social, "other", "npub1x"), "someone else's npub");
    }

    #[test]
    fn they_alone_writing_is_not_mutual() {
        let mut inbox = Inbox::default();
        dm(&mut inbox, false);
        assert!(!route_eligible(&Social::default(), &inbox, "aa", Some("fp")));
    }
}
