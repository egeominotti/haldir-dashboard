//! Every setting of Haldir 0.3: what it does, its default and its limits. Taken from the source of
//! 0.3.18, and checked against the real program in `tests/local_real.rs`.

use std::sync::LazyLock;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Serialize, Deserialize)]
pub struct Setting {
    /// Such as `http.listen_addr`.
    pub name: String,
    #[serde(rename = "type")]
    pub kind: Kind,
    /// `None` when it is not set unless somebody sets it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    /// The first version that knows it, when it is not in all of 0.3.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    /// Haldir only reads it when it starts.
    #[serde(default)]
    pub restart: bool,
    /// Whoever knows the value can misuse it.
    #[serde(default)]
    pub secret: bool,
    pub help: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Boolean,
    Integer,
    Number,
    String,
    Enum,
    List,
}

static ALL: LazyLock<Vec<Setting>> =
    LazyLock::new(|| serde_json::from_str(include_str!("catalogue.json")).unwrap_or_default());

pub fn all() -> &'static [Setting] {
    &ALL
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_complete_and_makes_sense() {
        assert_eq!(all().len(), 178);
        for s in all() {
            assert!(!s.help.is_empty() && s.help.ends_with('.'), "{}", s.name);
            assert_eq!(s.kind == Kind::Enum, s.choices.is_some(), "{}", s.name);
            let fits = match (&s.default, s.kind) {
                (None, _) => true,
                (Some(v), Kind::Boolean) => v.is_boolean(),
                (Some(v), Kind::Integer) => v.is_i64(),
                (Some(v), Kind::Number) => v.is_number(),
                (Some(v), Kind::String | Kind::Enum) => v.is_string(),
                (Some(v), Kind::List) => v.is_array(),
            };
            assert!(fits, "{}", s.name);
        }
    }
}
