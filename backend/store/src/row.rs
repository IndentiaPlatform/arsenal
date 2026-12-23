use crate::{Cell, Error, Result};
use chrono::{DateTime, NaiveDate, NaiveTime, SecondsFormat, Utc};
use serde_json::Value;
use std::sync::Arc;
use uuid::Uuid;
pub trait Encode {
    fn encode(&self) -> Cell;
}
pub trait Decode: Sized {
    fn decode(cell: &Cell) -> Result<Self>;
}
impl<T: Encode + ?Sized> Encode for &T {
    fn encode(&self) -> Cell {
        (**self).encode()
    }
}
impl<T: Encode> Encode for Option<T> {
    fn encode(&self) -> Cell {
        self.as_ref().map(Encode::encode).unwrap_or(Cell::Null)
    }
}
impl<T: Decode> Decode for Option<T> {
    fn decode(v: &Cell) -> Result<Self> {
        if v == &Cell::Null {
            Ok(None)
        } else {
            T::decode(v).map(Some)
        }
    }
}
impl Encode for str {
    fn encode(&self) -> Cell {
        Cell::Text(self.to_string())
    }
}
impl Encode for String {
    fn encode(&self) -> Cell {
        Cell::Text(self.clone())
    }
}
impl Decode for String {
    fn decode(v: &Cell) -> Result<Self> {
        match v {
            Cell::Text(s) => Ok(s.clone()),
            Cell::Integer(v) => Ok(v.to_string()),
            Cell::Real(v) => Ok(v.to_string()),
            _ => Err(Error::invalid("string")),
        }
    }
}
macro_rules! number {($($n:ty),*)=>{$(
impl Encode for $n{fn encode(&self)->Cell{Cell::Integer(*self as i64)}}
impl Decode for $n{fn decode(v:&Cell)->Result<Self>{match v{Cell::Integer(x)=>(*x).try_into().map_err(|_|Error::invalid("integer range")),
// `expr::bigint` rounds. The planner drops the cast, so round here.
Cell::Real(x) if x.is_finite()&&x.abs()<9e15=>(x.round() as i64).try_into().map_err(|_|Error::invalid("integer range")),_=>String::decode(v)?.parse().map_err(|_|Error::invalid("integer"))}}}
)*}}
number!(i8, u8, i16, u16, i32, u32, i64, usize);
macro_rules! float {($($n:ty),*)=>{$(
impl Encode for $n{fn encode(&self)->Cell{Cell::Real(*self as f64)}}
impl Decode for $n{fn decode(v:&Cell)->Result<Self>{String::decode(v)?.parse().map_err(|_|Error::invalid("float"))}}
)*}}
float!(f32, f64);
impl Encode for bool {
    fn encode(&self) -> Cell {
        Cell::Integer(i64::from(*self))
    }
}
impl Decode for bool {
    fn decode(v: &Cell) -> Result<Self> {
        match String::decode(v)?.as_str() {
            "1" | "true" | "t" => Ok(true),
            "0" | "false" | "f" => Ok(false),
            _ => Err(Error::invalid("boolean")),
        }
    }
}
impl Decode for () {
    fn decode(_: &Cell) -> Result<Self> {
        Ok(())
    }
}
impl Encode for DateTime<Utc> {
    fn encode(&self) -> Cell {
        Cell::Text(self.to_rfc3339_opts(SecondsFormat::Micros, true))
    }
}
impl Decode for DateTime<Utc> {
    fn decode(v: &Cell) -> Result<Self> {
        String::decode(v)?
            .parse()
            .map_err(|_| Error::invalid("timestamp"))
    }
}
macro_rules! text {($($n:ty),*)=>{$(
impl Encode for $n{fn encode(&self)->Cell{Cell::Text(self.to_string())}}
impl Decode for $n{fn decode(v:&Cell)->Result<Self>{String::decode(v)?.parse().map_err(|_|Error::invalid(stringify!($n)))}}
)*}}
text!(Uuid, NaiveTime, NaiveDate, Value);
pub mod types {
    #[derive(Debug, Clone)]
    pub struct Json<T>(pub T);
}
impl<T: serde::Serialize> Encode for types::Json<T> {
    fn encode(&self) -> Cell {
        Cell::Text(serde_json::to_string(&self.0).expect("serializable JSON"))
    }
}
impl<T: serde::de::DeserializeOwned> Decode for types::Json<T> {
    fn decode(v: &Cell) -> Result<Self> {
        serde_json::from_str(&String::decode(v)?)
            .map(Self)
            .map_err(|_| Error::invalid("json"))
    }
}
impl Encode for [u8] {
    fn encode(&self) -> Cell {
        Cell::Blob(self.to_vec())
    }
}
impl Decode for Vec<u8> {
    fn decode(v: &Cell) -> Result<Self> {
        if let Cell::Blob(data) = v {
            Ok(data.clone())
        } else {
            Err(Error::invalid("bytes"))
        }
    }
}
impl<T> Encode for Vec<T>
where
    [T]: Encode,
{
    fn encode(&self) -> Cell {
        self.as_slice().encode()
    }
}
impl<T, const N: usize> Encode for [T; N]
where
    [T]: Encode,
{
    fn encode(&self) -> Cell {
        self.as_slice().encode()
    }
}
impl Encode for [&str] {
    fn encode(&self) -> Cell {
        Cell::Text(serde_json::json!(self).to_string())
    }
}
macro_rules! list {($($n:ty),*)=>{$(
impl Encode for [$n]{fn encode(&self)->Cell{Cell::Text(serde_json::json!(self).to_string())}}
impl Decode for Vec<$n>{fn decode(v:&Cell)->Result<Self>{serde_json::from_str(&String::decode(v)?).map_err(|_|Error::invalid("list"))}}
)*}}
list!(
    Uuid,
    String,
    i32,
    i64,
    i16,
    bool,
    Value,
    Option<String>,
    Option<Uuid>,
    Option<i64>,
    Option<i32>,
    Vec<u8>
);
/// Elements have the form of a single timestamp, so they compare as text.
impl Encode for [DateTime<Utc>] {
    fn encode(&self) -> Cell {
        let times: Vec<_> = self
            .iter()
            .map(|t| t.to_rfc3339_opts(SecondsFormat::Micros, true))
            .collect();
        times.encode()
    }
}
impl Decode for Vec<DateTime<Utc>> {
    fn decode(v: &Cell) -> Result<Self> {
        serde_json::from_str(&String::decode(v)?).map_err(|_| Error::invalid("list"))
    }
}
#[derive(Debug, Clone)]
pub struct Record {
    pub(crate) names: Arc<Vec<String>>,
    pub(crate) data: Vec<Cell>,
}
pub trait ColumnIndex {
    fn position(&self, row: &Record) -> Result<usize>;
}
impl ColumnIndex for usize {
    fn position(&self, _: &Record) -> Result<usize> {
        Ok(*self)
    }
}
impl ColumnIndex for &str {
    fn position(&self, row: &Record) -> Result<usize> {
        row.names
            .iter()
            .position(|k| k.eq_ignore_ascii_case(self))
            .ok_or_else(|| Error::invalid(self))
    }
}
pub trait Row {
    fn try_get<T: Decode, I: ColumnIndex>(&self, i: I) -> Result<T>;
    fn get<T: Decode, I: ColumnIndex>(&self, i: I) -> T {
        self.try_get(i).expect("typed field")
    }
}
impl Row for Record {
    fn try_get<T: Decode, I: ColumnIndex>(&self, i: I) -> Result<T> {
        let n = i.position(self)?;
        let v = self
            .data
            .get(n)
            .ok_or_else(|| Error::invalid("column index"))?;
        T::decode(v).map_err(|e| Error::Protocol(format!("field {}: {e}", self.names[n])))
    }
}
impl Record {
    pub fn contains(&self, key: &str) -> bool {
        key.position(self).is_ok()
    }
}
pub trait FromRow<'r, R = Record>: Sized {
    fn from_row(row: &'r R) -> Result<Self>;
}
impl FromRow<'_, Record> for Record {
    fn from_row(row: &Record) -> Result<Self> {
        Ok(row.clone())
    }
}
macro_rules! tuples {($first:ident:$n:tt $(,$t:ident:$i:tt)*)=>{
impl<$first:Decode,$($t:Decode),*> FromRow<'_, Record> for ($first,$($t,)*){fn from_row(row:&Record)->Result<Self>{Ok((row.try_get(0)?,$(row.try_get($n-$i)?,)*))}}
tuples!($($t:$i),*);
};()=>{}}
tuples!(A:23,B:22,C:21,D:20,E:19,F:18,G:17,H:16,I:15,J:14,K:13,L:12,M:11,N:10,O:9,P:8,Q:7,R:6,S:5,T:4,U:3,V:2,W:1,X:0);
impl Encode for [Option<&str>] {
    fn encode(&self) -> Cell {
        Cell::Text(serde_json::json!(self).to_string())
    }
}
list!(Option<DateTime<Utc>>);
impl Encode for [Option<&Value>] {
    fn encode(&self) -> Cell {
        Cell::Text(serde_json::json!(self).to_string())
    }
}
impl Encode for [&[u8]] {
    fn encode(&self) -> Cell {
        Cell::Text(serde_json::json!(self.iter().map(hex::encode).collect::<Vec<_>>()).to_string())
    }
}
