//! FHIRPath values: system types, partial date/times with precision, quantities,
//! and references to nodes of an instance tree.

use crate::model::{Kind, NodeId, Tree};
use rust_decimal::prelude::*;
use rust_decimal::Decimal;
use std::cmp::Ordering;
use std::sync::Arc;

type TimeParts = (u32, Option<u32>, Option<u32>, Option<String>, Option<i32>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DTKind {
    Date,
    DateTime,
    Time,
}

/// A partial date, dateTime or time with explicit precision.
#[derive(Clone, Debug, PartialEq)]
pub struct DT {
    pub kind: DTKind,
    pub year: i32,
    pub month: Option<u32>,
    pub day: Option<u32>,
    pub hour: Option<u32>,
    pub minute: Option<u32>,
    pub second: Option<u32>,
    /// fractional second digits as written
    pub frac: Option<String>,
    /// timezone offset in minutes
    pub tz: Option<i32>,
}

fn num(s: &str, len: usize) -> Option<u32> {
    if s.len() == len && s.bytes().all(|b| b.is_ascii_digit()) {
        s.parse().ok()
    } else {
        None
    }
}

pub fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

impl DT {
    pub fn parse_date(s: &str) -> Option<DT> {
        let parts: Vec<&str> = s.split('-').collect();
        if parts.is_empty() || parts.len() > 3 {
            return None;
        }
        let year = num(parts[0], 4)? as i32;
        let month = match parts.get(1) {
            Some(m) => Some(num(m, 2).filter(|m| (1..=12).contains(m))?),
            None => None,
        };
        let day = match parts.get(2) {
            Some(d) => {
                Some(num(d, 2).filter(|d| *d >= 1 && *d <= days_in_month(year, month.unwrap()))?)
            }
            None => None,
        };
        Some(DT {
            kind: DTKind::Date,
            year,
            month,
            day,
            hour: None,
            minute: None,
            second: None,
            frac: None,
            tz: None,
        })
    }

    /// Parse time "hh(:mm(:ss(.fff)?)?)?" with optional timezone (for dateTime use).
    fn parse_time_parts(s: &str, allow_tz: bool) -> Option<TimeParts> {
        let (body, tz) = if allow_tz { split_tz(s)? } else { (s, None) };
        let parts: Vec<&str> = body.split(':').collect();
        if parts.is_empty() || parts.len() > 3 {
            return None;
        }
        let hour = num(parts[0], 2).filter(|h| *h < 24)?;
        let minute = match parts.get(1) {
            Some(m) => Some(num(m, 2).filter(|m| *m < 60)?),
            None => None,
        };
        let (second, frac) = match parts.get(2) {
            Some(sec) => {
                let (s, f) = match sec.split_once('.') {
                    Some((s, f)) => {
                        if f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()) {
                            return None;
                        }
                        (s, Some(f.to_string()))
                    }
                    None => (*sec, None),
                };
                (Some(num(s, 2).filter(|s| *s < 60)?), f)
            }
            None => (None, None),
        };
        Some((hour, minute, second, frac, tz))
    }

    pub fn parse_time(s: &str) -> Option<DT> {
        let (hour, minute, second, frac, _) = Self::parse_time_parts(s, false)?;
        Some(DT {
            kind: DTKind::Time,
            year: 0,
            month: None,
            day: None,
            hour: Some(hour),
            minute,
            second,
            frac,
            tz: None,
        })
    }

    pub fn parse_datetime(s: &str) -> Option<DT> {
        match s.split_once('T') {
            None => {
                let mut d = Self::parse_date(s)?;
                d.kind = DTKind::DateTime;
                Some(d)
            }
            Some((d, t)) => {
                let mut dt = Self::parse_date(d)?;
                dt.kind = DTKind::DateTime;
                if t.is_empty() {
                    return Some(dt);
                }
                let (h, m, sec, frac, tz) = Self::parse_time_parts(t, true)?;
                dt.hour = Some(h);
                dt.minute = m;
                dt.second = sec;
                dt.frac = frac;
                dt.tz = tz;
                Some(dt)
            }
        }
    }

    /// Precision level: 1 year .. 6 second (fraction counted with seconds), 7 = milliseconds
    pub fn precision_level(&self) -> u8 {
        match self.kind {
            DTKind::Time => {
                if self.frac.is_some() {
                    4
                } else if self.second.is_some() {
                    3
                } else if self.minute.is_some() {
                    2
                } else {
                    1
                }
            }
            _ => {
                if self.frac.is_some() {
                    7
                } else if self.second.is_some() {
                    6
                } else if self.minute.is_some() {
                    5
                } else if self.hour.is_some() {
                    4
                } else if self.day.is_some() {
                    3
                } else if self.month.is_some() {
                    2
                } else {
                    1
                }
            }
        }
    }

    fn millis(&self) -> u32 {
        match &self.frac {
            Some(f) => {
                let mut s: String = f.chars().take(3).collect();
                while s.len() < 3 {
                    s.push('0');
                }
                s.parse().unwrap_or(0)
            }
            None => 0,
        }
    }

    /// Convert to a sortable vector of components at full precision, adjusted to UTC when a tz exists.
    fn normalized(&self) -> DT {
        let Some(tz) = self.tz else {
            return self.clone();
        };
        if (tz == 0 || self.minute.is_none()) && self.hour.is_none() {
            return self.clone();
        }
        let mut d = self.clone();
        // shift by -tz minutes
        let total_min = d.hour.unwrap_or(0) as i64 * 60 + d.minute.unwrap_or(0) as i64 - tz as i64;
        let mut day_shift = total_min.div_euclid(24 * 60);
        let rem = total_min.rem_euclid(24 * 60);
        d.hour = d.hour.map(|_| (rem / 60) as u32);
        if d.minute.is_some() {
            d.minute = Some((rem % 60) as u32);
        }
        d.tz = Some(0);
        if d.day.is_some() {
            let (mut y, mut m, mut dd) = (d.year, d.month.unwrap_or(1), d.day.unwrap_or(1) as i64);
            dd += day_shift;
            while dd < 1 {
                m = if m == 1 {
                    y -= 1;
                    12
                } else {
                    m - 1
                };
                dd += days_in_month(y, m) as i64;
            }
            while dd > days_in_month(y, m) as i64 {
                dd -= days_in_month(y, m) as i64;
                m = if m == 12 {
                    y += 1;
                    1
                } else {
                    m + 1
                };
            }
            d.year = y;
            d.month = Some(m);
            d.day = Some(dd as u32);
            day_shift = 0;
        }
        let _ = day_shift;
        d
    }

    /// Compare: Some(ordering) or None when precision makes the answer unknown.
    pub fn compare(&self, other: &DT) -> Option<Ordering> {
        if self.tz.is_some() != other.tz.is_some()
            && self.hour.is_some()
            && other.hour.is_some()
            && self.kind != DTKind::Time
        {
            return None;
        }
        let (a, b) = if self.tz.is_some() && other.tz.is_some() {
            (self.normalized(), other.normalized())
        } else {
            (self.clone(), other.clone())
        };
        let fields_a = a.fields();
        let fields_b = b.fields();
        let n = fields_a.len().min(fields_b.len());
        for i in 0..n {
            match fields_a[i].cmp(&fields_b[i]) {
                Ordering::Equal => continue,
                o => return Some(o),
            }
        }
        if fields_a.len() == fields_b.len() {
            Some(Ordering::Equal)
        } else {
            None
        }
    }

    /// Components present, with seconds+millis merged into one precision step.
    fn fields(&self) -> Vec<i64> {
        let mut v = Vec::new();
        if self.kind != DTKind::Time {
            v.push(self.year as i64);
            match self.month {
                Some(m) => v.push(m as i64),
                None => return v,
            }
            match self.day {
                Some(d) => v.push(d as i64),
                None => return v,
            }
        }
        match self.hour {
            Some(h) => v.push(h as i64),
            None => return v,
        }
        match self.minute {
            Some(m) => v.push(m as i64),
            None => return v,
        }
        if let Some(s) = self.second {
            v.push(s as i64 * 1000 + self.millis() as i64);
        }
        v
    }

    pub fn to_fhirpath_string(&self) -> String {
        let mut s = String::new();
        if self.kind != DTKind::Time {
            s.push_str(&format!("{:04}", self.year));
            if let Some(m) = self.month {
                s.push_str(&format!("-{m:02}"));
                if let Some(d) = self.day {
                    s.push_str(&format!("-{d:02}"));
                }
            }
            if self.kind == DTKind::Date || self.hour.is_none() {
                return s;
            }
            s.push('T');
        }
        if let Some(h) = self.hour {
            s.push_str(&format!("{h:02}"));
            if let Some(m) = self.minute {
                s.push_str(&format!(":{m:02}"));
                if let Some(sec) = self.second {
                    s.push_str(&format!(":{sec:02}"));
                    if let Some(f) = &self.frac {
                        s.push('.');
                        s.push_str(f);
                    }
                }
            }
        }
        if let Some(tz) = self.tz {
            if self.kind != DTKind::Time {
                if tz == 0 {
                    s.push('Z');
                } else {
                    let sign = if tz < 0 { '-' } else { '+' };
                    s.push_str(&format!("{sign}{:02}:{:02}", tz.abs() / 60, tz.abs() % 60));
                }
            }
        }
        s
    }
}

