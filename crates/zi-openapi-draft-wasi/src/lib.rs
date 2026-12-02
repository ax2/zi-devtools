//! Produce a request checklist from an explicitly selected operation without resolving external data.

use std::collections::BTreeMap;

use serde_json::Value;

pub const MAX_BYTES: usize = 64 * 1024;
pub const MAX_PATH_BYTES: usize = 256;
const MAX_TERM_BYTES: usize = 128;
const MAX_FIELDS: usize = 32;
const MAX_JSON_MARKS: usize = 4096;
const MAX_REFERENCE_LINKS: usize = 8;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    InvalidSelector,
    TooLarge,
    InvalidUtf8,
    InvalidJson,
    TooComplex,
    UnsupportedVersion,
    InvalidOperation,
    OperationMissing,
    UnsupportedReference,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub location: String,
    pub required: bool,
    pub sensitive: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Body {
    pub required: bool,
    pub media: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Draft {
    pub method: String,
    pub path: String,
    pub fields: Vec<Field>,
    pub body: Option<Body>,
    pub security: bool,
}

pub fn preview(bytes: &[u8], method: &str, path: &str) -> Result<Draft, Error> {
    let method = method.to_ascii_lowercase();
    if !matches!(
        method.as_str(),
        "get" | "put" | "post" | "delete" | "options" | "head" | "patch" | "trace"
    ) || !path.starts_with('/')
        || path.starts_with("//")
        || path.len() > MAX_PATH_BYTES
        || path.contains(['?', '#', '\\'])
        || path.chars().any(unsafe_label)
    {
        return Err(Error::InvalidSelector);
    }
    if bytes.len() > MAX_BYTES {
        return Err(Error::TooLarge);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| Error::InvalidUtf8)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if text
        .bytes()
        .filter(|byte| matches!(byte, b'[' | b']' | b'{' | b'}' | b':' | b',' | b'\\'))
        .take(MAX_JSON_MARKS + 1)
        .count()
        > MAX_JSON_MARKS
    {
        return Err(Error::TooComplex);
    }
    let root = zi_text_core::parse_strict_json(text).map_err(|_| Error::InvalidJson)?;
    if !root
        .get("openapi")
        .and_then(Value::as_str)
        .is_some_and(supported_version)
    {
        return Err(Error::UnsupportedVersion);
    }
    let paths = root
        .get("paths")
        .and_then(Value::as_object)
        .ok_or(Error::InvalidOperation)?;
    let path_item = paths.get(path).ok_or(Error::OperationMissing)?;
    if path_item.get("$ref").is_some() {
        return Err(Error::UnsupportedReference);
    }
    let operation = path_item
        .as_object()
        .ok_or(Error::InvalidOperation)?
        .get(&method)
        .ok_or(Error::OperationMissing)?;
    if !operation.is_object() {
        return Err(Error::InvalidOperation);
    }
    if operation.get("$ref").is_some() {
        return Err(Error::UnsupportedReference);
    }

    // Operation parameters override path parameters with the same name and location.
    let mut fields = parameters(&root, path_item.get("parameters"))?;
    fields.extend(parameters(&root, operation.get("parameters"))?);
    if fields.len() > MAX_FIELDS {
        return Err(Error::TooComplex);
    }
    let fields = fields.into_values().collect();
    let body = operation
        .get("requestBody")
        .map(|item| request_body(&root, item))
        .transpose()?;
    let security = match operation.get("security").or_else(|| root.get("security")) {
        Some(value) => {
            let list = value.as_array().ok_or(Error::InvalidOperation)?;
            if list.iter().any(|value| !value.is_object()) {
                return Err(Error::InvalidOperation);
            }
            list.iter()
                .any(|value| value.as_object().is_some_and(|item| !item.is_empty()))
        }
        None => false,
    };
    Ok(Draft {
        method: method.to_ascii_uppercase(),
        path: path.to_owned(),
        fields,
        body,
        security,
    })
}

fn unsafe_label(character: char) -> bool {
    character.is_whitespace()
        || character.is_control()
        || matches!(character, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn supported_version(version: &str) -> bool {
    version
        .strip_prefix("3.0.")
        .or_else(|| version.strip_prefix("3.1."))
        .is_some_and(|patch| {
            !patch.is_empty() && patch.len() <= 3 && patch.bytes().all(|byte| byte.is_ascii_digit())
        })
}

fn component<'a>(root: &'a Value, mut item: &'a Value, section: &str) -> Result<&'a Value, Error> {
    for depth in 0..=MAX_REFERENCE_LINKS {
        let Some(reference) = item.get("$ref") else {
            return Ok(item);
        };
        let (pointer, name) = reference
            .as_str()
            .and_then(|reference| reference.strip_prefix("#/components/"))
            .and_then(|reference| reference.split_once('/'))
            .ok_or(Error::UnsupportedReference)?;
        if depth == MAX_REFERENCE_LINKS
            || pointer != section
            || name.is_empty()
            || name.contains(['/', '%'])
            || name
                .match_indices('~')
                .any(|(index, _)| !matches!(name.as_bytes().get(index + 1), Some(b'0' | b'1')))
        {
            return Err(Error::UnsupportedReference);
        }
        let name = name.replace("~1", "/").replace("~0", "~");
        item = root
            .get("components")
            .and_then(|component| component.get(section))
            .and_then(|section| section.get(name))
            .ok_or(Error::UnsupportedReference)?;
    }
    unreachable!("bounded reference check returns on the final hop")
}

fn required(item: &Value) -> Result<bool, Error> {
    item.get("required").map_or(Ok(false), |required| {
        required.as_bool().ok_or(Error::InvalidOperation)
    })
}

fn parameters(
    root: &Value,
    items: Option<&Value>,
) -> Result<BTreeMap<(String, String), Field>, Error> {
    let mut fields = BTreeMap::new();
    let Some(items) = items else {
        return Ok(fields);
    };
    let items = items.as_array().ok_or(Error::InvalidOperation)?;
    if items.len() > MAX_FIELDS {
        return Err(Error::TooComplex);
    }
    for parameter in items {
        let parameter = component(root, parameter, "parameters")?;
        let name = parameter
            .get("name")
            .and_then(Value::as_str)
            .ok_or(Error::InvalidOperation)?;
        let location = parameter
            .get("in")
            .and_then(Value::as_str)
            .ok_or(Error::InvalidOperation)?;
        let required = required(parameter)?;
        if name.is_empty()
            || name.len() > MAX_TERM_BYTES
            || name.chars().any(unsafe_label)
            || !matches!(location, "path" | "query" | "header" | "cookie")
            || (location == "path" && !required)
            || (location == "header" && !name.bytes().all(http_token))
        {
            return Err(Error::InvalidOperation);
        }
        let key = if location == "header" {
            name.to_ascii_lowercase()
        } else {
            name.to_owned()
        };
        let field = Field {
            name: name.to_owned(),
            location: location.to_owned(),
            required,
            sensitive: location == "cookie" || sensitive(name),
        };
        if fields.insert((location.to_owned(), key), field).is_some() {
            return Err(Error::InvalidOperation);
        }
    }
    Ok(fields)
}

fn sensitive(name: &str) -> bool {
    let normalized: String = name
        .to_ascii_lowercase()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    [
        "auth",
        "apikey",
        "cookie",
        "passwd",
        "password",
        "secret",
        "signature",
        "token",
    ]
    .iter()
    .any(|marker| normalized.contains(marker))
}

fn http_token(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte)
}

fn request_body(root: &Value, item: &Value) -> Result<Body, Error> {
    let item = component(root, item, "requestBodies")?;
    let content = item
        .get("content")
        .and_then(Value::as_object)
        .ok_or(Error::InvalidOperation)?;
    if content.is_empty() {
        return Err(Error::InvalidOperation);
    }
    if content.len() > MAX_FIELDS {
        return Err(Error::TooComplex);
    }
    let mut media = Vec::with_capacity(content.len());
    for (name, value) in content {
        let (kind, subtype) = name.split_once('/').ok_or(Error::InvalidOperation)?;
        if name.len() > MAX_TERM_BYTES
            || kind.is_empty()
            || subtype.is_empty()
            || !kind.bytes().chain(subtype.bytes()).all(http_token)
            || !value.is_object()
        {
            return Err(Error::InvalidOperation);
        }
        media.push(name.to_owned());
    }
    Ok(Body {
        required: required(item)?,
        media,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_only_the_selected_operation_with_override_and_sensitive_fields() {
        let spec = br##"{"openapi":"3.1.0","security":[{"Bearer":[]}],"paths":{"/items/{id}":{
            "parameters":[{"in":"path","name":"id","required":true},{"in":"header","name":"X-Api-Key"}],
            "post":{"security":[],"parameters":[{"in":"header","name":"x-api-key","required":true,"example":"never copied"}],
            "requestBody":{"$ref":"#/components/requestBodies/NewItem"}}}},
            "components":{"requestBodies":{"NewItem":{"required":true,"content":{"application/json":{"example":{"private":"never copied"}}}}}}}"##;
        let draft = preview(spec, "POST", "/items/{id}").unwrap();
        assert!(!draft.security);
        assert_eq!(draft.fields.len(), 2);
        assert_eq!(
            draft.fields[0],
            Field {
                name: "x-api-key".into(),
                location: "header".into(),
                required: true,
                sensitive: true
            }
        );
        assert_eq!(draft.body.unwrap().media, ["application/json"]);
        assert_eq!(
            preview(spec, "PUT", "/items/{id}"),
            Err(Error::OperationMissing)
        );
    }

    #[test]
    fn rejects_duplicate_json_and_remote_or_cyclic_references() {
        let duplicate = br#"{"openapi":"3.1.0","paths":{},"paths":{}}"#;
        assert_eq!(preview(duplicate, "get", "/items"), Err(Error::InvalidJson));
        let remote = br#"{"openapi":"3.1.0","paths":{"/items":{"get":{"parameters":[{"$ref":"file:///elsewhere.json"}]}}}}"#;
        assert_eq!(
            preview(remote, "get", "/items"),
            Err(Error::UnsupportedReference)
        );
        let cycle = br##"{"openapi":"3.1.0","paths":{"/items":{"get":{"parameters":[{"$ref":"#/components/parameters/a"}]}}},
            "components":{"parameters":{"a":{"$ref":"#/components/parameters/a"}}}}"##;
        assert_eq!(
            preview(cycle, "get", "/items"),
            Err(Error::UnsupportedReference)
        );
    }

    #[test]
    fn rejects_invalid_path_or_schema_before_any_result() {
        assert_eq!(
            preview(b"", "GET", "/path?token=hidden"),
            Err(Error::InvalidSelector)
        );
        assert_eq!(preview(b"", "GET", "//other"), Err(Error::InvalidSelector));
        assert_eq!(preview(b"\xff", "GET", "/items"), Err(Error::InvalidUtf8));
        assert_eq!(
            preview(br#"{"swagger":"2.0","paths":{}}"#, "GET", "/items"),
            Err(Error::UnsupportedVersion)
        );
    }
}
