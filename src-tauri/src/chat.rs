//! Хранение чатов: один JSON-файл на чат с атомарной записью.
//! Всё содержимое чатов лежит в каталоге данных приложения и никуда не отправляется.

use std::{collections::HashMap, fs, path::PathBuf, sync::RwLock};

use serde::{Deserialize, Serialize};

use crate::util::{new_id, now_ms};

pub const DEFAULT_TITLE: &str = "Новый чат";
pub const MAX_TITLE_CHARS: usize = 80;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TokenUsage {
    pub input_tokens: u32,
    pub output_tokens: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageStatus {
    Pending,
    #[default]
    Done,
    Error,
    Cancelled,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageSource {
    #[default]
    Text,
    Voice,
}

/// Один шаг агента, который виден в сообщении: что вызвали и чем кончилось.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ToolTrace {
    pub id: String,
    pub name: String,
    pub title: String,
    /// `running`, `ok`, `error` или `blocked`.
    pub status: String,
    pub summary: String,
    /// Созданный файл, который можно открыть или показать в проводнике.
    pub path: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Message {
    pub id: String,
    /// `user` или `assistant`.
    pub role: String,
    pub content: String,
    /// Рассуждения модели, если провайдер их отдаёт.
    pub reasoning: String,
    pub status: MessageStatus,
    pub error: Option<String>,
    pub usage: Option<TokenUsage>,
    pub source: MessageSource,
    /// Ответ уже озвучен (или озвучивается).
    pub spoken: bool,
    /// Инструменты, которые вызвал агент во время ответа.
    pub tools: Vec<ToolTrace>,
    pub created_at: i64,
}

impl Message {
    pub fn new(role: &str, content: impl Into<String>, status: MessageStatus) -> Self {
        Message {
            id: new_id(),
            role: role.to_string(),
            content: content.into(),
            status,
            created_at: now_ms(),
            ..Message::default()
        }
    }

    pub fn from_voice(role: &str, content: impl Into<String>, status: MessageStatus) -> Self {
        Message {
            source: MessageSource::Voice,
            ..Message::new(role, content, status)
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Chat {
    pub id: String,
    pub title: String,
    pub created_at: i64,
    pub updated_at: i64,
    /// Подпись модели и провайдера, с которых начат чат.
    pub model: String,
    pub messages: Vec<Message>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatSummary {
    pub id: String,
    pub title: String,
    pub updated_at: i64,
    pub message_count: usize,
    pub preview: String,
}

/// Усекает строку до `max` символов (по границам символов Юникода).
pub fn truncate(text: &str, max: usize) -> String {
    let mut out: String = text.chars().take(max + 1).collect();
    if out.chars().count() > max {
        out = out.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
    }
    out.trim().to_string()
}

impl Chat {
    pub fn preview(&self) -> String {
        self.messages
            .iter()
            .rev()
            .find(|message| !message.content.trim().is_empty())
            .map(|message| truncate(&message.content.lines().next().unwrap_or_default(), 80))
            .unwrap_or_default()
    }

    /// Первая строка первого сообщения пользователя — заголовок до автогенерации.
    pub fn derive_title(&self) -> Option<String> {
        self.messages
            .iter()
            .find(|message| message.role == "user" && !message.content.trim().is_empty())
            .map(|message| truncate(&message.content, MAX_TITLE_CHARS))
    }
}

pub struct ChatStore {
    dir: PathBuf,
    chats: RwLock<HashMap<String, Chat>>,
}

fn io_error(action: &str, error: std::io::Error) -> String {
    format!("{action}: {error}")
}

impl ChatStore {
    pub fn new(dir: PathBuf) -> Result<Self, String> {
        fs::create_dir_all(&dir)
            .map_err(|error| io_error("Не удалось создать каталог чатов", error))?;
        let mut chats = HashMap::new();
        let mut broken = Vec::new();
        for entry in fs::read_dir(&dir)
            .map_err(|error| io_error("Не удалось прочитать каталог чатов", error))?
        {
            let Ok(entry) = entry else { continue };
            let path = entry.path();
            if path.extension().is_none_or(|extension| extension != "json") {
                continue;
            }
            match fs::read(&path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Chat>(&bytes).ok())
            {
                Some(chat)
                    if chat.id
                        == path
                            .file_stem()
                            .and_then(|stem| stem.to_str())
                            .unwrap_or_default() =>
                {
                    chats.insert(chat.id.clone(), chat);
                }
                _ => broken.push(path),
            }
        }
        // Повреждённый файл не теряем: откладываем в сторону, чтобы он не мешал загрузке.
        for path in broken {
            if let Some(name) = path.file_name().and_then(|name| name.to_str()) {
                let _ = fs::rename(&path, path.with_file_name(format!("{name}.broken")));
            }
        }
        Ok(ChatStore {
            dir,
            chats: RwLock::new(chats),
        })
    }

    fn path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    fn persist(&self, chat: &Chat) -> Result<(), String> {
        let temp = self.path(&chat.id).with_extension("json.tmp");
        let mut json = serde_json::to_vec_pretty(chat).map_err(|error| error.to_string())?;
        json.push(b'\n');
        fs::write(&temp, json).map_err(|error| io_error("Не удалось записать чат", error))?;
        fs::rename(&temp, self.path(&chat.id))
            .map_err(|error| io_error("Не удалось сохранить чат", error))
    }

    pub fn list(&self) -> Vec<ChatSummary> {
        let mut summaries: Vec<ChatSummary> = self
            .chats
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .map(|chat| ChatSummary {
                id: chat.id.clone(),
                title: chat.title.clone(),
                updated_at: chat.updated_at,
                message_count: chat.messages.len(),
                preview: chat.preview(),
            })
            .collect();
        summaries.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        summaries
    }

    pub fn get(&self, id: &str) -> Option<Chat> {
        self.chats
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(id)
            .cloned()
    }

    pub fn create(&self, model: &str) -> Chat {
        let now = now_ms();
        let chat = Chat {
            id: new_id(),
            title: DEFAULT_TITLE.to_string(),
            created_at: now,
            updated_at: now,
            model: model.to_string(),
            messages: Vec::new(),
        };
        self.chats
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(chat.id.clone(), chat.clone());
        if let Err(error) = self.persist(&chat) {
            log::warn!("не удалось сохранить новый чат: {error}");
        }
        chat
    }

    /// Изменяет чат и сохраняет его на диск.
    pub fn update<T>(&self, id: &str, change: impl FnOnce(&mut Chat) -> T) -> Result<T, String> {
        let mut chats = self
            .chats
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let chat = chats
            .get_mut(id)
            .ok_or_else(|| "Чат не найден.".to_string())?;
        let value = change(chat);
        chat.updated_at = now_ms();
        self.persist(chat)?;
        Ok(value)
    }

    pub fn insert_message(&self, chat_id: &str, message: Message) -> Result<Message, String> {
        let copy = message.clone();
        self.update(chat_id, |chat| chat.messages.push(message))?;
        Ok(copy)
    }

    pub fn update_message(
        &self,
        chat_id: &str,
        message_id: &str,
        change: impl FnOnce(&mut Message),
    ) -> Result<(), String> {
        self.update(chat_id, |chat| {
            if let Some(message) = chat
                .messages
                .iter_mut()
                .find(|message| message.id == message_id)
            {
                change(message);
            }
        })
    }

    /// Меняет название, не сдвигая время последней активности: от него
    /// считается пауза перед новым чатом, и переименование не должно её сбрасывать.
    pub fn rename(&self, id: &str, title: &str) -> Result<ChatSummary, String> {
        let title = truncate(title.trim(), MAX_TITLE_CHARS);
        let title = if title.is_empty() {
            DEFAULT_TITLE.to_string()
        } else {
            title
        };
        let mut chats = self
            .chats
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let chat = chats
            .get_mut(id)
            .ok_or_else(|| "Чат не найден.".to_string())?;
        chat.title = title;
        self.persist(chat)?;
        Ok(ChatSummary {
            id: chat.id.clone(),
            title: chat.title.clone(),
            updated_at: chat.updated_at,
            message_count: chat.messages.len(),
            preview: chat.preview(),
        })
    }

    pub fn delete(&self, id: &str) -> Result<(), String> {
        let removed = self
            .chats
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(id)
            .is_some();
        if !removed {
            return Err("Чат не найден.".to_string());
        }
        match fs::remove_file(self.path(id)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(io_error("Не удалось удалить чат", error)),
        }
    }

    /// Удаляет `count` последних сообщений (перед повторной генерацией или правкой).
    pub fn truncate_messages(&self, id: &str, keep: usize) -> Result<Chat, String> {
        self.update(id, |chat| chat.messages.truncate(keep))?;
        self.get(id).ok_or_else(|| "Чат не найден.".to_string())
    }

    /// Ответы, оборванные закрытием приложения, помечает как остановленные,
    /// а пустые заготовки убирает.
    pub fn settle_pending(&self) -> Result<(), String> {
        let mut chats = self
            .chats
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for chat in chats.values_mut() {
            let mut changed = false;
            chat.messages.retain(|message| {
                let abandoned = message.status == MessageStatus::Pending
                    && message.role == "assistant"
                    && message.content.trim().is_empty();
                changed |= abandoned;
                !abandoned
            });
            for message in chat
                .messages
                .iter_mut()
                .filter(|message| message.status == MessageStatus::Pending)
            {
                message.status = MessageStatus::Cancelled;
                changed = true;
            }
            if changed {
                self.persist(chat)?;
            }
        }
        Ok(())
    }

    pub fn clear_all(&self) -> Result<(), String> {
        let ids: Vec<String> = self
            .chats
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .drain()
            .map(|(id, _)| id)
            .collect();
        for id in ids {
            let _ = fs::remove_file(self.path(&id));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, ChatStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = ChatStore::new(dir.path().to_path_buf()).unwrap();
        (dir, store)
    }

    #[test]
    fn creates_lists_and_reloads_chats() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let store = ChatStore::new(path.clone()).unwrap();
        let chat = store.create("model");
        store
            .insert_message(
                &chat.id,
                Message::new("user", "Привет, как дела?", MessageStatus::Done),
            )
            .unwrap();
        assert_eq!(store.list().len(), 1);
        assert_eq!(store.list()[0].preview, "Привет, как дела?");
        let reloaded = ChatStore::new(path).unwrap();
        let chat = reloaded.get(&chat.id).unwrap();
        assert_eq!(chat.messages.len(), 1);
        assert_eq!(chat.messages[0].role, "user");
    }

    #[test]
    fn rename_trims_and_falls_back_to_default() {
        let (_dir, store) = store();
        let chat = store.create("m");
        let summary = store.rename(&chat.id, "  Планы на неделю  ").unwrap();
        assert_eq!(summary.title, "Планы на неделю");
        assert_eq!(store.rename(&chat.id, "   ").unwrap().title, DEFAULT_TITLE);
    }

    #[test]
    fn truncates_by_characters_not_bytes() {
        let long = "п".repeat(100);
        let title = truncate(&long, MAX_TITLE_CHARS);
        assert_eq!(title.chars().count(), MAX_TITLE_CHARS);
        assert!(title.ends_with('…'));
        assert_eq!(truncate("коротко", 10), "коротко");
    }

    #[test]
    fn broken_file_is_set_aside() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("bad.json"), b"{ not json").unwrap();
        let store = ChatStore::new(dir.path().to_path_buf()).unwrap();
        assert!(store.list().is_empty());
        assert!(dir.path().join("bad.json.broken").exists());
    }

    #[test]
    fn delete_and_truncate() {
        let (_dir, store) = store();
        let chat = store.create("m");
        store
            .insert_message(&chat.id, Message::new("user", "1", MessageStatus::Done))
            .unwrap();
        store
            .insert_message(
                &chat.id,
                Message::new("assistant", "2", MessageStatus::Done),
            )
            .unwrap();
        let chat = store.truncate_messages(&chat.id, 1).unwrap();
        assert_eq!(chat.messages.len(), 1);
        store.delete(&chat.id).unwrap();
        assert!(store.list().is_empty());
        assert!(store.delete(&chat.id).is_err());
    }
}