fn split_tz(s: &str) -> Option<(&str, Option<i32>)> {
    if let Some(b) = s.strip_suffix('Z') {
        return Some((b, Some(0)));
    }
    if let Some(i) = s.rfind(['+', '-']) {
        let (b, tz) = s.split_at(i);
        let sign = if tz.starts_with('-') { -1 } else { 1 };
        let (h, m) = tz[1..].split_once(':')?;
        let h = num(h, 2).filter(|h| *h <= 14)?;
        let m = num(m, 2).filter(|m| *m < 60)?;
        return Some((b, Some(sign * (h as i32 * 60 + m as i32))));
    }
    Some((s, None))
}

#[derive(Clone)]
pub struct NodeRef {
    pub tree: Arc<Tree>,
    pub id: NodeId,
}

impl std::fmt::Debug for NodeRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Node({})", self.tree.path(self.id))
    }
}

impl NodeRef {
    pub fn node(&self) -> &crate::model::Node {
        self.tree.node(self.id)
    }
    pub fn same(&self, other: &NodeRef) -> bool {
        Arc::ptr_eq(&self.tree, &other.tree) && self.id == other.id
    }
}

#[derive(Clone, Debug)]
pub enum Value {
    Bool(bool),
    Int(i64),
    Long(i64),
    Dec(Decimal),
    Str(String),
    Date(DT),
    DateTime(DT),
    Time(DT),
    Quantity(Decimal, String),
    Node(NodeRef),
    /// Tuple / object values: type() results, defineVariable-free reflection.
    Obj(Arc<Vec<(String, Value)>>),
}

