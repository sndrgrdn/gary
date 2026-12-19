//! Direct zero-`serde_json::Value` serializer writing any `serde::Serialize` value into owned
//! [`Data`] or a live JS [`Val`] with `serde_json` semantics.

use std::collections::BTreeMap;
use std::fmt;

use rune_psychoscript::{Data, HostCtx, JsError, JsResult, Val};
use serde::ser::{
    Impossible, Serialize, SerializeMap, SerializeSeq, SerializeStruct, SerializeStructVariant,
    SerializeTuple, SerializeTupleStruct, SerializeTupleVariant,
};

#[derive(Debug)]
struct StringError(String);

impl StringError {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for StringError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StringError {}

impl serde::ser::Error for StringError {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Self(msg.to_string())
    }
}

/// Serializes `value` directly into a [`Data`] tree, matching `serde_json::to_value` semantics.
///
/// Non-finite floats and `None` become `Data::Nil`, bytes become a list of integers, and
/// externally tagged enum variants use single-key maps just like JSON.
pub fn serialize_to_data<T: Serialize + ?Sized>(value: &T) -> Result<Data, String> {
    value.serialize(DataSerializer).map_err(|err| err.0)
}

/// Serializes `value` directly into a live JS [`Val`] through a [`Data`] intermediate.
pub fn serialize_to_val<T: Serialize + ?Sized>(ctx: &mut HostCtx<'_>, value: &T) -> JsResult<Val> {
    let data = serialize_to_data(value).map_err(JsError::runtime)?;
    Ok(data.to_val(ctx))
}

struct DataSerializer;

fn u64_to_data(value: u64) -> Data {
    if let Ok(signed) = i64::try_from(value) {
        Data::Integer(signed)
    } else {
        Data::Number(value as f64)
    }
}

impl serde::Serializer for DataSerializer {
    type Ok = Data;
    type Error = StringError;
    type SerializeSeq = SerializeVec;
    type SerializeTuple = SerializeVec;
    type SerializeTupleStruct = SerializeVec;
    type SerializeTupleVariant = SerializeTupleVariantData;
    type SerializeMap = SerializeMapData;
    type SerializeStruct = SerializeStructData;
    type SerializeStructVariant = SerializeStructVariantData;

    fn serialize_bool(self, value: bool) -> Result<Data, Self::Error> {
        Ok(Data::Bool(value))
    }

    fn serialize_i8(self, value: i8) -> Result<Data, Self::Error> {
        self.serialize_i64(i64::from(value))
    }

    fn serialize_i16(self, value: i16) -> Result<Data, Self::Error> {
        self.serialize_i64(i64::from(value))
    }

    fn serialize_i32(self, value: i32) -> Result<Data, Self::Error> {
        self.serialize_i64(i64::from(value))
    }

    fn serialize_i64(self, value: i64) -> Result<Data, Self::Error> {
        Ok(Data::Integer(value))
    }

    fn serialize_i128(self, value: i128) -> Result<Data, Self::Error> {
        if let Ok(signed) = i64::try_from(value) {
            Ok(Data::Integer(signed))
        } else if let Ok(unsigned) = u64::try_from(value) {
            Ok(u64_to_data(unsigned))
        } else {
            Err(StringError::new("i128 out of JSON number range"))
        }
    }

    fn serialize_u8(self, value: u8) -> Result<Data, Self::Error> {
        self.serialize_u64(u64::from(value))
    }

    fn serialize_u16(self, value: u16) -> Result<Data, Self::Error> {
        self.serialize_u64(u64::from(value))
    }

    fn serialize_u32(self, value: u32) -> Result<Data, Self::Error> {
        self.serialize_u64(u64::from(value))
    }

    fn serialize_u64(self, value: u64) -> Result<Data, Self::Error> {
        Ok(u64_to_data(value))
    }

    fn serialize_u128(self, value: u128) -> Result<Data, Self::Error> {
        if let Ok(unsigned) = u64::try_from(value) {
            Ok(u64_to_data(unsigned))
        } else {
            Err(StringError::new("u128 out of JSON number range"))
        }
    }

    fn serialize_f32(self, value: f32) -> Result<Data, Self::Error> {
        if value.is_finite() {
            Ok(Data::Number(f64::from(value)))
        } else {
            Ok(Data::Nil)
        }
    }

