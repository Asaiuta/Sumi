//! Shared normalization and identity helpers for provider catalog parsers.

use super::super::{
    types::MAX_NORMALIZED_PAGE_SIZE, CatalogEntry, CatalogError, CatalogId, CollectionId,
    CollectionKind, CollectionReference, Provider,
};
use serde_json::Value;
use std::collections::HashSet;

pub(super) fn ensure_raw_page_budget(count: usize) -> Result<(), CatalogError> {
    if count > MAX_NORMALIZED_PAGE_SIZE {
        Err(CatalogError::PageTooLarge)
    } else {
        Ok(())
    }
}
pub(super) fn charge_candidate(count: &mut usize, limit: usize) -> Result<(), CatalogError> {
    *count += 1;
    if *count > limit {
        Err(CatalogError::PageTooLarge)
    } else {
        Ok(())
    }
}
pub(super) fn push_unique(
    entry: Option<CatalogEntry>,
    entries: &mut Vec<CatalogEntry>,
    seen: &mut HashSet<CatalogId>,
    rejected_count: &mut usize,
    limit: usize,
) -> Result<(), CatalogError> {
    let Some(entry) = entry else {
        *rejected_count += 1;
        return Ok(());
    };
    if !seen.insert(entry.id()) {
        *rejected_count += 1;
        return Ok(());
    }
    if entries.len() == limit {
        return Err(CatalogError::PageTooLarge);
    }
    entries.push(entry);
    Ok(())
}
pub(super) fn read_artist_references(
    provider: Provider,
    values: Option<&Value>,
    id_fields: &[&str],
    name_fields: &[&str],
) -> Vec<CollectionReference> {
    values
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|value| {
            let name = first_text(value, name_fields)?;
            let id = first_native_id(value, id_fields).and_then(|native_id| {
                CollectionId::new(provider, CollectionKind::Artist, native_id).ok()
            });
            Some(CollectionReference { id, name })
        })
        .collect()
}
pub(super) fn split_artist_text(value: Option<&Value>) -> Vec<CollectionReference> {
    value
        .and_then(read_text)
        .map_or_else(Vec::new, split_artist_names)
}
pub(super) fn split_artist_names(text: String) -> Vec<CollectionReference> {
    text.split(['、', ',', ';', '/', '，', '；'])
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|name| CollectionReference {
            id: None,
            // A display name alone is never promoted to a collection identity.
            name: name.to_string(),
        })
        .collect()
}
pub(super) fn related_reference(
    id: Option<CollectionId>,
    name: Option<String>,
) -> Option<CollectionReference> {
    match (id, name) {
        (Some(id), Some(name)) => Some(CollectionReference { id: Some(id), name }),
        (Some(id), None) => Some(CollectionReference {
            name: id.native_id().to_string(),
            id: Some(id),
        }),
        (None, Some(name)) => Some(CollectionReference { id: None, name }),
        (None, None) => None,
    }
}
pub(super) fn first_native_id(value: &Value, fields: &[&str]) -> Option<String> {
    fields
        .iter()
        .find_map(|field| value.get(*field).and_then(read_native_id))
}
pub(super) fn read_native_id(value: &Value) -> Option<String> {
    match value {
        Value::String(value) if !value.trim().is_empty() => Some(value.clone()),
        Value::Number(value) => value.as_u64().map(|value| value.to_string()),
        _ => None,
    }
}
pub(in crate::application::catalog) fn normalize_provider_text(value: &str) -> String {
    let characters = value.chars().collect::<Vec<_>>();
    let mut output = String::with_capacity(value.len());
    let mut index = 0;
    while index < characters.len() {
        if characters[index] == '<' {
            if let Some(relative_end) = characters[index + 1..]
                .iter()
                .position(|character| *character == '>')
            {
                output.push(' ');
                index += relative_end + 2;
                continue;
            }
        }
        if characters[index] == '&' {
            if let Some(relative_end) = characters[index + 1..]
                .iter()
                .take(17)
                .position(|character| *character == ';')
            {
                let entity = characters[index + 1..index + relative_end + 1]
                    .iter()
                    .collect::<String>();
                if let Some(decoded) = decode_html_entity(&entity) {
                    output.push(if decoded.is_control() { ' ' } else { decoded });
                    index += relative_end + 2;
                    continue;
                }
            }
        }
        output.push(characters[index]);
        index += 1;
    }
    output.split_whitespace().collect::<Vec<_>>().join(" ")
}
fn decode_html_entity(entity: &str) -> Option<char> {
    let code_point = match entity {
        "amp" => return Some('&'),
        "lt" => return Some('<'),
        "gt" => return Some('>'),
        "quot" => return Some('"'),
        "apos" => return Some('\''),
        "nbsp" => return Some(' '),
        _ => {
            if let Some(hex) = entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
            {
                u32::from_str_radix(hex, 16).ok()?
            } else {
                entity.strip_prefix('#')?.parse::<u32>().ok()?
            }
        }
    };
    char::from_u32(code_point)
}
pub(super) fn first_text(value: &Value, fields: &[&str]) -> Option<String> {
    fields
        .iter()
        .find_map(|field| value.get(*field).and_then(read_text))
}
pub(super) fn read_text(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}
pub(in crate::application::catalog) fn secure_url(url: String) -> String {
    url.strip_prefix("http://")
        .map(|rest| format!("https://{rest}"))
        .unwrap_or(url)
}
pub(super) fn first_number(value: &Value, fields: &[&str]) -> Option<f64> {
    fields
        .iter()
        .find_map(|field| value.get(*field).and_then(read_nonnegative_number))
}
pub(super) fn has_positive_size(value: &Value, fields: &[&str]) -> bool {
    first_number(value, fields).is_some_and(|size| size > 0.0)
}
pub(super) fn read_nonnegative_number(value: &Value) -> Option<f64> {
    let number = value.as_f64()?;
    (number.is_finite() && number >= 0.0).then_some(number)
}
pub(super) fn first_count(value: &Value, fields: &[&str]) -> Option<u64> {
    fields
        .iter()
        .find_map(|field| read_count(value.get(*field)))
}
pub(in crate::application::catalog) fn read_count(value: Option<&Value>) -> Option<u64> {
    let value = value?;
    value.as_u64().or_else(|| {
        value
            .as_str()
            .filter(|text| text.bytes().all(|byte| byte.is_ascii_digit()))
            .and_then(|text| text.parse().ok())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::catalog::{CatalogId, CatalogKind, CatalogPosition, CatalogQuery};
    use serde_json::json;

    #[test]
    fn collection_identity_keeps_provider_and_kind_in_the_key() {
        let qq_album = CollectionId::new(Provider::Qq, CollectionKind::Album, "same-id").unwrap();
        let qq_artist = CollectionId::new(Provider::Qq, CollectionKind::Artist, "same-id").unwrap();
        let kg_album =
            CollectionId::new(Provider::Kugou, CollectionKind::Album, "same-id").unwrap();
        assert_ne!(qq_album, qq_artist);
        assert_ne!(qq_album, kg_album);
        assert_eq!(
            CollectionId::new(Provider::Ncm, CollectionKind::Album, "0007")
                .unwrap()
                .native_id(),
            "7"
        );
        assert!(CollectionId::new(Provider::Qq, CollectionKind::Album, "x".repeat(257)).is_err());
    }

    #[test]
    fn read_count_accepts_only_unsigned_integers_and_ascii_digit_strings() {
        assert_eq!(read_count(Some(&json!(42))), Some(42));
        assert_eq!(read_count(Some(&json!("42"))), Some(42));
        assert_eq!(read_count(Some(&json!(""))), None);
        assert_eq!(read_count(Some(&json!(" 42"))), None);
        assert_eq!(read_count(Some(&json!("+42"))), None);
        assert_eq!(read_count(Some(&json!("-42"))), None);
        assert_eq!(read_count(Some(&json!("4.2"))), None);
        assert_eq!(
            read_count(Some(&json!(u64::MAX.to_string()))),
            Some(u64::MAX)
        );
        assert_eq!(read_count(Some(&json!("18446744073709551616"))), None);
    }

    #[test]
    fn query_kind_and_page_limit_are_stable_input_to_offline_parsers() {
        let query = CatalogQuery::new(
            Provider::Qq,
            CatalogKind::Artist,
            "  artist\nname ",
            50,
            1,
            None,
        )
        .unwrap();
        assert_eq!(query.keywords(), "artist name");
        assert_eq!(query.page_size(), 30);
        assert_eq!(query.first_page().position(), CatalogPosition::Page(1));
        assert!(CollectionId::new(Provider::Ncm, CollectionKind::Album, "0").is_err());
        assert!(CollectionId::new(Provider::Qq, CollectionKind::Artist, " ").is_err());
        let identity = CatalogId::Collection(
            CollectionId::new(Provider::Qq, CollectionKind::Artist, "A").unwrap(),
        );
        assert_eq!(
            identity,
            CatalogId::Collection(
                CollectionId::new(Provider::Qq, CollectionKind::Artist, "A").unwrap()
            )
        );
    }
}

pub(in crate::application::catalog) fn first_normalized_text(
    value: &Value,
    fields: &[&str],
) -> Option<String> {
    fields.iter().find_map(|field| {
        value
            .get(*field)
            .and_then(Value::as_str)
            .map(normalize_provider_text)
            .filter(|text| !text.is_empty())
    })
}
