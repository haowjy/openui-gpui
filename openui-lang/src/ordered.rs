//! JSON that keeps its keys in the order written. A component's props are positional in key
//! order, and `serde_json`'s own map keeps that order only when some crate in the build turns on
//! its `preserve_order` (GPUI does in the app; the node and CLI don't), so library specs are read
//! and written with this instead.

use std::fmt;

use indexmap::IndexMap;
use serde::de::{Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::ser::{Serialize, SerializeMap, SerializeSeq, Serializer};
use serde_json::Value as J;

#[derive(Clone, Debug, Default, PartialEq)]
pub enum OJ {
    #[default]
    Null,
    Bool(bool),
    Num(serde_json::Number),
    Str(String),
    List(Vec<OJ>),
    Obj(IndexMap<String, OJ>),
}

impl OJ {
    pub fn get(&self, key: &str) -> Option<&OJ> {
        match self {
            OJ::Obj(m) => m.get(key),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            OJ::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&IndexMap<String, OJ>> {
        match self {
            OJ::Obj(m) => Some(m),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[OJ]> {
        match self {
            OJ::List(l) => Some(l),
            _ => None,
        }
    }

    /// As `serde_json` (key order then as that build keeps it).
    pub fn to_json(&self) -> J {
        match self {
            OJ::Null => J::Null,
            OJ::Bool(b) => J::Bool(*b),
            OJ::Num(n) => J::Number(n.clone()),
            OJ::Str(s) => J::String(s.clone()),
            OJ::List(l) => J::Array(l.iter().map(OJ::to_json).collect()),
            OJ::Obj(m) => J::Object(m.iter().map(|(k, v)| (k.clone(), v.to_json())).collect()),
        }
    }

    pub fn from_json(j: &J) -> OJ {
        match j {
            J::Null => OJ::Null,
            J::Bool(b) => OJ::Bool(*b),
            J::Number(n) => OJ::Num(n.clone()),
            J::String(s) => OJ::Str(s.clone()),
            J::Array(l) => OJ::List(l.iter().map(OJ::from_json).collect()),
            J::Object(m) => OJ::Obj(m.iter().map(|(k, v)| (k.clone(), OJ::from_json(v))).collect()),
        }
    }

    pub fn parse(text: &str) -> Result<OJ, serde_json::Error> {
        serde_json::from_str(text)
    }

    pub fn pretty(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    /// An object from pairs.
    pub fn obj<K: Into<String>>(pairs: impl IntoIterator<Item = (K, OJ)>) -> OJ {
        OJ::Obj(pairs.into_iter().map(|(k, v)| (k.into(), v)).collect())
    }
}

impl From<&str> for OJ {
    fn from(s: &str) -> OJ {
        OJ::Str(s.to_string())
    }
}

impl From<String> for OJ {
    fn from(s: String) -> OJ {
        OJ::Str(s)
    }
}

impl From<bool> for OJ {
    fn from(b: bool) -> OJ {
        OJ::Bool(b)
    }
}

impl From<Vec<OJ>> for OJ {
    fn from(l: Vec<OJ>) -> OJ {
        OJ::List(l)
    }
}

impl Serialize for OJ {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            OJ::Null => s.serialize_unit(),
            OJ::Bool(b) => s.serialize_bool(*b),
            OJ::Num(n) => n.serialize(s),
            OJ::Str(v) => s.serialize_str(v),
            OJ::List(l) => {
                let mut seq = s.serialize_seq(Some(l.len()))?;
                for item in l {
                    seq.serialize_element(item)?;
                }
                seq.end()
            }
            OJ::Obj(m) => {
                let mut map = s.serialize_map(Some(m.len()))?;
                for (k, v) in m {
                    map.serialize_entry(k, v)?;
                }
                map.end()
            }
        }
    }
}

struct Seen;

impl<'de> Visitor<'de> for Seen {
    type Value = OJ;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("JSON")
    }
    fn visit_unit<E>(self) -> Result<OJ, E> {
        Ok(OJ::Null)
    }
    fn visit_none<E>(self) -> Result<OJ, E> {
        Ok(OJ::Null)
    }
    fn visit_bool<E>(self, b: bool) -> Result<OJ, E> {
        Ok(OJ::Bool(b))
    }
    fn visit_i64<E>(self, n: i64) -> Result<OJ, E> {
        Ok(OJ::Num(n.into()))
    }
    fn visit_u64<E>(self, n: u64) -> Result<OJ, E> {
        Ok(OJ::Num(n.into()))
    }
    fn visit_f64<E>(self, n: f64) -> Result<OJ, E> {
        Ok(serde_json::Number::from_f64(n).map_or(OJ::Null, OJ::Num))
    }
    fn visit_str<E>(self, s: &str) -> Result<OJ, E> {
        Ok(OJ::Str(s.to_string()))
    }
    fn visit_string<E>(self, s: String) -> Result<OJ, E> {
        Ok(OJ::Str(s))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<OJ, A::Error> {
        let mut out = Vec::new();
        while let Some(v) = seq.next_element()? {
            out.push(v);
        }
        Ok(OJ::List(out))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<OJ, A::Error> {
        let mut out = IndexMap::new();
        while let Some((k, v)) = map.next_entry::<String, OJ>()? {
            out.insert(k, v);
        }
        Ok(OJ::Obj(out))
    }
}

impl<'de> Deserialize<'de> for OJ {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<OJ, D::Error> {
        d.deserialize_any(Seen)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_key_order() {
        let text = r#"{"z":1,"a":{"y":true,"b":null},"m":[1.5,"x"]}"#;
        let v = OJ::parse(text).unwrap();
        assert_eq!(v.as_object().unwrap().keys().collect::<Vec<_>>(), ["z", "a", "m"]);
        assert_eq!(serde_json::to_string(&v).unwrap(), text);
    }
}