pub type Collection = Vec<Value>;

pub fn calendar_unit(u: &str) -> Option<&'static str> {
    Some(match u {
        "year" | "years" => "year",
        "month" | "months" => "month",
        "week" | "weeks" => "week",
        "day" | "days" => "day",
        "hour" | "hours" => "hour",
        "minute" | "minutes" => "minute",
        "second" | "seconds" => "second",
        "millisecond" | "milliseconds" => "millisecond",
        _ => return None,
    })
}

/// Map UCUM time units to calendar names (for date arithmetic and equality).
pub fn ucum_to_calendar(u: &str) -> Option<&'static str> {
    Some(match u {
        "a" => "year",
        "mo" => "month",
        "wk" => "week",
        "d" => "day",
        "h" => "hour",
        "min" => "minute",
        "s" => "second",
        "ms" => "millisecond",
        _ => return None,
    })
}

impl Value {
    pub fn type_name(&self) -> String {
        match self {
            Value::Bool(_) => "System.Boolean".into(),
            Value::Int(_) => "System.Integer".into(),
            Value::Long(_) => "System.Long".into(),
            Value::Dec(_) => "System.Decimal".into(),
            Value::Str(_) => "System.String".into(),
            Value::Date(_) => "System.Date".into(),
            Value::DateTime(_) => "System.DateTime".into(),
            Value::Time(_) => "System.Time".into(),
            Value::Quantity(..) => "System.Quantity".into(),
            Value::Node(n) => format!("FHIR.{}", n.node().type_code),
            Value::Obj(_) => "System.Object".into(),
        }
    }

    /// Convert a FHIR primitive node into its system value (other values unchanged).
    pub fn to_system(&self) -> Option<Value> {
        match self {
            Value::Node(n) => node_system_value(n),
            v => Some(v.clone()),
        }
    }

