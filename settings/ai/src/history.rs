//! Every row is a completed user/assistant exchange. No streaming fragments,
//! authorization tokens, tool transcripts or extracted documents are stored.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use turso::{BatchStatement as Stmt, Connection, transaction::TransactionBehavior::Immediate};
use uflinux_ai_client::{Profile, chats::*};

pub async fn init(c: &Connection, p: &Profile) -> Result<()> {
    c.execute_batch("CREATE TABLE IF NOT EXISTS chats(id TEXT PRIMARY KEY,title TEXT NOT NULL,updated INTEGER NOT NULL,last INTEGER NOT NULL);
 CREATE INDEX IF NOT EXISTS recent_chat ON chats(last DESC);
 CREATE TABLE IF NOT EXISTS chat_messages(id INTEGER PRIMARY KEY,chat TEXT NOT NULL,question TEXT NOT NULL,answer TEXT NOT NULL,created INTEGER NOT NULL);
 CREATE INDEX IF NOT EXISTS thread ON chat_messages(chat,id);
 CREATE TABLE IF NOT EXISTS chat_sources(message INTEGER PRIMARY KEY,refs TEXT NOT NULL);").await?;
    let mut row = c.query("SELECT identity FROM conversation", ()).await?;
    let prev = row.next().await?.map(|r| r.get::<String>(0)).transpose()?;
    drop(row);
    let identity = p.identity();
    if prev.as_ref() == Some(&identity) {
        return Ok(());
    }
    let mut batch = deletions()?;
    if prev.as_ref() == Some(&p.legacy_identity()) {
        batch.push(Stmt::new("INSERT INTO chat_messages(id,chat,question,answer,created) SELECT id,'legacy',question,answer,0 FROM history ORDER BY id",())?);
        batch.push(Stmt::new("INSERT INTO chats SELECT 'legacy','Previous conversation',0,max(id) FROM chat_messages GROUP BY chat",())?);
    }
    batch.push(Stmt::new("DELETE FROM history", ())?);
    batch.push(Stmt::new("DELETE FROM conversation", ())?);
    batch.push(Stmt::new("INSERT INTO conversation VALUES(?)", [identity])?);
    c.transactional_batch(batch, Immediate).await?;
    Ok(())
}
fn deletions() -> Result<Vec<Stmt>> {
    Ok(vec![
        Stmt::new("DELETE FROM chat_sources", ())?,
        Stmt::new("DELETE FROM chat_messages", ())?,
        Stmt::new("DELETE FROM chats", ())?,
    ])
}
pub async fn save(c: &Connection, id: &str, q: &str, a: &str, sources: &[Source]) -> Result<i64> {
    let now = std::time::UNIX_EPOCH.elapsed()?.as_secs() as i64;
    let mut batch = vec![
        Stmt::new(
            "INSERT INTO chat_messages(chat,question,answer,created) VALUES(?,?,?,?)",
            (id, q, a, now),
        )?,
        Stmt::new(
            "INSERT INTO chats(id,title,updated,last) VALUES(?,?,?,(SELECT max(id) FROM chat_messages)) ON CONFLICT(id) DO UPDATE SET updated=excluded.updated,last=excluded.last",
            (id, title(q), now),
        )?,
    ];
    if !sources.is_empty() {
        let refs = sources
            .iter()
            .cloned()
            .map(|mut s| {
                s.excerpt.clear();
                s
            })
            .collect::<Vec<_>>();
        batch.push(Stmt::new(
            "INSERT INTO chat_sources SELECT max(id),? FROM chat_messages",
            [serde_json::to_string(&refs)?],
        )?);
    }
    c.transactional_batch(batch, Immediate).await?;
    let mut result = c.query("SELECT last FROM chats WHERE id=?", [id]).await?;
    Ok(result
        .next()
        .await?
        .context("Missing conversation")?
        .get(0)?)
}
pub fn id(v: &Value) -> Result<&str> {
    let id = v["conversation"]
        .as_str()
        .context("Select a conversation")?;
    ensure!(
        id == "legacy" || uuid::Uuid::parse_str(id).is_ok(),
        "Invalid conversation"
    );
    Ok(id)
}
pub async fn page(c: &Connection, id: &str, before: i64) -> Result<Vec<Turn>> {
    let mut rows=c.query("SELECT m.id,m.question,m.answer,s.refs FROM chat_messages m LEFT JOIN chat_sources s ON s.message=m.id WHERE m.chat=? AND m.id<? ORDER BY m.id DESC LIMIT ?",(id,before,(PAGE+1) as i64)).await?;
    let mut turns = vec![];
    while let Some(r) = rows.next().await? {
        turns.push(Turn {
            id: r.get(0)?,
            has_older: false,
            question: r.get(1)?,
            answer: r.get(2)?,
            sources: match r.get::<Option<String>>(3)? {
                Some(json) => serde_json::from_str(&json)?,
                None => vec![],
            },
        });
    }
    if turns.len() > PAGE {
        turns.pop();
        turns.last_mut().unwrap().has_older = true;
    }
    turns.reverse();
    Ok(turns)
}
pub async fn context(c: &Connection, id: &str) -> Result<Vec<(String, String)>> {
    let mut rows = c
        .query(
            "SELECT question,answer FROM chat_messages WHERE chat=? ORDER BY id DESC LIMIT 12",
            [id],
        )
        .await?;
    let mut pairs = vec![];
    while let Some(row) = rows.next().await? {
        pairs.push((row.get(0)?, row.get(1)?))
    }
    pairs.reverse();
    Ok(pairs)
}
async fn list(c: &Connection, before: i64, query: &str) -> Result<Vec<Summary>> {
    ensure!(query.len() <= 1024, "Search is too long");
    let mut out = vec![];
    let mut rows = if query.is_empty() {
        c.query("SELECT id,title,updated,last,NULL,'' FROM chats WHERE last<? ORDER BY last DESC LIMIT ?",(before,CHATS as i64)).await?
    } else {
        // Literal substring matches. Restrict results to one exchange per thread.
        c.query("SELECT c.id,c.title,c.updated,c.last,m.id,substr(m.question||' '||m.answer,max(1,instr(lower(m.question||' '||m.answer),lower(?1))-36),130)
 FROM chats c LEFT JOIN chat_messages m ON m.id=(SELECT max(x.id) FROM chat_messages x WHERE x.chat=c.id AND (instr(lower(x.question),lower(?1))>0 OR instr(lower(x.answer),lower(?1))>0))
 WHERE c.last<?2 AND (instr(lower(c.title),lower(?1))>0 OR m.id IS NOT NULL) ORDER BY c.last DESC LIMIT ?3",(query,before,CHATS as i64)).await?
    };
    while let Some(r) = rows.next().await? {
        out.push(Summary {
            id: r.get(0)?,
            title: r.get(1)?,
            updated: r.get(2)?,
            last: r.get(3)?,
            matched: r.get(4)?,
            excerpt: r.get::<Option<String>>(5)?.unwrap_or_default(),
        });
    }
    Ok(out)
}
pub async fn manage(c: &Connection, p: &Profile, op: &str, v: &Value) -> Result<Value> {
    let before = v["before"].as_i64().unwrap_or(i64::MAX);
    if op == "clear-history" {
        c.transactional_batch(deletions()?, Immediate).await?;
        return Ok(json!(true));
    }
    ensure!(p.history, "History disabled");
    match op {
        "history" => Ok(json!(context(c, "legacy").await?)),
        "list-chats" | "search-chats" => Ok(json!(
            list(c, before, v["query"].as_str().unwrap_or("").trim()).await?
        )),
        "get-chat" => {
            let mut turns = page(c, id(v)?, before).await?;
            for t in &mut turns {
                t.sources.retain(|s| crate::index::current(s, p));
            }
            Ok(json!(turns))
        }
        "rename-chat" => {
            let name = v["title"].as_str().unwrap_or("").trim();
            ensure!(
                !name.is_empty()
                    && name.chars().count() <= 96
                    && !name.chars().any(char::is_control),
                "Invalid title"
            );
            ensure!(
                c.execute("UPDATE chats SET title=? WHERE id=?", (name, id(v)?))
                    .await?
                    == 1,
                "Conversation not found"
            );
            Ok(json!(true))
        }
        "delete-chat" => {
            let key = id(v)?;
            c.transactional_batch([Stmt::new("DELETE FROM chat_sources WHERE message IN (SELECT id FROM chat_messages WHERE chat=?)",[key])?,Stmt::new("DELETE FROM chat_messages WHERE chat=?",[key])?,Stmt::new("DELETE FROM chats WHERE id=?",[key])?],Immediate).await?;
            Ok(json!(true))
        }
        _ => anyhow::bail!("Unknown history request"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn migration_paging_isolation_and_deletion() -> Result<()> {
        let db = turso::Builder::new_local(":memory:").build().await?;
        let c = db.connect()?;
        crate::index::init(&c).await?;
        let mut profile = Profile {
            provider: "Local".into(),
            chat: "Chat".into(),
            ..Default::default()
        };
        c.execute(
            "INSERT INTO conversation VALUES(?)",
            [profile.legacy_identity()],
        )
        .await?;
        c.execute(
            "INSERT INTO history(question,answer) VALUES('before upgrade','kept')",
            (),
        )
        .await?;
        init(&c, &profile).await?;
        init(&c, &profile).await?;
        assert_eq!(context(&c, "legacy").await?.len(), 1);
        let id = uuid::Uuid::new_v4().to_string();
        for i in 0..105 {
            save(
                &c,
                &id,
                &format!("Question {i}"),
                if i == 2 { "arctic sunset" } else { "answer" },
                &[],
            )
            .await?;
        }
        assert_eq!(list(&c, i64::MAX, "").await?.len(), 2);
        let matches = list(&c, i64::MAX, "SUNSET").await?;
        assert_eq!(matches.len(), 1);
        assert!(matches[0].excerpt.contains("arctic"));
        let turns = page(&c, &id, i64::MAX).await?;
        assert_eq!(turns.len(), PAGE);
        assert!(turns[0].has_older);
        assert_eq!(
            page(&c, &id, turns[0].id).await?.last().unwrap().question,
            "Question 84"
        );
        assert_eq!(context(&c, &id).await?.len(), 12);
        manage(
            &c,
            &profile,
            "rename-chat",
            &json!({"conversation":id,"title":"Snow"}),
        )
        .await?;
        assert_eq!(list(&c, i64::MAX, "snow").await?[0].title, "Snow");
        manage(&c, &profile, "delete-chat", &json!({"conversation":id})).await?;
        assert!(context(&c, &id).await?.is_empty());
        assert_eq!(list(&c, i64::MAX, "").await?.len(), 1);
        profile.history = false;
        assert!(
            manage(&c, &profile, "list-chats", &json!({}))
                .await
                .is_err()
        );
        assert_eq!(list(&c, i64::MAX, "").await?.len(), 1);
        profile.history = true;
        profile.embedding_provider = "Gemini".into();
        init(&c, &profile).await?;
        assert_eq!(list(&c, i64::MAX, "").await?.len(), 1);
        profile.chat = "Different".into();
        init(&c, &profile).await?;
        assert!(list(&c, i64::MAX, "").await?.is_empty());
        Ok(())
    }
}

#[tokio::test]
#[ignore = "local history performance fixture"]
async fn search_benchmark() -> Result<()> {
    let db = turso::Builder::new_local(":memory:").build().await?;
    let c = db.connect()?;
    crate::index::init(&c).await?;
    init(&c, &Profile::default()).await?;
    let mut batch = Vec::new();
    for i in 0..500i64 {
        batch.push(Stmt::new(
            "INSERT INTO chats VALUES(?,?,?,?)",
            (i.to_string(), format!("Discussion {i}"), i, i * 10 + 10),
        )?);
        for n in 0..10 {
            batch.push(Stmt::new(
                "INSERT INTO chat_messages(chat,question,answer,created) VALUES(?,?,?,?)",
                (
                    i.to_string(),
                    format!("Sample question {n}"),
                    if i == 0 && n == 1 {
                        "rare search hit".to_string()
                    } else {
                        "An ordinary reply. ".repeat(20)
                    },
                    i,
                ),
            )?);
        }
    }
    c.transactional_batch(batch, Immediate).await?;
    for q in ["", "absent", "rare search hit", "ordinary"] {
        let start = std::time::Instant::now();
        let results = list(&c, i64::MAX, q).await?;
        println!(
            "10,000 messages, {q:?} in {:?}, {} chats",
            start.elapsed(),
            results.len()
        );
        if q == "rare search hit" {
            assert_eq!(results.len(), 1);
        }
    }
    Ok(())
}
