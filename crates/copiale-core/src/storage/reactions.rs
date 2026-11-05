//! Reactions to messages, one per person, and the quick reactions.

use super::StorageError;
use super::database::{Database, database_error};
use super::messages::{author_bytes, load_message, millis, service_id, timestamp};
use crate::model::{ChatRef, Destination, Message, MessageId, Reacted, Reaction, Timestamp};
use crate::text::is_reaction;

/// Most reactions kept per author for messages not stored yet; older ones
/// are dropped first.
const MAX_PENDING_PER_AUTHOR: i64 = 100;

/// How many quick reactions the phone keeps.
const QUICK_REACTIONS: usize = 6;

const REACTION_EMOJI: &str = "reaction_emoji";

impl Database {
    /// Stores a reaction, or its removal, unless a later one by the same
    /// author is stored; returns the message it's on as it now is. One for
    /// a message not stored yet waits for it, up to
    /// [`MAX_PENDING_PER_AUTHOR`]; `None` then, and for messages that take
    /// none, unknown conversations and emoji that aren't one.
    pub(crate) async fn apply_reaction(
        &self,
        reacted: &Reacted,
        now: Timestamp,
    ) -> Result<Option<Message>, StorageError> {
        if reacted
            .emoji
            .as_deref()
            .is_some_and(|emoji| !is_reaction(emoji))
        {
            return Ok(None);
        }
        let chat = match reacted.destination {
            Destination::Contact(peer) => ChatRef::Contact(peer),
            Destination::Group(group) => ChatRef::Group(group.key.id()),
        };
        let Some(conversation) = self.chat_conversation(chat).await? else {
            return Ok(None);
        };
        let mut tx = self.begin_write().await?;
        let target_author = author_bytes(reacted.target_author);
        let author = author_bytes(reacted.author);
        let changed = sqlx::query(
            "INSERT INTO reactions
                 (conversation_id, target_author, target_sent_at, author, emoji, sent_at,
                  received_at)
             VALUES (?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT (conversation_id, target_author, target_sent_at, author) DO UPDATE
                 SET emoji = excluded.emoji, sent_at = excluded.sent_at,
                     received_at = excluded.received_at
                 WHERE excluded.sent_at > reactions.sent_at
                   AND excluded.emoji IS NOT reactions.emoji",
        )
        .bind(conversation.get())
        .bind(&target_author)
        .bind(millis(reacted.target))
        .bind(&author)
        .bind(reacted.emoji.as_deref())
        .bind(millis(reacted.sent_at))
        .bind(millis(now))
        .execute(&mut *tx)
        .await
        .map_err(database_error)?
        .rows_affected()
            > 0;
        let target: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM messages WHERE conversation_id = ? AND author = ? AND sent_at = ?",
        )
        .bind(conversation.get())
        .bind(&target_author)
        .bind(millis(reacted.target))
        .fetch_optional(&mut *tx)
        .await
        .map_err(database_error)?;
        let message = match target {
            Some(id) if changed => load_message(&mut tx, MessageId::new(id))
                .await?
                .filter(|message| message.content.takes_reactions()),
            Some(_) => None,
            None => {
                sqlx::query(
                    "DELETE FROM reactions
                     WHERE (conversation_id, target_author, target_sent_at, author) IN (
                         SELECT r.conversation_id, r.target_author, r.target_sent_at, r.author
                         FROM reactions r
                         WHERE r.author = ?1 AND NOT EXISTS (
                             SELECT 1 FROM messages m
                             WHERE m.conversation_id = r.conversation_id
                               AND m.author = r.target_author AND m.sent_at = r.target_sent_at
                         )
                         ORDER BY r.received_at DESC LIMIT -1 OFFSET ?2
                     )",
                )
                .bind(&author)
                .bind(MAX_PENDING_PER_AUTHOR)
                .execute(&mut *tx)
                .await
                .map_err(database_error)?;
                None
            }
        };
        tx.commit().await.map_err(database_error)?;
        Ok(message)
    }