    fn serialize_f64(self, value: f64) -> Result<Data, Self::Error> {
        if value.is_finite() {
            Ok(Data::Number(value))
        } else {
            Ok(Data::Nil)
        }
    }

    fn serialize_char(self, value: char) -> Result<Data, Self::Error> {
        let mut text = String::new();
        text.push(value);
        Ok(Data::String(text))
    }

    fn serialize_str(self, value: &str) -> Result<Data, Self::Error> {
        Ok(Data::String(value.to_owned()))
    }

    fn serialize_bytes(self, value: &[u8]) -> Result<Data, Self::Error> {
        Ok(Data::List(
            value
                .iter()
                .map(|&byte| Data::Integer(i64::from(byte)))
                .collect(),
        ))
    }

    fn serialize_none(self) -> Result<Data, Self::Error> {
        Ok(Data::Nil)
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<Data, Self::Error> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<Data, Self::Error> {
        Ok(Data::Nil)
    }

    fn serialize_unit_struct(self, _name: &'static str) -> Result<Data, Self::Error> {
        Ok(Data::Nil)
    }

    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
    ) -> Result<Data, Self::Error> {
        Ok(Data::String(variant.to_owned()))
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        value: &T,
    ) -> Result<Data, Self::Error> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<Data, Self::Error> {
        let inner = value.serialize(self)?;
        let mut map = BTreeMap::new();
        map.insert(variant.to_owned(), inner);
        Ok(Data::Map(map))
    }

    fn serialize_seq(self, len: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> {
        Ok(SerializeVec::new(len))
    }

    fn serialize_tuple(self, len: usize) -> Result<Self::SerializeTuple, Self::Error> {
        Ok(SerializeVec::new(Some(len)))
    }

    fn serialize_tuple_struct(
        self,
        _name: &'static str,
        len: usize,
    ) -> Result<Self::SerializeTupleStruct, Self::Error> {
        Ok(SerializeVec::new(Some(len)))
    }

    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeTupleVariant, Self::Error> {
        Ok(SerializeTupleVariantData {
            variant: variant.to_owned(),
            items: Vec::with_capacity(len.min(1024)),
        })
    }

    fn serialize_map(self, len: Option<usize>) -> Result<Self::SerializeMap, Self::Error> {
        Ok(SerializeMapData::new(len))
    }

    fn serialize_struct(
        self,
        _name: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStruct, Self::Error> {
        Ok(SerializeStructData::new(len))
    }

    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeStructVariant, Self::Error> {
        Ok(SerializeStructVariantData {
            variant: variant.to_owned(),
            map: BTreeMap::new(),
        })
    }

    fn collect_str<T: fmt::Display + ?Sized>(self, value: &T) -> Result<Data, Self::Error> {
        Ok(Data::String(value.to_string()))
    }
}

struct SerializeVec {
    items: Vec<Data>,
}

impl SerializeVec {
    fn new(len: Option<usize>) -> Self {
        Self {
            items: Vec::with_capacity(len.unwrap_or(0).min(1024)),
        }
    }
}

impl SerializeSeq for SerializeVec {
    type Ok = Data;
    type Error = StringError;

    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Self::Error> {
        self.items.push(value.serialize(DataSerializer)?);
        Ok(())
    }

    fn end(self) -> Result<Data, Self::Error> {
        Ok(Data::List(self.items))
    }
}

impl SerializeTuple for SerializeVec {
    type Ok = Data;
    type Error = StringError;

    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Self::Error> {
        SerializeSeq::serialize_element(self, value)
    }

    fn end(self) -> Result<Data, Self::Error> {
        SerializeSeq::end(self)
    }
}

impl SerializeTupleStruct for SerializeVec {
    type Ok = Data;
    type Error = StringError;

    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Self::Error> {
        SerializeSeq::serialize_element(self, value)
    }

    fn end(self) -> Result<Data, Self::Error> {
        SerializeSeq::end(self)
    }
}

struct SerializeTupleVariantData {
    variant: String,
    items: Vec<Data>,
}

impl SerializeTupleVariant for SerializeTupleVariantData {
    type Ok = Data;
    type Error = StringError;

    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Self::Error> {
        self.items.push(value.serialize(DataSerializer)?);
        Ok(())
    }

    fn end(self) -> Result<Data, Self::Error> {
        let mut map = BTreeMap::new();
        map.insert(self.variant, Data::List(self.items));
        Ok(Data::Map(map))
    }
}

struct SerializeMapData {
    map: BTreeMap<String, Data>,
    next_key: Option<String>,
}

impl SerializeMapData {
    fn new(_len: Option<usize>) -> Self {
        Self {
            map: BTreeMap::new(),
            next_key: None,
        }
    }
}

impl SerializeMap for SerializeMapData {
    type Ok = Data;
    type Error = StringError;

    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<(), Self::Error> {
        self.next_key = Some(key.serialize(MapKeySerializer)?);
        Ok(())
    }

    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Self::Error> {
        let key = self
            .next_key
            .take()
            .ok_or_else(|| StringError::new("serialize_value called before serialize_key"))?;
        self.map.insert(key, value.serialize(DataSerializer)?);
        Ok(())
    }

    fn end(self) -> Result<Data, Self::Error> {
        Ok(Data::Map(self.map))
    }
}

struct SerializeStructData {
    map: BTreeMap<String, Data>,
}

impl SerializeStructData {
    fn new(_len: usize) -> Self {
        Self {
            map: BTreeMap::new(),
        }
    }
}

impl SerializeStruct for SerializeStructData {
    type Ok = Data;
    type Error = StringError;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        self.map
            .insert(key.to_owned(), value.serialize(DataSerializer)?);
        Ok(())
    }

    fn end(self) -> Result<Data, Self::Error> {
        Ok(Data::Map(self.map))
    }
}

struct SerializeStructVariantData {
    variant: String,
    map: BTreeMap<String, Data>,
}

impl SerializeStructVariant for SerializeStructVariantData {
    type Ok = Data;
    type Error = StringError;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        self.map
            .insert(key.to_owned(), value.serialize(DataSerializer)?);
        Ok(())
    }

