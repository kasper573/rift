//! JSON as files write it, with nothing in it stated twice.

use std::borrow::Borrow;
use std::fmt::{self, Formatter};

use serde::de::{Deserializer, Error, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, de::DeserializeSeed};
use serde_json::{Map, Number, Value};

/// JSON in which no object states a name again. A reader of JSON takes the later for both, so what
/// two edits brought together both state would lose what the earlier says with nobody told.
pub struct StatedOnce(pub Value);

impl Borrow<Value> for StatedOnce {
    fn borrow(&self) -> &Value {
        &self.0
    }
}

/// How the refusal of a name stated again ends, the name before it.
pub(super) const TWICE: &str = " is stated twice";

impl<'de> Deserialize<'de> for StatedOnce {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<StatedOnce, D::Error> {
        deserializer.deserialize_any(AnyJson).map(StatedOnce)
    }
}

struct AnyJson;

impl<'de> Visitor<'de> for AnyJson {
    type Value = Value;

    fn expecting(&self, f: &mut Formatter) -> fmt::Result {
        f.write_str("JSON")
    }

    fn visit_unit<E: Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_bool<E: Error>(self, value: bool) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_i64<E: Error>(self, value: i64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_u64<E: Error>(self, value: u64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_f64<E: Error>(self, value: f64) -> Result<Value, E> {
        Ok(Number::from_f64(value).map_or(Value::Null, Value::Number))
    }

    fn visit_str<E: Error>(self, value: &str) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_string<E: Error>(self, value: String) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Value, A::Error> {
        let mut read = Vec::new();
        while let Some(StatedOnce(item)) = items.next_element()? {
            read.push(item);
        }
        Ok(Value::Array(read))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut fields: A) -> Result<Value, A::Error> {
        let mut read = Map::new();
        while let Some(name) = fields.next_key::<String>()? {
            if read.contains_key(&name) {
                // Refused as its value is read, so that the refusal is placed at the name.
                fields.next_value_seed(Again(&name))?;
            }
            let StatedOnce(value) = fields.next_value()?;
            read.insert(name, value);
        }
        Ok(Value::Object(read))
    }
}

struct Again<'n>(&'n str);

impl<'de> DeserializeSeed<'de> for Again<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, _deserializer: D) -> Result<(), D::Error> {
        Err(D::Error::custom(format!("{}{TWICE}", self.0)))
    }
}