    /// Drops reactions that arrived before `before` for messages still not
    /// stored; returns how many.
    pub(crate) async fn expire_pending_reactions(
        &self,
        before: Timestamp,
    ) -> Result<u64, StorageError> {
        let result = sqlx::query(
            "DELETE FROM reactions AS r
             WHERE r.received_at < ? AND NOT EXISTS (
                 SELECT 1 FROM messages m
                 WHERE m.conversation_id = r.conversation_id AND m.author = r.target_author
                   AND m.sent_at = r.target_sent_at
             )",
        )
        .bind(millis(before))
        .execute(&self.app)
        .await
        .map_err(database_error)?;
        Ok(result.rows_affected())
    }

    /// The quick reactions as the phone last had them, empty for the
    /// defaults; `None` if never read.
    pub(crate) async fn reaction_emoji(&self) -> Result<Option<Vec<String>>, StorageError> {
        let value: Option<String> = sqlx::query_scalar("SELECT value FROM app_meta WHERE key = ?")
            .bind(REACTION_EMOJI)
            .fetch_optional(&self.app)
            .await
            .map_err(database_error)?;
        Ok(value.map(|value| value.lines().map(str::to_owned).collect()))
    }

    /// Keeps the phone's quick reactions: the first few, if each is one
    /// emoji; else none, for the defaults.
    pub(crate) async fn set_reaction_emoji(&self, emoji: &[String]) -> Result<(), StorageError> {
        let valid = emoji.iter().all(|emoji| is_reaction(emoji));
        let value = match valid {
            true => emoji
                .iter()
                .take(QUICK_REACTIONS)
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join("\n"),
            false => String::new(),
        };
        sqlx::query(
            "INSERT INTO app_meta (key, value) VALUES (?, ?)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        )
        .bind(REACTION_EMOJI)
        .bind(value)
        .execute(&self.app)
        .await
        .map_err(database_error)?;
        Ok(())
    }
}

/// Fills in `message`'s reactions, oldest first; none for messages that
/// take none.
pub(super) async fn resolve_reactions(
    conn: &mut sqlx::SqliteConnection,
    message: &mut Message,
) -> Result<(), StorageError> {
    message.reactions.clear();
    if !message.content.takes_reactions() {
        return Ok(());
    }
    let rows: Vec<(Vec<u8>, String, i64)> = sqlx::query_as(
        "SELECT author, emoji, sent_at FROM reactions
         WHERE conversation_id = ? AND target_author = ? AND target_sent_at = ?
           AND emoji IS NOT NULL
         ORDER BY sent_at, author",
    )
    .bind(message.conversation.get())
    .bind(author_bytes(message.sender))
    .bind(millis(message.sent_at))
    .fetch_all(&mut *conn)
    .await
    .map_err(database_error)?;
    for (author, emoji, sent_at) in rows {
        let author = (!author.is_empty())
            .then(|| service_id(&author))
            .transpose()?;
        message.reactions.push(Reaction {
            author,
            emoji,
            sent_at: timestamp(sent_at),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        Change, ChatRef, Content, GroupMasterKey, GroupRef, MessageChange, MessageRef,
    };
    use crate::storage::testing::{at, db, peer};

    async fn incoming(db: &Database, from: u128, sent_at: u64) -> Message {
        db.add_message(
            &Destination::Contact(peer(from)),
            Some(peer(from)),
            at(sent_at),
            &Content::text("hi"),
            None,
            Some(at(sent_at)),
            at(0),
        )
        .await
        .unwrap()
        .unwrap()
    }

    fn reacted(by: Option<u128>, emoji: Option<&str>, sent_at: u64) -> Reacted {
        Reacted {
            destination: Destination::Contact(peer(1)),
            author: by.map(peer),
            target_author: Some(peer(1)),
            target: at(100),
            emoji: emoji.map(str::to_owned),
            sent_at: at(sent_at),
        }
    }

    fn emoji(message: &Message) -> Vec<(Option<u128>, &str)> {
        message
            .reactions
            .iter()
            .map(|reaction| {
                let author = reaction.author.map(|author| author.uuid().as_u128());
                (author, reaction.emoji.as_str())
            })
            .collect()
    }

    #[tokio::test]
    async fn one_reaction_per_author_the_latest() {
        let (_dir, db) = db().await;
        incoming(&db, 1, 100).await;

        let message = db
            .apply_reaction(&reacted(Some(1), Some("👍"), 200), at(0))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(emoji(&message), [(Some(1), "👍")]);
        let message = db
            .apply_reaction(&reacted(None, Some("❤️"), 210), at(0))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(emoji(&message), [(Some(1), "👍"), (None, "❤️")]);
        let message = db
            .apply_reaction(&reacted(Some(1), Some("😂"), 220), at(0))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(emoji(&message), [(None, "❤️"), (Some(1), "😂")]);

        let older = reacted(Some(1), Some("😢"), 205);
        assert_eq!(db.apply_reaction(&older, at(0)).await.unwrap(), None);
        let same = reacted(Some(1), Some("😂"), 230);
        assert_eq!(db.apply_reaction(&same, at(0)).await.unwrap(), None);

        let message = db
            .apply_reaction(&reacted(Some(1), None, 240), at(0))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(emoji(&message), [(None, "❤️")]);
        // An add sent before the removal doesn't bring it back.
        let late = reacted(Some(1), Some("😂"), 235);
        assert_eq!(db.apply_reaction(&late, at(0)).await.unwrap(), None);

        let loaded = db.message(message.id).await.unwrap().unwrap();
        assert_eq!(emoji(&loaded), [(None, "❤️")]);
        db.close().await;
    }

    #[tokio::test]
    async fn only_single_emoji_react() {
        let (_dir, db) = db().await;
        incoming(&db, 1, 100).await;
        for text in ["ok", "👍👍", "", "👍\u{202e}"] {
            let reaction = reacted(Some(1), Some(text), 200);
            assert_eq!(db.apply_reaction(&reaction, at(0)).await.unwrap(), None);
        }
        let message = db
            .apply_reaction(&reacted(Some(1), Some("👍"), 200), at(0))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(emoji(&message), [(Some(1), "👍")]);
        db.close().await;
    }

    #[tokio::test]
    async fn reactions_before_their_message_wait_for_it() {
        let (_dir, db) = db().await;
        incoming(&db, 1, 50).await;
        let early = reacted(Some(1), Some("👍"), 200);
        assert_eq!(db.apply_reaction(&early, at(0)).await.unwrap(), None);
        let message = incoming(&db, 1, 100).await;
        assert_eq!(emoji(&message), [(Some(1), "👍")]);

        // Unknown conversations take none.
        let elsewhere = Reacted {
            destination: Destination::Contact(peer(9)),
            ..reacted(Some(9), Some("👍"), 200)
        };
        assert_eq!(db.apply_reaction(&elsewhere, at(0)).await.unwrap(), None);
        db.close().await;
    }

    #[tokio::test]
    async fn waiting_reactions_are_bounded_and_expire() {
        let (_dir, db) = db().await;
        incoming(&db, 1, 50).await;
        for n in 0..MAX_PENDING_PER_AUTHOR as u64 + 5 {
            let reaction = Reacted {
                target: at(1_000 + n),
                ..reacted(Some(1), Some("👍"), 2_000 + n)
            };
            db.apply_reaction(&reaction, at(n)).await.unwrap();
        }
        let first = incoming(&db, 1, 1_000).await;
        assert!(first.reactions.is_empty(), "oldest dropped");
        let last = incoming(&db, 1, 1_104).await;
        assert_eq!(emoji(&last), [(Some(1), "👍")]);

        assert_eq!(db.expire_pending_reactions(at(5)).await.unwrap(), 0);
        let expired = db.expire_pending_reactions(at(200)).await.unwrap();
        assert_eq!(expired, MAX_PENDING_PER_AUTHOR as u64 - 1);
        let kept = db.message(last.id).await.unwrap().unwrap();
        assert_eq!(
            emoji(&kept),
            [(Some(1), "👍")],
            "stored targets keep theirs"
        );
        db.close().await;
    }

    #[tokio::test]
    async fn reactions_go_with_their_message() {
        let (_dir, db) = db().await;
        let message = incoming(&db, 1, 100).await;
        db.apply_reaction(&reacted(Some(1), Some("👍"), 200), at(0))
            .await
            .unwrap();

        let delete = MessageChange {
            destination: Destination::Contact(peer(1)),
            author: Some(peer(1)),
            target: at(100),
            server_at: at(100),
            change: Change::Delete,
        };
        let deleted = db.apply_change(&delete, at(0)).await.unwrap().unwrap();
        assert!(deleted.reactions.is_empty(), "deleted messages show none");
        let late = reacted(None, Some("❤️"), 300);
        assert_eq!(db.apply_reaction(&late, at(0)).await.unwrap(), None);

        let gone = MessageRef {
            chat: ChatRef::Contact(peer(1)),
            author: Some(peer(1)),
            sent_at: at(100),
        };
        db.delete_messages(&[gone]).await.unwrap();
        let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM reactions")
            .fetch_one(&db.app)
            .await
            .unwrap();
        assert_eq!(rows, 0);
        assert_eq!(message.id, deleted.id);
        db.close().await;
    }

    #[tokio::test]
    async fn group_reactions_find_their_message() {
        let (_dir, db) = db().await;
        let group = Destination::Group(GroupRef {
            key: GroupMasterKey::new([3; 32]),
            revision: 1,
        });
        let ours = db
            .add_message(
                &group,
                None,
                at(100),
                &Content::text("hi"),
                None,
                None,
                at(0),
            )
            .await
            .unwrap()
            .unwrap();
        let reaction = Reacted {
            destination: group,
            author: Some(peer(2)),
            target_author: None,
            target: at(100),
            emoji: Some("🎉".into()),
            sent_at: at(200),
        };
        let message = db.apply_reaction(&reaction, at(0)).await.unwrap().unwrap();
        assert_eq!(message.id, ours.id);
        assert_eq!(emoji(&message), [(Some(2), "🎉")]);
        db.close().await;
    }

    #[tokio::test]
    async fn reaction_lines_are_dropped() {
        let (_dir, db) = db().await;
        let kept = incoming(&db, 1, 50).await;
        sqlx::query(
            "INSERT INTO messages
                 (conversation_id, outgoing, author, sent_at, received_at, body, content, read)
             VALUES (?, 0, ?, 60, 0, '', '{\"reaction\":{\"emoji\":\"👍\"}}', 1)",
        )
        .bind(kept.conversation.get())
        .bind(author_bytes(Some(peer(1))))
        .execute(&db.app)
        .await
        .unwrap();

        let migration = include_str!("../../migrations/20261105120000_reactions.sql");
        sqlx::raw_sql("DROP TRIGGER reactions_follow_messages; DROP TABLE reactions")
            .execute(&db.app)
            .await
            .unwrap();
        sqlx::raw_sql(migration).execute(&db.app).await.unwrap();

        let left: Vec<i64> = sqlx::query_scalar("SELECT id FROM messages")
            .fetch_all(&db.app)
            .await
            .unwrap();
        assert_eq!(left, [kept.id.get()]);
        db.close().await;
    }

    #[tokio::test]
    async fn quick_reactions_round_trip() {
        let (_dir, db) = db().await;
        assert_eq!(db.reaction_emoji().await.unwrap(), None);
        let set: Vec<String> = ["🔥", "👍", "❤️", "😂", "😮", "😢", "🙏"]
            .map(str::to_owned)
            .to_vec();
        db.set_reaction_emoji(&set).await.unwrap();
        assert_eq!(db.reaction_emoji().await.unwrap().unwrap(), set[..6]);
        db.set_reaction_emoji(&["👍".into(), "a\nb".into()])
            .await
            .unwrap();
        assert_eq!(db.reaction_emoji().await.unwrap(), Some(Vec::new()));
        db.close().await;
    }
}