    pub fn as_str(&self) -> Option<String> {
        match self.to_system()? {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self.to_system()? {
            Value::Bool(b) => Some(b),
            _ => None,
        }
    }

    pub fn as_int(&self) -> Option<i64> {
        match self.to_system()? {
            Value::Int(i) | Value::Long(i) => Some(i),
            _ => None,
        }
    }

    pub fn is_node(&self) -> bool {
        matches!(self, Value::Node(_))
    }

    pub fn is_primitive_like(&self) -> bool {
        match self {
            Value::Node(n) => n.node().kind == Kind::Primitive,
            Value::Obj(_) => false,
            _ => true,
        }
    }
}

pub fn node_system_value(n: &NodeRef) -> Option<Value> {
    let node = n.node();
    match node.kind {
        Kind::Primitive => {
            let v = node.value.as_ref()?;
            Some(primitive_value(&node.type_code, v))
        }
        Kind::Complex
            if node.type_code == "Quantity"
                || matches!(
                    node.type_code.as_str(),
                    "Age" | "Duration" | "Distance" | "Count" | "SimpleQuantity" | "MoneyQuantity"
                ) =>
        {
            let value = n.tree.child_value(n.id, "value")?;
            let d = Decimal::from_str(value)
                .ok()
                .or_else(|| Decimal::from_scientific(value).ok())?;
            let code = n.tree.child_value(n.id, "code");
            let system = n.tree.child_value(n.id, "system");
            let unit = match (code, system) {
                (Some(c), Some("http://unitsofmeasure.org")) => c.to_string(),
                (Some(c), None) => c.to_string(),
                _ => n
                    .tree
                    .child_value(n.id, "unit")
                    .or(code)
                    .unwrap_or("1")
                    .to_string(),
            };
            Some(Value::Quantity(d, unit))
        }
        _ => Some(Value::Node(n.clone())),
    }
}

pub fn primitive_value(type_code: &str, v: &str) -> Value {
    match type_code {
        "boolean" => match v {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            _ => Value::Str(v.to_string()),
        },
        "integer" | "unsignedInt" | "positiveInt" => v
            .parse()
            .map(Value::Int)
            .unwrap_or_else(|_| Value::Str(v.to_string())),
        "integer64" => v
            .parse()
            .map(Value::Long)
            .unwrap_or_else(|_| Value::Str(v.to_string())),
        "decimal" => parse_decimal(v)
            .map(Value::Dec)
            .unwrap_or_else(|| Value::Str(v.to_string())),
        "date" => DT::parse_date(v)
            .map(Value::Date)
            .unwrap_or_else(|| Value::Str(v.to_string())),
        "dateTime" | "instant" => DT::parse_datetime(v)
            .map(Value::DateTime)
            .unwrap_or_else(|| Value::Str(v.to_string())),
        "time" => DT::parse_time(v)
            .map(Value::Time)
            .unwrap_or_else(|| Value::Str(v.to_string())),
        _ => Value::Str(v.to_string()),
    }
}

pub fn parse_decimal(v: &str) -> Option<Decimal> {
    Decimal::from_str(v).ok().or_else(|| {
        if v.contains(['e', 'E']) {
            Decimal::from_scientific(v).ok()
        } else {
            None
        }
    })
}

pub fn dec_of(v: &Value) -> Option<Decimal> {
    match v {
        Value::Int(i) | Value::Long(i) => Some(Decimal::from(*i)),
        Value::Dec(d) => Some(*d),
        _ => None,
    }
}

/// Decimal string as FHIRPath prints it (keep scale).
pub fn dec_to_string(d: &Decimal) -> String {
    d.to_string()
}

pub fn value_to_string(v: &Value) -> Option<String> {
    Some(match v.to_system()? {
        Value::Bool(b) => b.to_string(),
        Value::Int(i) | Value::Long(i) => i.to_string(),
        Value::Dec(d) => dec_to_string(&d),
        Value::Str(s) => s,
        Value::Date(d) | Value::DateTime(d) | Value::Time(d) => d.to_fhirpath_string(),
        Value::Quantity(d, u) => {
            if calendar_unit(&u).is_some() {
                format!("{} {}", dec_to_string(&d), u)
            } else {
                format!("{} '{}'", dec_to_string(&d), u)
            }
        }
        Value::Node(_) | Value::Obj(_) => return None,
    })
}

/// Equality (=). Returns None when the result is empty (unknown).
pub fn equals(a: &Value, b: &Value) -> Option<bool> {
    let (sa, sb) = (a.to_system()?, b.to_system()?);
    match (&sa, &sb) {
        (Value::Node(x), Value::Node(y)) => Some(nodes_equal(x, y, false)),
        (Value::Node(_), _) | (_, Value::Node(_)) => Some(false),
        (Value::Bool(x), Value::Bool(y)) => Some(x == y),
        (Value::Str(x), Value::Str(y)) => Some(x == y),
        (
            Value::Int(_) | Value::Long(_) | Value::Dec(_),
            Value::Int(_) | Value::Long(_) | Value::Dec(_),
        ) => Some(dec_of(&sa)? == dec_of(&sb)?),
        (Value::Date(x), Value::Date(y))
        | (Value::DateTime(x), Value::DateTime(y))
        | (Value::Time(x), Value::Time(y)) => x.compare(y).map(|o| o == Ordering::Equal),
        (Value::Date(x), Value::DateTime(y)) | (Value::DateTime(x), Value::Date(y)) => {
            let mut xx = x.clone();
            xx.kind = DTKind::DateTime;
            let mut yy = y.clone();
            yy.kind = DTKind::DateTime;
            xx.compare(&yy).map(|o| o == Ordering::Equal)
        }
        (Value::Quantity(..), Value::Quantity(..)) => {
            quantity_compare(&sa, &sb, false).map(|o| o == Ordering::Equal)
        }
        (Value::Obj(x), Value::Obj(y)) => Some(
            x.len() == y.len()
                && x.iter()
                    .zip(y.iter())
                    .all(|((k1, v1), (k2, v2))| k1 == k2 && equals(v1, v2).unwrap_or(false)),
        ),
        _ => Some(false),
    }
}

fn normalize_ws(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Equivalence (~). Never empty.
pub fn equivalent(a: &Value, b: &Value) -> bool {
    let (Some(sa), Some(sb)) = (a.to_system(), b.to_system()) else {
        return false;
    };
    match (&sa, &sb) {
        (Value::Node(x), Value::Node(y)) => nodes_equal(x, y, true),
        (Value::Str(x), Value::Str(y)) => normalize_ws(x) == normalize_ws(y),
        (
            Value::Int(_) | Value::Long(_) | Value::Dec(_),
            Value::Int(_) | Value::Long(_) | Value::Dec(_),
        ) => {
            let (x, y) = (dec_of(&sa).unwrap(), dec_of(&sb).unwrap());
            let p = x.scale().min(y.scale());
            x.round_dp(p) == y.round_dp(p)
        }
        (Value::Date(x), Value::Date(y))
        | (Value::DateTime(x), Value::DateTime(y))
        | (Value::Time(x), Value::Time(y)) => x.compare(y) == Some(Ordering::Equal),
        (Value::Date(_), Value::DateTime(_)) | (Value::DateTime(_), Value::Date(_)) => {
            equals(&sa, &sb).unwrap_or(false)
        }
        (Value::Quantity(..), Value::Quantity(..)) => quantity_compare(&sa, &sb, true)
            .map(|o| o == Ordering::Equal)
            .unwrap_or(false),
        _ => equals(&sa, &sb).unwrap_or(false),
    }
}

fn nodes_equal(x: &NodeRef, y: &NodeRef, equiv: bool) -> bool {
    let (nx, ny) = (x.node(), y.node());
    if nx.kind == Kind::Primitive || ny.kind == Kind::Primitive {
        let (a, b) = (node_system_value(x), node_system_value(y));
        return match (a, b) {
            (Some(a), Some(b)) => {
                if equiv {
                    equivalent(&a, &b)
                } else {
                    equals(&a, &b).unwrap_or(false)
                }
            }
            _ => false,
        };
    }
    let cx: Vec<_> = nx
        .children
        .iter()
        .filter(|&&c| !(equiv && x.tree.node(c).name == "id"))
        .collect();
    let cy: Vec<_> = ny
        .children
        .iter()
        .filter(|&&c| !(equiv && y.tree.node(c).name == "id"))
        .collect();
    if cx.len() != cy.len() {
        return false;
    }
    // compare children grouped by name, in order
    for (a, b) in cx.iter().zip(cy.iter()) {
        let (na, nb) = (x.tree.node(**a), y.tree.node(**b));
        if na.name != nb.name {
            return false;
        }
        let ra = NodeRef {
            tree: x.tree.clone(),
            id: **a,
        };
        let rb = NodeRef {
            tree: y.tree.clone(),
            id: **b,
        };
        let ok = if na.kind == Kind::Primitive && na.value.is_some() && nb.value.is_some() {
            let (va, vb) = (
                node_system_value(&ra).unwrap(),
                node_system_value(&rb).unwrap(),
            );
            if equiv {
                equivalent(&va, &vb)
            } else {
                equals(&va, &vb).unwrap_or(false)
            }
        } else {
            nodes_equal(&ra, &rb, equiv)
        };
        if !ok {
            return false;
        }
    }
    true
}

/// Compare two system values for ordering (<, >). None = empty result; Err = type error.
pub fn compare(a: &Value, b: &Value) -> Result<Option<Ordering>, String> {
    let (sa, sb) = (
        a.to_system().ok_or("no value")?,
        b.to_system().ok_or("no value")?,
    );
    Ok(match (&sa, &sb) {
        (
            Value::Int(_) | Value::Long(_) | Value::Dec(_),
            Value::Int(_) | Value::Long(_) | Value::Dec(_),
        ) => Some(dec_of(&sa).unwrap().cmp(&dec_of(&sb).unwrap())),
        (Value::Str(x), Value::Str(y)) => Some(x.cmp(y)),
        (Value::Date(x), Value::Date(y))
        | (Value::DateTime(x), Value::DateTime(y))
        | (Value::Time(x), Value::Time(y)) => x.compare(y),
        (Value::Date(x), Value::DateTime(y)) | (Value::DateTime(x), Value::Date(y)) => {
            let mut xx = x.clone();
            xx.kind = DTKind::DateTime;
            let mut yy = y.clone();
            yy.kind = DTKind::DateTime;
            xx.compare(&yy)
        }
        (Value::Quantity(..), Value::Quantity(..)) => quantity_compare(&sa, &sb, false),
        _ => {
            return Err(format!(
                "Unable to compare values of type {} and {}",
                sa.type_name(),
                sb.type_name()
            ))
        }
    })
}

/// Compare quantities after unit conversion.
pub fn quantity_compare(a: &Value, b: &Value, equiv: bool) -> Option<Ordering> {
    let (Value::Quantity(va, ua), Value::Quantity(vb, ub)) = (a, b) else {
        return None;
    };
    if ua == ub {
        if equiv {
            let p = va.scale().min(vb.scale());
            return Some(va.round_dp(p).cmp(&vb.round_dp(p)));
        }
        return Some(va.cmp(vb));
    }
    // calendar vs UCUM durations: equal for week and below
    let ca = calendar_unit(ua).or(if equiv { ucum_to_calendar(ua) } else { None });
    let cb = calendar_unit(ub).or(if equiv { ucum_to_calendar(ub) } else { None });
    let norm_cal = |u: &str| -> Option<&'static str> {
        let c = calendar_unit(u)?;
        Some(match c {
            "week" => "wk",
            "day" => "d",
            "hour" => "h",
            "minute" => "min",
            "second" => "s",
            "millisecond" => "ms",
            "year" if equiv => "a",
            "month" if equiv => "mo",
            _ => return None,
        })
    };
    let _ = (ca, cb);
    let ua2 = norm_cal(ua).map(String::from).unwrap_or_else(|| ua.clone());
    let ub2 = norm_cal(ub).map(String::from).unwrap_or_else(|| ub.clone());
    if calendar_unit(ua).is_some() && norm_cal(ua).is_none()
        || calendar_unit(ub).is_some() && norm_cal(ub).is_none()
    {
        return None;
    }
    let (ca, fa) = crate::ucum::canonical(&ua2)?;
    let (cb, fb) = crate::ucum::canonical(&ub2)?;
    if ca != cb {
        return None;
    }
    let xa = *va * fa;
    let xb = *vb * fb;
    if equiv {
        let p = va.scale().min(vb.scale());
        return Some(xa.round_dp(p).cmp(&xb.round_dp(p)));
    }
    Some(xa.normalize().cmp(&xb.normalize()))
}
