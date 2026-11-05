//! A message's reactions as the log shows them, and the quick reactions.

use copiale_core::{Reaction, ServiceId};

/// Signal's quick reactions, until the phone's are known.
pub const DEFAULT_REACTIONS: [&str; 6] = ["❤️", "👍", "👎", "😂", "😮", "😢"];

/// Most emoji a reaction line shows unless selected; the rest count as
/// `+N`.
pub const MAX_SHOWN: usize = 6;

/// One emoji's reactions to a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReactionChip {
    pub emoji: String,
    /// Who reacted with it, in order; "you" for this account.
    pub names: Vec<String>,
    /// Ours is among them.
    pub mine: bool,
}

impl ReactionChip {
    /// `👍 2`, the count left out at 1; with `names`, `👍 bob, you`.
    pub fn label(&self, names: bool) -> String {
        match (names, self.names.len()) {
            (true, _) => format!("{} {}", self.emoji, self.names.join(", ")),
            (false, 1) => self.emoji.clone(),
            (false, count) => format!("{} {count}", self.emoji),
        }
    }
}

/// `reactions` by emoji, most reacted first, ties by who reacted first;
/// `name` names authors.
pub fn chips(reactions: &[Reaction], name: impl Fn(ServiceId) -> String) -> Vec<ReactionChip> {
    let mut chips: Vec<ReactionChip> = Vec::new();
    for reaction in reactions {
        let ix = match chips.iter().position(|chip| chip.emoji == reaction.emoji) {
            Some(ix) => ix,
            None => {
                chips.push(ReactionChip {
                    emoji: reaction.emoji.clone(),
                    names: Vec::new(),
                    mine: false,
                });
                chips.len() - 1
            }
        };
        let chip = &mut chips[ix];
        chip.names
            .push(reaction.author.map_or_else(|| "you".into(), &name));
        chip.mine |= reaction.author.is_none();
    }
    // Stable: ties keep who reacted first.
    chips.sort_by_key(|chip| std::cmp::Reverse(chip.names.len()));
    chips
}

/// The phone's quick reactions, or Signal's.
pub fn quick(phone: &[String]) -> Vec<String> {
    if phone.is_empty() {
        DEFAULT_REACTIONS.map(str::to_owned).to_vec()
    } else {
        phone.to_vec()
    }
}

#[cfg(test)]
mod tests {
    use copiale_core::Timestamp;
    use uuid::Uuid;

    use super::*;

    fn peer(n: u128) -> ServiceId {
        ServiceId::new(Uuid::from_u128(n))
    }

    fn reaction(author: Option<u128>, emoji: &str) -> Reaction {
        Reaction {
            author: author.map(peer),
            emoji: emoji.into(),
            sent_at: Timestamp::from_millis(0),
        }
    }

    fn name(id: ServiceId) -> String {
        format!("p{}", id.uuid().as_u128())
    }

    #[test]
    fn chips_group_by_emoji_most_first() {
        let reactions = [
            reaction(Some(1), "❤️"),
            reaction(Some(2), "👍"),
            reaction(None, "👍"),
            reaction(Some(3), "😂"),
        ];
        let chips = chips(&reactions, name);
        let labels: Vec<_> = chips.iter().map(|chip| chip.label(false)).collect();
        assert_eq!(labels, ["👍 2", "❤️", "😂"]);
        let mine: Vec<_> = chips.iter().map(|chip| chip.mine).collect();
        assert_eq!(mine, [true, false, false]);
        assert_eq!(chips[0].label(true), "👍 p2, you");
    }

    #[test]
    fn quick_reactions_default_to_signals() {
        assert_eq!(quick(&[]), DEFAULT_REACTIONS);
        assert_eq!(quick(&["🔥".into()]), ["🔥"]);
    }
}
