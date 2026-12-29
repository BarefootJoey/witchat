//! Tests for the sidebar menus' pure parts: entries, questions, effects.

use super::*;

fn person(known: bool, muted: bool, blocked: bool) -> PersonState {
    PersonState { known, pinned: false, unread: false, muted, blocked }
}

#[test]
fn a_person_menu_follows_ios_once_the_fingerprint_is_known() {
    use Action::*;
    assert_eq!(person_actions(person(true, false, false)), [Message, Fingerprint, Pin, MarkUnread, Mute, Block]);
    assert_eq!(person_actions(person(true, true, false)), [Message, Fingerprint, Pin, MarkUnread, Unmute, Block]);
    assert_eq!(person_actions(person(true, false, true)), [Message, Fingerprint, Pin, MarkUnread, Mute, Unblock]);
    let pinned = PersonState { pinned: true, unread: true, ..person(true, false, false) };
    assert_eq!(person_actions(pinned), [Message, Fingerprint, Unpin, MarkRead, Mute, Block]);
}

#[test]
fn before_an_announce_a_person_can_only_be_messaged_or_marked() {
    for (muted, blocked) in [(false, false), (true, true)] {
        assert_eq!(person_actions(person(false, muted, blocked)), [Action::Message, Action::MarkUnread]);
    }
    let unread = PersonState { unread: true, ..person(false, false, false) };
    assert_eq!(person_actions(unread), [Action::Message, Action::MarkRead]);
}

#[test]
fn a_group_menu_opens_or_leaves() {
    use Action::*;
    assert_eq!(group_actions(GroupState::default()), [Open, Pin, MarkUnread, Mute, Leave]);
    let all = GroupState { pinned: true, unread: true, muted: true };
    assert_eq!(group_actions(all), [Open, Unpin, MarkRead, Unmute, Leave]);
}

#[test]
fn block_and_leave_ask_first_and_are_red() {
    use Action::*;
    let person = Target::Person("p".into());
    for action in [Block, Leave] {
        assert!(asks_first(action, &person), "{action:?}");
        assert_eq!(on_pick(action, &person), Some(action));
        assert!(is_danger(action), "{action:?}");
        assert!(label(action).ends_with('…'), "{action:?}");
    }
    for action in
        [Message, Fingerprint, Pin, Unpin, Mute, Unmute, Unblock, Open, CopyInvite, Bookmark, Unbookmark, LeaveChannel]
    {
        assert!(!is_danger(action), "{action:?}");
    }
    for action in [
        Message,
        Fingerprint,
        Pin,
        Unpin,
        MarkUnread,
        MarkRead,
        Mute,
        Unmute,
        Unblock,
        Open,
        Bookmark,
        Unbookmark,
        LeaveChannel,
    ] {
        assert!(!asks_first(action, &Target::Channel("9q8yyk".into())), "{action:?}");
        assert_eq!(on_pick(action, &person), None);
    }
}

#[test]
fn a_channel_menu_opens_shares_bookmarks_and_leaves() {
    use Action::*;
    assert_eq!(channel_actions(false), [Open, CopyInvite, Bookmark, LeaveChannel]);
    assert_eq!(channel_actions(true), [Open, CopyInvite, Unbookmark, LeaveChannel]);
}

#[test]
fn sharing_a_neighborhood_or_finer_asks_first_as_ios_does() {
    let ask = |cell: &str| asks_first(Action::CopyInvite, &Target::Channel(cell.into()));
    assert!(!ask("9q8yy"));
    assert!(ask("9q8yyk"));
    assert!(ask("9q8yykw"));
    assert!(!asks_first(Action::CopyInvite, &Target::Group("9q8yyk".into())));
}

#[test]
fn the_invite_is_ios_text_in_lowercase() {
    assert_eq!(
        invite("9Q8YY"),
        "join the #9q8yy channel on bitchat: bitchat://geohash/9q8yy — new to bitchat? get it at https://apps.apple.com/us/app/bitchat-mesh/id6748219622 then type #9q8yy under location channels."
    );
}