    fn end(self) -> Result<Data, Self::Error> {
        let mut outer = BTreeMap::new();
        outer.insert(self.variant, Data::Map(self.map));
        Ok(Data::Map(outer))
    }
}

struct MapKeySerializer;

fn key_must_be_a_string() -> StringError {
    StringError::new("key must be a string")
}

fn float_key(value: f64) -> Result<String, StringError> {
    if !value.is_finite() {
        return Err(StringError::new("float key must be finite"));
    }
    serde_json::to_string(&value).map_err(|err| StringError::new(err.to_string()))
}

fn float32_key(value: f32) -> Result<String, StringError> {
    if !value.is_finite() {
        return Err(StringError::new("float key must be finite"));
    }
    serde_json::to_string(&value).map_err(|err| StringError::new(err.to_string()))
}

impl serde::Serializer for MapKeySerializer {
    type Ok = String;
    type Error = StringError;
    type SerializeSeq = Impossible<String, StringError>;
    type SerializeTuple = Impossible<String, StringError>;
    type SerializeTupleStruct = Impossible<String, StringError>;
    type SerializeTupleVariant = Impossible<String, StringError>;
    type SerializeMap = Impossible<String, StringError>;
    type SerializeStruct = Impossible<String, StringError>;
    type SerializeStructVariant = Impossible<String, StringError>;

    fn serialize_bool(self, value: bool) -> Result<String, Self::Error> {
        Ok(if value { "true" } else { "false" }.to_owned())
    }

    fn serialize_i8(self, value: i8) -> Result<String, Self::Error> {
        Ok(value.to_string())
    }

    fn serialize_i16(self, value: i16) -> Result<String, Self::Error> {
        Ok(value.to_string())
    }

    fn serialize_i32(self, value: i32) -> Result<String, Self::Error> {
        Ok(value.to_string())
    }

    fn serialize_i64(self, value: i64) -> Result<String, Self::Error> {
        Ok(value.to_string())
    }

    fn serialize_i128(self, value: i128) -> Result<String, Self::Error> {
        Ok(value.to_string())
    }

    fn serialize_u8(self, value: u8) -> Result<String, Self::Error> {
        Ok(value.to_string())
    }

