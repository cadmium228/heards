//! Секреты (API-ключи). В файле настроек их нет: ключ либо лежит
//! в диспетчере учётных данных Windows, либо живёт до закрытия приложения.

use std::{collections::HashMap, sync::Mutex};

use crate::util::unlock;

const SERVICE: &str = "golos";

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SecretKind {
    Llm(String),
    FishAudio,
}

impl SecretKind {
    fn account(&self) -> String {
        match self {
            SecretKind::Llm(provider) => format!("llm:{provider}"),
            SecretKind::FishAudio => "fish-audio".to_string(),
        }
    }
}

/// Ключ, импортированный из Fish.audio Wrapper.
pub const WRAPPER_SERVICE: &str = "fish-audio-wrapper";
pub const WRAPPER_ACCOUNT: &str = "api-key";

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretStatus {
    pub present: bool,
    /// Ключ сохранён в системном хранилище и переживёт перезапуск.
    pub persisted: bool,
}

#[derive(Default)]
pub struct SecretStore {
    session: Mutex<HashMap<String, String>>,
}

fn normalize(value: &str) -> String {
    value.trim().to_string()
}

impl SecretStore {
    pub fn status(&self, kind: &SecretKind) -> SecretStatus {
        let persisted = keyring::Entry::new(SERVICE, &kind.account())
            .and_then(|entry| entry.get_password())
            .is_ok_and(|secret| !secret.is_empty());
        let present = persisted
            || unlock(&self.session)
                .get(&kind.account())
                .is_some_and(|secret| !secret.is_empty());
        SecretStatus { present, persisted }
    }

    /// Возвращает ключ из памяти или из системного хранилища.
    pub fn get(&self, kind: &SecretKind) -> Option<String> {
        if let Some(secret) = unlock(&self.session).get(&kind.account()) {
            return Some(secret.clone());
        }
        let secret = keyring::Entry::new(SERVICE, &kind.account())
            .and_then(|entry| entry.get_password())
            .ok()?;
        (!secret.is_empty()).then_some(secret)
    }

    /// Сохраняет ключ: в системное хранилище (`remember`) или только в память.
    pub fn set(&self, kind: &SecretKind, value: &str, remember: bool) -> Result<(), String> {
        let value = normalize(value);
        let mut session = unlock(&self.session);
        session.insert(kind.account(), value.clone());
        if remember {
            let entry = keyring::Entry::new(SERVICE, &kind.account()).map_err(|e| e.to_string())?;
            entry
                .set_password(&value)
                .map_err(|e| format!("Не удалось сохранить ключ в системном хранилище: {e}"))?;
        }
        Ok(())
    }

    pub fn delete(&self, kind: &SecretKind) -> Result<(), String> {
        unlock(&self.session).remove(&kind.account());
        match keyring::Entry::new(SERVICE, &kind.account()) {
            Ok(entry) => match entry.delete_credential() {
                Err(error) if !matches!(error, keyring::Error::NoEntry) => {
                    return Err(format!("Не удалось удалить ключ: {error}"));
                }
                _ => {}
            },
            Err(error) => return Err(error.to_string()),
        }
        Ok(())
    }

    /// Удаляет все ключи провайдеров, которых больше нет в настройках.
    pub fn forget_missing_llm(&self, live_provider_ids: &[String]) {
        let live: Vec<String> = live_provider_ids.to_vec();
        unlock(&self.session).retain(|account, _| {
            *account == SecretKind::FishAudio.account()
                || account
                    .strip_prefix("llm:")
                    .is_some_and(|id| live.contains(&id.to_string()))
        });
    }

    /// Ключ Fish Audio из Fish.audio Wrapper — только по явному запросу пользователя.
    pub fn import_fish_key_from_wrapper(&self, remember: bool) -> Result<(), String> {
        let secret = keyring::Entry::new(WRAPPER_SERVICE, WRAPPER_ACCOUNT)
            .and_then(|entry| entry.get_password())
            .map_err(|_| {
                "В Fish.audio Wrapper нет сохранённого ключа. Вставьте его вручную.".to_string()
            })?;
        if secret.is_empty() {
            return Err(
                "В Fish.audio Wrapper нет сохранённого ключа. Вставьте его вручную.".to_string(),
            );
        }
        self.set(&SecretKind::FishAudio, &secret, remember)
    }
}