#[test]
fn copying_bookmarking_and_leaving_a_channel_keep_the_open_chat() {
    assert!(opens_chat(Effect::Nothing));
    assert!(opens_chat(Effect::Fingerprints));
    assert!(!opens_chat(Effect::ToggleMute));
    assert!(!opens_chat(Effect::TogglePin));
    assert!(!opens_chat(Effect::Mark(true)));
    assert!(!opens_chat(Effect::Mark(false)));
    assert!(opens_chat(Effect::Block(true)));
    assert!(opens_chat(Effect::LeaveGroup));
    assert!(!opens_chat(Effect::CopyInvite));
    assert!(!opens_chat(Effect::ToggleBookmark));
    assert!(!opens_chat(Effect::LeaveChannel));
}

#[test]
fn only_leave_leaves_and_only_block_blocks() {
    use Action::*;
    assert_eq!(effect(Leave), Effect::LeaveGroup);
    assert_eq!(effect(Block), Effect::Block(true));
    assert_eq!(effect(Unblock), Effect::Block(false));
    assert_eq!(effect(Fingerprint), Effect::Fingerprints);
    assert_eq!(effect(Pin), Effect::TogglePin);
    assert_eq!(effect(MarkUnread), Effect::Mark(true));
    assert_eq!(effect(MarkRead), Effect::Mark(false));
    assert_eq!(effect(Unpin), Effect::TogglePin);
    assert_eq!(effect(Mute), Effect::ToggleMute);
    assert_eq!(effect(Unmute), Effect::ToggleMute);
    assert_eq!(effect(Open), Effect::Nothing);
    assert_eq!(effect(Message), Effect::Nothing);
    assert_eq!(effect(CopyInvite), Effect::CopyInvite);
    assert_eq!(effect(Bookmark), Effect::ToggleBookmark);
    assert_eq!(effect(Unbookmark), Effect::ToggleBookmark);
    assert_eq!(effect(LeaveChannel), Effect::LeaveChannel);
}

#[test]
fn each_question_names_the_row_and_its_yes() {
    assert_eq!(question(Action::Block, "anon8911"), ("block anon8911?".into(), "block"));
    assert_eq!(question(Action::Leave, "labcrew"), ("leave labcrew?".into(), "leave"));
    assert_eq!(question(Action::CopyInvite, "#9q8yyk").1, "copy anyway");
    assert!(question(Action::CopyInvite, "#9q8yyk").0.starts_with("#9q8yyk is a small area"));
}

#[test]
fn a_person_pins_and_mutes_by_fingerprint_a_group_by_its_key_and_a_channel_not_at_all() {
    let fp = || Some("ab12".to_string());
    assert_eq!(chat_key_for(&Target::Person("p".into()), fp()), fp());
    assert_eq!(chat_key_for(&Target::Person("p".into()), None), None);
    assert_eq!(chat_key_for(&Target::Group("crew".into()), fp()), Some("group:crew".into()));
    assert_eq!(chat_key_for(&Target::Channel("9q8yy".into()), fp()), None);
}

#[test]
fn each_row_opens_its_own_chat() {
    assert_eq!(conversation(&Target::Person("p".into())), Conversation::Dm("p".into()));
    assert_eq!(conversation(&Target::Group("g".into())), Conversation::Group("g".into()));
    assert_eq!(conversation(&Target::Channel("c".into())), Conversation::Geo("c".into()));
}

#[test]
fn each_entry_is_named_apart() {
    use Action::*;
    let all = [
        Message,
        Fingerprint,
        Pin,
        Unpin,
        MarkUnread,
        MarkRead,
        Mute,
        Unmute,
        Block,
        Unblock,
        Open,
        Leave,
        CopyInvite,
        Bookmark,
        Unbookmark,
        LeaveChannel,
    ];
    let names: std::collections::HashSet<_> = all.iter().map(|a| label(*a)).collect();
    assert_eq!(names.len(), all.len());
}