    fn serialize_u16(self, value: u16) -> Result<String, Self::Error> {
        Ok(value.to_string())
    }

    fn serialize_u32(self, value: u32) -> Result<String, Self::Error> {
        Ok(value.to_string())
    }

    fn serialize_u64(self, value: u64) -> Result<String, Self::Error> {
        Ok(value.to_string())
    }

    fn serialize_u128(self, value: u128) -> Result<String, Self::Error> {
        Ok(value.to_string())
    }

    fn serialize_f32(self, value: f32) -> Result<String, Self::Error> {
        float32_key(value)
    }

    fn serialize_f64(self, value: f64) -> Result<String, Self::Error> {
        float_key(value)
    }

    fn serialize_char(self, value: char) -> Result<String, Self::Error> {
        let mut text = String::new();
        text.push(value);
        Ok(text)
    }

    fn serialize_str(self, value: &str) -> Result<String, Self::Error> {
        Ok(value.to_owned())
    }

    fn serialize_bytes(self, _value: &[u8]) -> Result<String, Self::Error> {
        Err(key_must_be_a_string())
    }

    fn serialize_none(self) -> Result<String, Self::Error> {
        Err(key_must_be_a_string())
    }

    fn serialize_some<T: Serialize + ?Sized>(self, _value: &T) -> Result<String, Self::Error> {
        Err(key_must_be_a_string())
    }

    fn serialize_unit(self) -> Result<String, Self::Error> {
        Err(key_must_be_a_string())
    }

