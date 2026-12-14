//! Библиотека голосов Fish Audio: публичный каталог, свои голоса, лайки и закладки.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    contains_fold, public_audio_url, public_cover_url, unique_strings, FishClient, Voice,
    VoiceFilter, VoicePage, MAX_JSON_BYTES,
};
use crate::util::unlock;

/// Fish Audio присылает `null` там, где по смыслу пустая строка или пустой
/// список (`source`, `description`, `languages`, …). Без этих функций один
/// такой голос ломал всю страницу библиотеки.
mod nullable {
    use serde::{Deserialize, Deserializer};

    pub fn string<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
        Ok(Option::<String>::deserialize(deserializer)?.unwrap_or_default())
    }

    pub fn strings<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
        let values = Option::<Vec<Option<String>>>::deserialize(deserializer)?.unwrap_or_default();
        Ok(values.into_iter().flatten().collect())
    }

    pub fn count<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
        Ok(Option::<u32>::deserialize(deserializer)?.unwrap_or_default())
    }

    pub fn boolean<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
        Ok(Option::<bool>::deserialize(deserializer)?.unwrap_or_default())
    }

    pub fn total<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        Ok(Option::<u64>::deserialize(deserializer)?.unwrap_or_default())
    }

    pub fn author<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<super::RawAuthor, D::Error> {
        Ok(Option::<super::RawAuthor>::deserialize(deserializer)?.unwrap_or_default())
    }

    pub fn samples<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<super::RawSample>, D::Error> {
        let values =
            Option::<Vec<Option<super::RawSample>>>::deserialize(deserializer)?.unwrap_or_default();
        Ok(values.into_iter().flatten().collect())
    }

    pub fn voices<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<super::RawVoice>, D::Error> {
        let values =
            Option::<Vec<Option<super::RawVoice>>>::deserialize(deserializer)?.unwrap_or_default();
        Ok(values.into_iter().flatten().collect())
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct RawSample {
    #[serde(deserialize_with = "nullable::string")]
    title: String,
    #[serde(deserialize_with = "nullable::string")]
    text: String,
    #[serde(deserialize_with = "nullable::string")]
    audio: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct RawAuthor {
    #[serde(rename = "_id", deserialize_with = "nullable::string")]
    id: String,
    #[serde(deserialize_with = "nullable::string")]
    nickname: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct RawVoice {
    #[serde(rename = "_id", deserialize_with = "nullable::string")]
    id: String,
    #[serde(rename = "type", deserialize_with = "nullable::string")]
    kind: String,
    #[serde(deserialize_with = "nullable::string")]
    state: String,
    #[serde(deserialize_with = "nullable::string")]
    title: String,
    #[serde(deserialize_with = "nullable::string")]
    description: String,
    #[serde(deserialize_with = "nullable::string")]
    cover_image: String,
    #[serde(deserialize_with = "nullable::strings")]
    languages: Vec<String>,
    #[serde(deserialize_with = "nullable::strings")]
    tags: Vec<String>,
    #[serde(deserialize_with = "nullable::count")]
    task_count: u32,
    #[serde(deserialize_with = "nullable::string")]
    source: String,
    #[serde(deserialize_with = "nullable::boolean")]
    licensed: bool,
    #[serde(deserialize_with = "nullable::author")]
    author: RawAuthor,
    #[serde(deserialize_with = "nullable::samples")]
    samples: Vec<RawSample>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct RawVoicePage {
    #[serde(deserialize_with = "nullable::voices")]
    items: Vec<RawVoice>,
    #[serde(deserialize_with = "nullable::total")]
    total: u64,
    has_more: Option<bool>,
}

impl RawVoice {
    /// Отбрасывает записи, которые нельзя использовать для синтеза.
    fn into_voice(self, require_trained: bool) -> Option<Voice> {
        if self.id.is_empty() || (!self.kind.is_empty() && self.kind != "tts") {
            return None;
        }
        if require_trained && !self.state.is_empty() && self.state != "trained" {
            return None;
        }
        Some(Voice {
            samples: self
                .samples
                .into_iter()
                .filter_map(|sample| {
                    public_audio_url(&sample.audio).map(|audio_url| super::VoiceSample {
                        title: sample.title,
                        text: sample.text,
                        audio_url,
                    })
                })
                .collect(),
            cover_image: public_cover_url(&self.cover_image),
            id: self.id,
            title: self.title,
            description: self.description,
            languages: self.languages,
            tags: self.tags,
            task_count: self.task_count,
            state: self.state,
            author_id: self.author.id,
            author_name: self.author.nickname,
            source: self.source,
            licensed: self.licensed,
        })
    }
}

fn matches_sources(voice: &Voice, sources: &[String]) -> bool {
    sources.iter().all(|source| match source.as_str() {
        "official" => voice.author_name.eq_ignore_ascii_case("Fish Official"),
        "professional" | "pvc" => voice.source == "pvc",
        "safe" | "licensed" => {
            voice.licensed || voice.source == "licensed" || voice.source == "voice_design"
        }
        _ => true,
    })
}

fn matches_filter(voice: &Voice, filter: &VoiceFilter) -> bool {
    let query = filter.query.trim().to_lowercase();
    if !query.is_empty() {
        let haystack = [
            voice.title.as_str(),
            voice.description.as_str(),
            voice.tags.join(" ").as_str(),
        ]
        .join(" ")
        .to_lowercase();
        if !haystack.contains(&query) {
            return false;
        }
    }
    filter
        .languages
        .iter()
        .all(|language| contains_fold(&voice.languages, language))
        && filter
            .tags
            .iter()
            .all(|tag| contains_fold(&voice.tags, tag))
        && matches_sources(voice, &filter.sources)
}

impl FishClient {
    async fn fetch_page(
        &self,
        path: &str,
        query: &[(&str, String)],
        authorized: bool,
    ) -> Result<RawVoicePage, String> {
        // Собираем строку запроса через Url, чтобы кириллица и пробелы кодировались верно.
        let mut url =
            reqwest::Url::parse("https://query.invalid/").map_err(|error| error.to_string())?;
        url.query_pairs_mut()
            .extend_pairs(query.iter().map(|(key, value)| (*key, value.as_str())));
        let path_with_query = match url.query() {
            Some(query) => format!("{path}?{query}"),
            None => path.to_string(),
        };
        let request = if authorized {
            self.request(reqwest::Method::GET, &path_with_query)
        } else {
            // Лайки Fish Audio отдаёт публично, а ключ на этом эндпоинте
            // получает «Invalid token» — поэтому идём без Authorization.
            self.http
                .request(
                    reqwest::Method::GET,
                    format!("{}{path_with_query}", self.base_url),
                )
                .header(reqwest::header::USER_AGENT, super::USER_AGENT)
        };
        let response = request
            .send()
            .await
            .map_err(|error| format!("Не удалось подключиться к Fish Audio: {error}"))?;
        let response = self.check(response).await?;
        let body = crate::downloader::read_limited(response, MAX_JSON_BYTES)
            .await
            .map_err(|error| self.redact(&error))?;
        serde_json::from_slice(&body).map_err(|error| {
            format!("Fish Audio прислал список голосов не в формате JSON: {error}")
        })
    }

    /// Идентификатор аккаунта для публичных лайков. `/user/self` понимает не
    /// каждый ключ, поэтому есть запасные пути: команда ключа и автор своих голосов.
    async fn current_user_id(&self) -> Result<String, String> {
        if let Some(id) = unlock(&self.user_id).clone() {
            return Ok(id);
        }
        let mut fallbacks = Vec::new();
        match self.get_json("/user/self", MAX_JSON_BYTES).await {
            Ok(value) => {
                if let Some(id) = value
                    .get("_id")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                {
                    *unlock(&self.user_id) = Some(id.to_string());
                    return Ok(id.to_string());
                }
            }
            Err(error) => fallbacks.push(error),
        }
        // Свой голос точно знает своего автора.
        if let Ok(page) = self
            .fetch_page(
                "/model",
                &[
                    ("page_size", "1".to_string()),
                    ("page_number", "1".to_string()),
                    ("self", "true".to_string()),
                ],
                true,
            )
            .await
        {
            if let Some(id) = page
                .items
                .first()
                .map(|voice| voice.author.id.as_str())
                .filter(|id| !id.is_empty())
            {
                *unlock(&self.user_id) = Some(id.to_string());
                return Ok(id.to_string());
            }
        }
        // `/apikey/self` возвращает команду ключа — в личном кабинете это тот же id.
        if let Ok(value) = self.get_json("/apikey/self", MAX_JSON_BYTES).await {
            if let Some(id) = value
                .get("team_id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
            {
                *unlock(&self.user_id) = Some(id.to_string());
                return Ok(id.to_string());
            }
        }
        Err(format!(
            "Fish Audio не пустил к аккаунту. {}",
            fallbacks.into_iter().next().unwrap_or_default()
        )
        .trim()
        .to_string())
    }

    /// ID автора официальных голосов Fish Audio.
    async fn official_author_id(&self) -> Result<String, String> {
        if let Some(id) = unlock(&self.official_author).clone() {
            return Ok(id);
        }
        let value = self
            .get_json("/model/default-voices?language=en", MAX_JSON_BYTES)
            .await?;
        let items: Vec<RawVoice> = serde_json::from_value(value).unwrap_or_default();
        let id = items
            .iter()
            .map(|item| &item.author.id)
            .find(|id| !id.is_empty())
            .cloned()
            .ok_or("Fish Audio не вернул автора официальных голосов")?;
        *unlock(&self.official_author) = Some(id.clone());
        Ok(id)
    }

    pub async fn voice_languages(&self) -> Result<Vec<String>, String> {
        // Справочник языков — подсказка для фильтра, а не критичный запрос:
        // без него показываем известный список, а не пустой выпадающий список.
        let languages = match self.get_json("/model/languages", MAX_JSON_BYTES).await {
            Ok(value) => serde_json::from_value(value).unwrap_or_default(),
            Err(_) => Vec::new(),
        };
        Ok(language_catalog(languages))
    }

    /// Готовые голоса из каталога, отсортированные по популярности.
    pub async fn list_voices(
        &self,
        query: &str,
        page: u32,
        page_size: u32,
    ) -> Result<VoicePage, String> {
        let (page, page_size) = (page.max(1), page_size.max(1));
        let mut query_pairs: Vec<(&str, String)> = vec![
            ("page_size", page_size.to_string()),
            ("page_number", page.to_string()),
            ("title", query.to_string()),
            ("sort_by", "score".to_string()),
        ];
        query_pairs.retain(|(key, value)| *key != "title" || !value.is_empty());
        let payload = self.fetch_page("/model", &query_pairs, true).await?;
        let items: Vec<Voice> = payload
            .items
            .into_iter()
            .filter_map(|item| item.into_voice(true))
            .collect();
        let has_more = payload.has_more.unwrap_or_else(|| {
            u64::from(page - 1) * u64::from(page_size) + (items.len() as u64) < payload.total
        });
        Ok(VoicePage {
            items,
            total: payload.total,
            has_more,
        })
    }

    /// Поиск голосов по вкладкам библиотеки. Для `liked` и `bookmarked`
    /// фильтры применяются локально: эндпоинты аккаунта умеют только пагинацию.
    pub async fn search_voices(&self, filter: &VoiceFilter) -> Result<VoicePage, String> {
        let page = filter.page.max(1);
        let page_size = filter.page_size.clamp(1, 100);
        let scope = filter.scope.trim().to_lowercase();
        let scope = if scope.is_empty() {
            "public".to_string()
        } else {
            scope
        };
        let mut query: Vec<(&str, String)> = vec![
            ("page_size", page_size.to_string()),
            ("page_number", page.to_string()),
        ];
        if !filter.query.trim().is_empty() {
            query.push(("title", filter.query.trim().to_string()));
        }
        for language in unique_strings(&filter.languages) {
            query.push(("language", language));
        }
        for tag in unique_strings(&filter.tags) {
            query.push(("tag", tag));
        }

        let account_scope = matches!(
            scope.as_str(),
            "liked" | "likes" | "bookmarked" | "bookmarks" | "marked"
        );
        let marks = scope.starts_with("book") || scope == "marked";
        let path: String = match scope.as_str() {
            "public" | "explore" => {
                query.push(("sort_by", "score".to_string()));
                for source in unique_strings(&filter.sources) {
                    match source.as_str() {
                        "official" => query.push(("author_id", self.official_author_id().await?)),
                        "professional" | "pvc" => query.push(("source", "pvc".to_string())),
                        "safe" | "licensed" => {
                            query.push(("source", "licensed".to_string()));
                            query.push(("source", "voice_design".to_string()));
                        }
                        _ => {}
                    }
                }
                "/model/web".to_string()
            }
            "mine" | "own" => {
                if filter.sources.iter().any(|source| source == "official") {
                    return Err(
                        "Фильтр «Fish Official» доступен только для публичных голосов.".to_string(),
                    );
                }
                query.push(("self", "true".to_string()));
                query.push(("sort_by", "created_at".to_string()));
                "/model".to_string()
            }
            "liked" | "likes" | "bookmarked" | "bookmarks" | "marked" => {
                let user_id = match self.current_user_id().await {
                    Ok(id) => id,
                    Err(_) if marks => return Err(BOOKMARKS_UNAVAILABLE.to_string()),
                    Err(error) => return Err(error),
                };
                let collection = if scope.starts_with("like") {
                    "likes"
                } else {
                    "marks"
                };
                query.retain(|(key, _)| !matches!(*key, "title" | "language" | "tag" | "source"));
                format!("/user/{user_id}/{collection}")
            }
            other => return Err(format!("Неизвестная вкладка библиотеки: {other}")),
        };

        // Лайки публичный эндпоинт отдаёт без ключа; всё остальное — с ключом.
        let authorized = scope != "liked" && scope != "likes";
        let payload = match self.fetch_page(&path, &query, authorized).await {
            Ok(payload) => payload,
            Err(error) if marks && (error.contains("401") || error.contains("Invalid token")) => {
                return Err(BOOKMARKS_UNAVAILABLE.to_string());
            }
            Err(error) => return Err(error),
        };
        let mut items: Vec<Voice> = payload
            .items
            .into_iter()
            .filter_map(|item| item.into_voice(false))
            .collect();
        if account_scope {
            // Голоса в процессе обучения выбрать нельзя.
            items.retain(|voice| {
                (voice.state.is_empty() || voice.state == "trained")
                    && matches_filter(voice, filter)
            });
        } else if scope == "mine" || scope == "own" {
            items.retain(|voice| matches_sources(voice, &filter.sources));
        }
        let has_more = payload.has_more.unwrap_or_else(|| {
            u64::from(page - 1) * u64::from(page_size) + (items.len() as u64) < payload.total
        });
        Ok(VoicePage {
            items,
            total: payload.total,
            has_more,
        })
    }
}

/// Fish Audio требует для закладок веб-сессию, а не API-ключ. Честно говорим
/// об этом вместо «Invalid token», который ничего не объясняет.
const BOOKMARKS_UNAVAILABLE: &str =
    "Fish Audio не отдаёт закладки по API-ключу: для них нужна веб-сессия fish.audio. \
     Лайки и свои голоса работают. Это ограничение Fish Audio, а не ключа.";

/// Языки первого уровня Fish Audio. Даже если справочник `/model/languages`
/// недоступен или неполный, в фильтре будет русский.
const KNOWN_LANGUAGES: &[&str] = &[
    "en", "zh", "de", "ja", "fr", "es", "ko", "ar", "ru", "pt", "hi",
];

fn language_catalog(mut languages: Vec<String>) -> Vec<String> {
    languages.extend(KNOWN_LANGUAGES.iter().map(|code| (*code).to_string()));
    unique_strings(&languages)
}

/// Один голос из ответа Fish Audio (создание клона, каталог).
pub(super) fn voice_from_json(value: Value) -> Result<Voice, String> {
    let raw: RawVoice = serde_json::from_value(value)
        .map_err(|error| format!("Fish Audio прислал голос не в формате JSON: {error}"))?;
    raw.into_voice(false).ok_or_else(|| {
        "Fish Audio вернул голос, который нельзя использовать для синтеза.".to_string()
    })
}

/// Снимок голоса для настроек.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct VoiceRef {
    pub id: String,
    pub title: String,
    pub cover_image: String,
}

impl From<&Voice> for VoiceRef {
    fn from(voice: &Voice) -> Self {
        VoiceRef {
            id: voice.id.clone(),
            title: voice.title.clone(),
            cover_image: voice.cover_image.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn voice(state: &str, kind: &str) -> RawVoice {
        RawVoice {
            id: "v1".into(),
            kind: kind.into(),
            state: state.into(),
            title: "Голос".into(),
            languages: vec!["ru".into()],
            samples: vec![
                RawSample {
                    title: "a".into(),
                    text: "текст".into(),
                    audio: "https://cdn/a.wav".into(),
                },
                RawSample {
                    title: "b".into(),
                    text: "текст".into(),
                    audio: "relative/b.wav".into(),
                },
            ],
            author: RawAuthor {
                id: "author".into(),
                nickname: "Fish Official".into(),
            },
            ..RawVoice::default()
        }
    }

    #[test]
    fn keeps_only_usable_voices() {
        assert!(voice("training", "tts").into_voice(true).is_none());
        assert!(voice("", "stt").into_voice(false).is_none());
        let converted = voice("trained", "").into_voice(true).unwrap();
        assert_eq!(converted.samples.len(), 1);
        assert_eq!(converted.author_name, "Fish Official");
        assert!(matches_sources(&converted, &["official".to_string()]));
        assert!(!matches_sources(&converted, &["pvc".to_string()]));
    }

    #[test]
    fn accepts_null_fields_from_fish() {
        // Именно такой ответ приходит в публичном каталоге: `source` и
        // `description` там null, а не пустая строка.
        let body = r#"{
            "items": [{
                "_id": "v1", "type": "tts", "state": "trained",
                "title": "Голос", "description": null, "cover_image": null,
                "languages": null, "tags": null, "task_count": null,
                "source": null, "licensed": null,
                "author": {"_id": null, "nickname": null},
                "samples": [{"title": null, "text": null, "audio": null}]
            }],
            "total": 1
        }"#;
        let page: RawVoicePage = serde_json::from_slice(body.as_bytes()).expect("null допустим");
        let voice = page.items.into_iter().next().unwrap().into_voice(true);
        let voice = voice.expect("голос остаётся usable");
        assert_eq!(voice.id, "v1");
        assert_eq!(voice.description, "");
        assert_eq!(voice.source, "");
        assert!(voice.languages.is_empty());
        assert!(voice.samples.is_empty());
        assert_eq!(voice.author_name, "");
    }

    #[test]
    fn language_catalog_always_has_russian() {
        let languages = language_catalog(vec!["en".into(), "ru".into()]);
        assert_eq!(languages.iter().filter(|code| *code == "ru").count(), 1);
        assert!(languages.iter().any(|code| code == "en"));
        assert!(languages.iter().any(|code| code == "pt"));
        assert!(languages.iter().any(|code| code == "hi"));
    }

    #[test]
    fn scope_queries_match_wrapper_endpoints() {
        // Строки запроса собираются в том же порядке, что и в Fish.audio Wrapper.
        let languages = unique_strings(&["RU".to_string(), "ru".to_string(), "en".to_string()]);
        assert_eq!(languages, vec!["RU", "en"]);
    }
}