    fn serialize_unit_struct(self, _name: &'static str) -> Result<String, Self::Error> {
        Err(key_must_be_a_string())
    }

    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
    ) -> Result<String, Self::Error> {
        Ok(variant.to_owned())
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        value: &T,
    ) -> Result<String, Self::Error> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        _variant_index: u32,
        _variant: &'static str,
        _value: &T,
    ) -> Result<String, Self::Error> {
        Err(key_must_be_a_string())
    }

    fn serialize_seq(self, _len: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> {
        Err(key_must_be_a_string())
    }

    fn serialize_tuple(self, _len: usize) -> Result<Self::SerializeTuple, Self::Error> {
        Err(key_must_be_a_string())
    }

    fn serialize_tuple_struct(
        self,
        _name: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeTupleStruct, Self::Error> {
        Err(key_must_be_a_string())
    }

    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        _variant: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeTupleVariant, Self::Error> {
        Err(key_must_be_a_string())
    }

    fn serialize_map(self, _len: Option<usize>) -> Result<Self::SerializeMap, Self::Error> {
        Err(key_must_be_a_string())
    }

    fn serialize_struct(
        self,
        _name: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeStruct, Self::Error> {
        Err(key_must_be_a_string())
    }

    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        _variant: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeStructVariant, Self::Error> {
        Err(key_must_be_a_string())
    }

    fn collect_str<T: fmt::Display + ?Sized>(self, value: &T) -> Result<String, Self::Error> {
        Ok(value.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune_psychoscript::{Script, ScriptOptions, Sources};
    use serde::Serialize;
    use serde::Serializer;

    #[derive(Serialize)]
    enum Kind {
        Unit,
        New(i32),
        Tuple(u8, String),
        Struct { enabled: bool, weight: f64 },
    }

    struct UnitStruct;

    impl Serialize for UnitStruct {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            serializer.serialize_unit_struct("UnitStruct")
        }
    }

    #[derive(Serialize)]
    struct Pair(i32, String);

    #[derive(Serialize)]
    struct Wrapper(i64);

    struct Bytes<'a>(&'a [u8]);

    impl Serialize for Bytes<'_> {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            serializer.serialize_bytes(self.0)
        }
    }

    #[derive(Serialize, PartialEq, Eq, PartialOrd, Ord)]
    enum KeyEnum {
        Alpha,
    }

    #[derive(Serialize)]
    struct Nested {
        id: u64,
        name: String,
        flags: Vec<bool>,
        meta: BTreeMap<String, Option<i64>>,
        ratio: f64,
        small: f32,
        letter: char,
        pair: Pair,
        wrapper: Wrapper,
        unit: (),
        unit_struct: UnitStruct,
        kind_unit: Kind,
        kind_new: Kind,
        kind_tuple: Kind,
        kind_struct: Kind,
        bytes: Bytes<'static>,
        int_keys: BTreeMap<i32, String>,
        bool_keys: BTreeMap<bool, u8>,
        char_keys: BTreeMap<char, u8>,
        enum_keys: BTreeMap<KeyEnum, u8>,
        tuple: (i8, u32, i64),
    }

    fn sample() -> Nested {
        let mut meta = BTreeMap::new();
        meta.insert("some".to_owned(), Some(-42));
        meta.insert("none".to_owned(), None);
        let mut int_keys = BTreeMap::new();
        int_keys.insert(-7, "neg".to_owned());
        int_keys.insert(12, "pos".to_owned());
        let mut bool_keys = BTreeMap::new();
        bool_keys.insert(false, 0);
        bool_keys.insert(true, 1);
        let mut char_keys = BTreeMap::new();
        char_keys.insert('a', 1);
        let mut enum_keys = BTreeMap::new();
        enum_keys.insert(KeyEnum::Alpha, 9);
        Nested {
            id: u64::MAX,
            name: "gäry \"test\"\n".to_owned(),
            flags: vec![true, false, true],
            meta,
            ratio: 1.25,
            small: 0.1,
            letter: '€',
            pair: Pair(-3, "three".to_owned()),
            wrapper: Wrapper(i64::MIN),
            unit: (),
            unit_struct: UnitStruct,
            kind_unit: Kind::Unit,
            kind_new: Kind::New(-9),
            kind_tuple: Kind::Tuple(7, "seven".to_owned()),
            kind_struct: Kind::Struct {
                enabled: true,
                weight: 2.5,
            },
            bytes: Bytes(&[0, 127, 255]),
            int_keys,
            bool_keys,
            char_keys,
            enum_keys,
            tuple: (-128, 4_000_000_000, i64::MAX),
        }
    }

    fn assert_matches_json<T: Serialize + ?Sized>(value: &T) {
        let json = serde_json::to_value(value).expect("json value");
        let expected = Data::from_json(&json);
        let actual = serialize_to_data(value).expect("direct data");
        assert_eq!(actual, expected);
    }

    #[test]
    fn direct_serializer_matches_serde_json_value_for_nested_values() {
        assert_matches_json(&sample());
        assert_matches_json(&serde_json::json!({
            "array": [1, 2.5, null, true, "x"],
            "nested": { "empty": [], "obj": { "k": -0.0 } },
        }));
        assert_matches_json(&Vec::<i64>::new());
        assert_matches_json(&None::<u8>);
        assert_matches_json(&Some(Some(10_u16)));
        assert_matches_json(&f32::from_bits(0x7f80_0000));
        assert_matches_json(&f64::NAN);
        assert_matches_json(&f64::INFINITY);
        assert_matches_json(&(-0.0_f64));
        assert_matches_json(&f64::MAX);
        assert_matches_json(&u64::MAX);
        assert_matches_json(&i64::MIN);
        assert_matches_json(&i128::from(i64::MIN));
        assert_matches_json(&u128::from(u64::MAX));
    }

    #[test]
    fn out_of_range_128_bit_integers_return_errors() {
        assert!(serialize_to_data(&(u128::from(u64::MAX) + 1)).is_err());
        assert!(serialize_to_data(&(i128::from(i64::MIN) - 1)).is_err());
    }

    #[test]
    fn serialize_to_val_matches_data_inside_live_vm() {
        let mut value = sample();
        value.id = 123;
        value.wrapper = Wrapper(1000);
        value.tuple = (-128, 4_000_000_000, 9_000_000_000);
        let expected = serialize_to_data(&value).expect("data");
        let sources = Sources::new()
            .with("init.js", "export function read() { return __injected; }")
            .entry("init.js");
        let options = ScriptOptions::new().setup(move |host| {
            let injected = serialize_to_val(host.ctx(), &value)?;
            host.ctx().set_global("__injected", injected);
            Ok(())
        });
        let script = Script::with_options("serde-bridge-test", sources, options);
        assert!(script.error().is_none(), "boot: {:?}", script.error());
        let out = script.query("read", Vec::new()).expect("query");
        assert_eq!(out, expected);
    }
}
