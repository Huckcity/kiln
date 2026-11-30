//! FHIRPath evaluator.

use super::parser::{BinOp, Expr, Literal, TypeSpec};
use super::value::*;
use crate::context::Context;
use crate::model::Kind;
use base64::Engine as _;
use rust_decimal::prelude::*;
use rust_decimal::Decimal;
use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::HashMap;

#[derive(Debug, Clone)]
pub struct EvalError(pub String);

impl std::fmt::Display for EvalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

type R<T> = Result<T, EvalError>;

fn err<T>(m: impl Into<String>) -> R<T> {
    Err(EvalError(m.into()))
}

/// Callbacks into the host (validator) for functions that need more than the tree.
pub trait Hooks {
    fn resolve(&self, _reference: &str, _from: &NodeRef) -> Option<Value> {
        None
    }
    fn member_of(&self, _value: &Value, _vs: &str) -> Option<bool> {
        None
    }
    fn conforms_to(&self, _value: &Value, _profile: &str) -> Option<bool> {
        None
    }
    fn subsumes(&self, _system: &str, _a: &str, _b: &str) -> Option<bool> {
        None
    }
    fn html_checks(&self, _value: &Value) -> Option<bool> {
        None
    }
}

pub struct NoHooks;
impl Hooks for NoHooks {}

pub struct Env<'a> {
    pub ctx: Option<&'a Context>,
    pub vars: HashMap<String, Collection>,
    pub hooks: &'a dyn Hooks,
    pub now: DT,
    pub trace: RefCell<Vec<(String, String)>>,
}

impl<'a> Env<'a> {
    pub fn new(ctx: Option<&'a Context>, hooks: &'a dyn Hooks) -> Env<'a> {
        Env {
            ctx,
            vars: HashMap::new(),
            hooks,
            now: now_dt(),
            trace: RefCell::new(Vec::new()),
        }
    }
    pub fn set_var(&mut self, name: &str, v: Collection) {
        self.vars.insert(name.to_string(), v);
    }
}

static NOW_PROVIDER: std::sync::OnceLock<fn() -> f64> = std::sync::OnceLock::new();

/// Override the clock (seconds since the Unix epoch). Needed on platforms without
/// `SystemTime`, such as wasm32-unknown-unknown.
pub fn set_now_provider(f: fn() -> f64) {
    let _ = NOW_PROVIDER.set(f);
}

fn now_secs() -> f64 {
    if let Some(f) = NOW_PROVIDER.get() {
        return f();
    }
    #[cfg(target_arch = "wasm32")]
    {
        0.0
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0)
    }
}

pub fn now_dt() -> DT {
    let secs = now_secs();
    let total = secs as i64;
    let ms = ((secs - total as f64) * 1000.0) as u32;
    let days = total.div_euclid(86400);
    let rem = total.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    DT {
        kind: DTKind::DateTime,
        year: y,
        month: Some(m),
        day: Some(d),
        hour: Some((rem / 3600) as u32),
        minute: Some(((rem % 3600) / 60) as u32),
        second: Some((rem % 60) as u32),
        frac: Some(format!("{ms:03}")),
        tz: Some(0),
    }
}

fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    ((if m <= 2 { y + 1 } else { y }) as i32, m, d)
}

#[derive(Clone, Default)]
struct Frame {
    this: Option<Value>,
    index: Option<usize>,
    total: Option<Collection>,
    defs: Vec<(String, Collection)>,
}

pub fn evaluate(expr: &Expr, input: &Collection, env: &Env) -> R<Collection> {
    let frame = Frame {
        this: if input.len() == 1 {
            Some(input[0].clone())
        } else {
            None
        },
        ..Default::default()
    };
    let mut f = frame;
    eval(expr, input, env, &mut f)
}

/// Collection → boolean per FHIRPath singleton evaluation. None = empty.
pub fn to_bool(c: &Collection) -> R<Option<bool>> {
    match c.len() {
        0 => Ok(None),
        1 => match c[0].to_system() {
            Some(Value::Bool(b)) => Ok(Some(b)),
            _ => Ok(Some(true)),
        },
        _ => err("Expected a single boolean value but found a collection of several items"),
    }
}

fn bool_c(b: bool) -> Collection {
    vec![Value::Bool(b)]
}
fn opt_bool(b: Option<bool>) -> Collection {
    b.map(bool_c).unwrap_or_default()
}

fn single<'c>(c: &'c Collection, what: &str) -> R<Option<&'c Value>> {
    match c.len() {
        0 => Ok(None),
        1 => Ok(Some(&c[0])),
        n => err(format!("{what}: expected a single item but found {n}")),
    }
}

fn literal(l: &Literal) -> Collection {
    match l {
        Literal::Empty => vec![],
        Literal::Bool(b) => vec![Value::Bool(*b)],
        Literal::Str(s) => vec![Value::Str(s.clone())],
        Literal::Int(i) => vec![Value::Int(*i)],
        Literal::Long(i) => vec![Value::Long(*i)],
        Literal::Dec(d) => vec![Value::Dec(*d)],
        Literal::Date(s) => DT::parse_date(s)
            .map(|d| vec![Value::Date(d)])
            .unwrap_or_default(),
        Literal::DateTime(s) => DT::parse_datetime(s)
            .map(|d| vec![Value::DateTime(d)])
            .unwrap_or_default(),
        Literal::Time(s) => DT::parse_time(s)
            .map(|d| vec![Value::Time(d)])
            .unwrap_or_default(),
        Literal::Quantity(d, u) => vec![Value::Quantity(*d, u.clone())],
    }
}

fn children_named(v: &Value, name: &str, out: &mut Collection) {
    if let Value::Node(n) = v {
        for &c in &n.node().children {
            if n.tree.node(c).name == name {
                out.push(Value::Node(NodeRef {
                    tree: n.tree.clone(),
                    id: c,
                }));
            }
        }
    } else if let Value::Obj(o) = v {
        for (k, val) in o.iter() {
            if k == name {
                out.push(val.clone());
            }
        }
    }
}

/// Does value `v` have type `ts` (or a subtype)?
pub fn is_type(v: &Value, ts: &TypeSpec, env: &Env) -> bool {
    let ns = ts.namespace.as_deref();
    let name = ts.name.as_str();
    match v {
        Value::Node(n) => {
            if ns == Some("System") {
                return false;
            }
            let tc = &n.node().type_code;
            if tc == name {
                return true;
            }
            // inheritance via StructureDefinition baseDefinition
            if let Some(ctx) = env.ctx {
                let mut cur = tc.clone();
                for _ in 0..10 {
                    let Some(sd) = ctx.type_def(&cur) else { break };
                    let Some(base) = sd.base_definition.clone() else {
                        break;
                    };
                    let bname = base.rsplit('/').next().unwrap_or("").to_string();
                    if bname == name {
                        return true;
                    }
                    cur = bname;
                }
            } else if matches!(name, "Resource" | "DomainResource")
                && n.node().kind == Kind::Resource
            {
                return true;
            }
            false
        }
        Value::Obj(_) => false,
        sv => {
            if ns == Some("FHIR") {
                return false;
            }
            let sys = sv.type_name();
            sys.strip_prefix("System.") == Some(name)
        }
    }
}

/// as() / ofType(): primitives must match exactly; complex types allow subtypes.
pub fn is_type_exact(v: &Value, ts: &TypeSpec, env: &Env) -> bool {
    if let Value::Node(n) = v {
        if n.node().kind == Kind::Primitive && ts.namespace.as_deref() != Some("System") {
            return n.node().type_code == ts.name;
        }
    }
    is_type(v, ts, env)
}

const SYSTEM_TYPES: &[&str] = &[
    "Boolean", "Integer", "Long", "Decimal", "String", "Date", "DateTime", "Time", "Quantity",
];

fn check_type_known(ts: &TypeSpec, env: &Env) -> R<()> {
    let Some(ctx) = env.ctx else { return Ok(()) };
    let sys = SYSTEM_TYPES.contains(&ts.name.as_str());
    let fhir = || ctx.type_def(&ts.name).is_some();
    let ok = match ts.namespace.as_deref() {
        Some("System") => sys,
        Some("FHIR") => fhir(),
        Some(_) => false,
        None => sys || fhir(),
    };
    if ok {
        Ok(())
    } else {
        err(format!(
            "Unknown type {}{}",
            ts.namespace
                .as_ref()
                .map(|n| format!("{n}."))
                .unwrap_or_default(),
            ts.name
        ))
    }
}

fn type_spec_from_expr(e: &Expr) -> Option<TypeSpec> {
    match e {
        Expr::Ident(n) => Some(TypeSpec {
            namespace: None,
            name: n.clone(),
        }),
        Expr::Member(b, n) => match b.as_ref() {
            Expr::Ident(ns) => Some(TypeSpec {
                namespace: Some(ns.clone()),
                name: n.clone(),
            }),
            _ => None,
        },
        Expr::Lit(Literal::Str(s)) => Some(match s.split_once('.') {
            Some((a, b)) => TypeSpec {
                namespace: Some(a.into()),
                name: b.into(),
            },
            None => TypeSpec {
                namespace: None,
                name: s.clone(),
            },
        }),
        _ => None,
    }
}

fn dedupe(c: Collection) -> Collection {
    let mut out: Collection = Vec::with_capacity(c.len());
    for v in c {
        if !out.iter().any(|o| same_or_equal(o, &v)) {
            out.push(v);
        }
    }
    out
}

fn same_or_equal(a: &Value, b: &Value) -> bool {
    if let (Value::Node(x), Value::Node(y)) = (a, b) {
        if x.same(y) {
            return true;
        }
    }
    equals(a, b).unwrap_or(false)
}

fn eval(expr: &Expr, input: &Collection, env: &Env, f: &mut Frame) -> R<Collection> {
    match expr {
        Expr::Lit(l) => Ok(literal(l)),
        Expr::This => Ok(f
            .this
            .clone()
            .map(|v| vec![v])
            .unwrap_or_else(|| input.clone())),
        Expr::IndexVar => Ok(f
            .index
            .map(|i| vec![Value::Int(i as i64)])
            .unwrap_or_default()),
        Expr::Total => Ok(f.total.clone().unwrap_or_default()),
        Expr::Var(name) => var(name, env, f),
        Expr::Ident(name) => {
            let mut out = Vec::new();
            for v in input {
                children_named(v, name, &mut out);
            }
            if out.is_empty()
                && name
                    .chars()
                    .next()
                    .map(|c| c.is_ascii_uppercase())
                    .unwrap_or(false)
            {
                let ts = TypeSpec {
                    namespace: None,
                    name: name.clone(),
                };
                for v in input {
                    if let Value::Node(n) = v {
                        if n.node().kind == Kind::Resource && is_type(v, &ts, env) {
                            out.push(v.clone());
                        }
                    }
                }
            }
            Ok(out)
        }
        Expr::Member(base, name) => {
            // namespace-qualified type at path start: FHIR.Patient
            let b = eval(base, input, env, f)?;
            let mut out = Vec::new();
            for v in &b {
                children_named(v, name, &mut out);
            }
            Ok(out)
        }
        Expr::Index(base, idx) => {
            let b = eval(base, input, env, f)?;
            let i = eval(idx, input, env, f)?;
            let Some(iv) = single(&i, "index")? else {
                return Ok(vec![]);
            };
            let Some(n) = iv.as_int() else {
                return err("Index must be an integer");
            };
            Ok(if n >= 0 && (n as usize) < b.len() {
                vec![b[n as usize].clone()]
            } else {
                vec![]
            })
        }
        Expr::Neg(e) => {
            let c = eval(e, input, env, f)?;
            let Some(v) = single(&c, "unary minus")? else {
                return Ok(vec![]);
            };
            Ok(match v.to_system() {
                Some(Value::Int(i)) => vec![Value::Int(-i)],
                Some(Value::Long(i)) => vec![Value::Long(-i)],
                Some(Value::Dec(d)) => vec![Value::Dec(if d.is_zero() { d.abs() } else { -d })],
                Some(Value::Quantity(d, u)) => vec![Value::Quantity(-d, u)],
                _ => return err("Unary minus requires a number"),
            })
        }
        Expr::Pos(e) => eval(e, input, env, f),
        Expr::Is(e, ts) => {
            let c = eval(e, input, env, f)?;
            let Some(v) = single(&c, "is")? else {
                return Ok(vec![]);
            };
            Ok(bool_c(is_type(v, ts, env)))
        }
        Expr::As(e, ts) => {
            let c = eval(e, input, env, f)?;
            Ok(c.into_iter()
                .filter(|v| is_type_exact(v, ts, env))
                .collect())
        }
        Expr::Bin(op, l, r) => binary(*op, l, r, input, env, f),
        Expr::Func(base, name, args) => {
            let b = match base {
                Some(b) => eval(b, input, env, f)?,
                None => match &f.this {
                    Some(t) if f.index.is_some() || f.total.is_some() || input.len() == 1 => {
                        if input.len() == 1 {
                            input.clone()
                        } else {
                            vec![t.clone()]
                        }
                    }
                    _ => input.clone(),
                },
            };
            func(name, &b, args, input, env, f)
        }
    }
}

/// Evaluate with variables defined inside the expression kept local to it.
fn eval_scoped(expr: &Expr, input: &Collection, env: &Env, f: &mut Frame) -> R<Collection> {
    let mark = f.defs.len();
    let r = eval(expr, input, env, f);
    f.defs.truncate(mark);
    r
}

fn var(name: &str, env: &Env, f: &Frame) -> R<Collection> {
    for (n, v) in f.defs.iter().rev() {
        if n == name {
            return Ok(v.clone());
        }
    }
    if let Some(v) = env.vars.get(name) {
        return Ok(v.clone());
    }
    Ok(match name {
        "ucum" => vec![Value::Str("http://unitsofmeasure.org".into())],
        "sct" => vec![Value::Str("http://snomed.info/sct".into())],
        "loinc" => vec![Value::Str("http://loinc.org".into())],
        n if n.starts_with("vs-") => vec![Value::Str(format!(
            "http://hl7.org/fhir/ValueSet/{}",
            &n[3..]
        ))],
        n if n.starts_with("ext-") => vec![Value::Str(format!(
            "http://hl7.org/fhir/StructureDefinition/{}",
            &n[4..]
        ))],
        _ => return err(format!("Unknown external constant %{name}")),
    })
}

fn binary(
    op: BinOp,
    l: &Expr,
    r: &Expr,
    input: &Collection,
    env: &Env,
    f: &mut Frame,
) -> R<Collection> {
    // short-circuit boolean operators
    match op {
        BinOp::And => {
            let a = to_bool(&eval_scoped(l, input, env, f)?)?;
            if a == Some(false) {
                return Ok(bool_c(false));
            }
            let b = to_bool(&eval_scoped(r, input, env, f)?)?;
            return Ok(match (a, b) {
                (_, Some(false)) => bool_c(false),
                (Some(true), Some(true)) => bool_c(true),
                _ => vec![],
            });
        }
        BinOp::Or => {
            let a = to_bool(&eval_scoped(l, input, env, f)?)?;
            if a == Some(true) {
                return Ok(bool_c(true));
            }
            let b = to_bool(&eval_scoped(r, input, env, f)?)?;
            return Ok(match (a, b) {
                (_, Some(true)) => bool_c(true),
                (Some(false), Some(false)) => bool_c(false),
                _ => vec![],
            });
        }
        BinOp::Implies => {
            let a = to_bool(&eval_scoped(l, input, env, f)?)?;
            if a == Some(false) {
                return Ok(bool_c(true));
            }
            let b = to_bool(&eval_scoped(r, input, env, f)?)?;
            return Ok(match (a, b) {
                (_, Some(true)) => bool_c(true),
                (Some(true), Some(false)) => bool_c(false),
                _ => vec![],
            });
        }
        BinOp::Xor => {
            let a = to_bool(&eval_scoped(l, input, env, f)?)?;
            let b = to_bool(&eval_scoped(r, input, env, f)?)?;
            return Ok(match (a, b) {
                (Some(x), Some(y)) => bool_c(x != y),
                _ => vec![],
            });
        }
        _ => {}
    }
    let a = eval_scoped(l, input, env, f)?;
    let b = eval_scoped(r, input, env, f)?;
    match op {
        BinOp::Union => {
            let mut c = a;
            c.extend(b);
            Ok(dedupe(c))
        }
        BinOp::Eq | BinOp::Ne => {
            if a.is_empty() || b.is_empty() {
                return Ok(vec![]);
            }
            let r = if a.len() != b.len() {
                Some(false)
            } else {
                let mut res = Some(true);
                for (x, y) in a.iter().zip(b.iter()) {
                    match equals(x, y) {
                        Some(true) => {}
                        Some(false) => {
                            res = Some(false);
                            break;
                        }
                        None => res = None,
                    }
                }
                res
            };
            Ok(opt_bool(if op == BinOp::Ne { r.map(|x| !x) } else { r }))
        }
        BinOp::Equiv | BinOp::NotEquiv => {
            let r = if a.is_empty() && b.is_empty() {
                true
            } else if a.len() != b.len() {
                false
            } else {
                // order-independent
                let mut used = vec![false; b.len()];
                a.iter().all(|x| {
                    for (j, y) in b.iter().enumerate() {
                        if !used[j] && equivalent(x, y) {
                            used[j] = true;
                            return true;
                        }
                    }
                    false
                })
            };
            Ok(bool_c(if op == BinOp::NotEquiv { !r } else { r }))
        }
        BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge => {
            let (Some(x), Some(y)) = (single(&a, "comparison")?, single(&b, "comparison")?) else {
                return Ok(vec![]);
            };
            let o = compare(x, y).map_err(EvalError)?;
            Ok(match o {
                None => vec![],
                Some(o) => bool_c(match op {
                    BinOp::Lt => o == Ordering::Less,
                    BinOp::Gt => o == Ordering::Greater,
                    BinOp::Le => o != Ordering::Greater,
                    _ => o != Ordering::Less,
                }),
            })
        }
        BinOp::In | BinOp::Contains => {
            let (needle, hay) = if op == BinOp::In { (a, b) } else { (b, a) };
            let Some(x) = single(&needle, "membership")? else {
                return Ok(vec![]);
            };
            if hay.is_empty() {
                return Ok(bool_c(false));
            }
            Ok(bool_c(hay.iter().any(|h| equals(x, h).unwrap_or(false))))
        }
        BinOp::Concat => {
            let x = single(&a, "&")?
                .and_then(value_to_string)
                .unwrap_or_default();
            let y = single(&b, "&")?
                .and_then(value_to_string)
                .unwrap_or_default();
            Ok(vec![Value::Str(x + &y)])
        }
        _ => arith(op, &a, &b),
    }
}

fn arith(op: BinOp, a: &Collection, b: &Collection) -> R<Collection> {
    let (Some(x), Some(y)) = (single(a, "arithmetic")?, single(b, "arithmetic")?) else {
        return Ok(vec![]);
    };
    let (Some(x), Some(y)) = (x.to_system(), y.to_system()) else {
        return Ok(vec![]);
    };
    use Value::*;
    Ok(match (op, &x, &y) {
        (BinOp::Add, Str(s), Str(t)) => vec![Str(format!("{s}{t}"))],
        (BinOp::Add | BinOp::Sub, Date(d) | DateTime(d) | Time(d), Quantity(q, u)) => {
            let q = if op == BinOp::Sub { -*q } else { *q };
            match date_add(d, q, u) {
                Some(r) => vec![match &x {
                    Date(_) => Date(r),
                    DateTime(_) => DateTime(r),
                    _ => Time(r),
                }],
                None => {
                    return err(format!(
                        "Cannot add quantity with unit '{u}' to a date/time"
                    ))
                }
            }
        }
        (_, Int(i), Int(j)) => match op {
            BinOp::Add => i.checked_add(*j).map(|v| vec![Int(v)]).unwrap_or_default(),
            BinOp::Sub => i.checked_sub(*j).map(|v| vec![Int(v)]).unwrap_or_default(),
            BinOp::Mul => i.checked_mul(*j).map(|v| vec![Int(v)]).unwrap_or_default(),
            BinOp::Div => {
                if *j == 0 {
                    vec![]
                } else {
                    vec![Dec(Decimal::from(*i) / Decimal::from(*j))]
                }
            }
            BinOp::IntDiv => {
                if *j == 0 {
                    vec![]
                } else {
                    vec![Int(i / j)]
                }
            }
            BinOp::Mod => {
                if *j == 0 {
                    vec![]
                } else {
                    vec![Int(i % j)]
                }
            }
            _ => unreachable!(),
        },
        (_, Int(_) | Long(_) | Dec(_), Int(_) | Long(_) | Dec(_)) => {
            let is_long = matches!(x, Long(_)) || matches!(y, Long(_));
            if is_long && !matches!(x, Dec(_)) && !matches!(y, Dec(_)) {
                let (i, j) = (x.as_int().unwrap(), y.as_int().unwrap());
                return Ok(match op {
                    BinOp::Add => i.checked_add(j).map(|v| vec![Long(v)]).unwrap_or_default(),
                    BinOp::Sub => i.checked_sub(j).map(|v| vec![Long(v)]).unwrap_or_default(),
                    BinOp::Mul => i.checked_mul(j).map(|v| vec![Long(v)]).unwrap_or_default(),
                    BinOp::Div if j != 0 => vec![Dec(Decimal::from(i) / Decimal::from(j))],
                    BinOp::IntDiv if j != 0 => vec![Long(i / j)],
                    BinOp::Mod if j != 0 => vec![Long(i % j)],
                    _ => vec![],
                });
            }
            let (p, q) = (dec_of(&x).unwrap(), dec_of(&y).unwrap());
            match op {
                BinOp::Add => p.checked_add(q).map(|v| vec![Dec(v)]).unwrap_or_default(),
                BinOp::Sub => p.checked_sub(q).map(|v| vec![Dec(v)]).unwrap_or_default(),
                BinOp::Mul => p.checked_mul(q).map(|v| vec![Dec(v)]).unwrap_or_default(),
                BinOp::Div => {
                    if q.is_zero() {
                        vec![]
                    } else {
                        p.checked_div(q)
                            .map(|v| vec![Dec(v.normalize_scale(8))])
                            .unwrap_or_default()
                    }
                }
                BinOp::IntDiv => {
                    if q.is_zero() {
                        vec![]
                    } else {
                        vec![Int((p / q).trunc().to_i64().unwrap_or(0))]
                    }
                }
                BinOp::Mod => {
                    if q.is_zero() {
                        vec![]
                    } else {
                        vec![Dec(p % q)]
                    }
                }
                _ => unreachable!(),
            }
        }
        (BinOp::Add | BinOp::Sub, Quantity(p, u), Quantity(q, v)) => {
            if u == v {
                vec![Quantity(
                    if op == BinOp::Add { p + q } else { p - q },
                    u.clone(),
                )]
            } else {
                match (crate::ucum::canonical(u), crate::ucum::canonical(v)) {
                    (Some((ku, fu)), Some((kv, fv))) if ku == kv => {
                        let qq = q * fv / fu;
                        vec![Quantity(
                            if op == BinOp::Add { p + qq } else { p - qq },
                            u.clone(),
                        )]
                    }
                    _ => vec![],
                }
            }
        }
        (BinOp::Mul | BinOp::Div, Quantity(p, u), Quantity(q, v)) => {
            let unit = if op == BinOp::Mul {
                format!("{}.{}", ucum_unit(u), ucum_unit(v))
            } else {
                format!("{}/{}", ucum_unit(u), ucum_unit(v))
            };
            if op == BinOp::Div && q.is_zero() {
                vec![]
            } else {
                let val = if op == BinOp::Mul { p * q } else { p / q };
                // simplify identical units
                let unit = if op == BinOp::Div && ucum_unit(u) == ucum_unit(v) {
                    "1".to_string()
                } else {
                    unit
                };
                vec![Quantity(val.normalize(), unit)]
            }
        }
        (BinOp::Mul | BinOp::Div, Quantity(p, u), Int(_) | Dec(_)) => {
            let q = dec_of(&y).unwrap();
            if op == BinOp::Div && q.is_zero() {
                vec![]
            } else {
                vec![Quantity(
                    if op == BinOp::Mul { p * q } else { p / q },
                    u.clone(),
                )]
            }
        }
        (BinOp::Mul, Int(_) | Dec(_), Quantity(q, u)) => {
            vec![Quantity(dec_of(&x).unwrap() * q, u.clone())]
        }
        _ => {
            return err(format!(
                "Operator not defined for {} and {}",
                x.type_name(),
                y.type_name()
            ))
        }
    })
}

trait NormScale {
    fn normalize_scale(self, min: u32) -> Decimal;
}
impl NormScale for Decimal {
    fn normalize_scale(self, _min: u32) -> Decimal {
        let n = self.normalize();
        if n.scale() > 8 {
            n.round_dp(8)
        } else {
            n
        }
    }
}

fn ucum_unit(u: &str) -> String {
    match calendar_unit(u) {
        Some("week") => "wk".into(),
        Some("day") => "d".into(),
        Some("hour") => "h".into(),
        Some("minute") => "min".into(),
        Some("second") => "s".into(),
        Some("millisecond") => "ms".into(),
        Some("year") => "a".into(),
        Some("month") => "mo".into(),
        _ => u.to_string(),
    }
}

pub fn date_add(d: &DT, q: Decimal, unit: &str) -> Option<DT> {
    let cal = calendar_unit(unit).or_else(|| ucum_to_calendar(unit))?;
    // UCUM 'a' and 'mo' are not calendar units for arithmetic
    if matches!(unit, "a" | "mo") {
        return None;
    }
    let mut r = d.clone();
    let n = q.trunc().to_i64()?;
    match cal {
        "year" => r.year += n as i32,
        "month" => {
            if r.month.is_some() {
                let total = r.year as i64 * 12 + (r.month.unwrap() as i64 - 1) + n;
                r.year = total.div_euclid(12) as i32;
                r.month = Some((total.rem_euclid(12) + 1) as u32);
            } else {
                r.year += (n / 12) as i32;
            }
        }
        "week" | "day" => {
            let days = if cal == "week" { n * 7 } else { n };
            if r.day.is_some() {
                add_days(&mut r, days);
            } else if r.month.is_some() {
                // month precision: convert days to months approx (truncate)
                let months = days / 30;
                let total = r.year as i64 * 12 + (r.month.unwrap() as i64 - 1) + months;
                r.year = total.div_euclid(12) as i32;
                r.month = Some((total.rem_euclid(12) + 1) as u32);
            } else {
                r.year += (days / 365) as i32;
            }
        }
        "hour" | "minute" | "second" | "millisecond" => {
            let ms: i64 = match cal {
                "hour" => n * 3_600_000,
                "minute" => n * 60_000,
                "second" => n * 1000,
                _ => n,
            };
            if r.kind == DTKind::Date || r.hour.is_none() {
                if r.kind == DTKind::Time {
                    return None;
                }
                let days = ms / 86_400_000;
                if r.day.is_some() {
                    add_days(&mut r, days);
                }
                return Some(r);
            }
            let cur_ms = r.hour.unwrap_or(0) as i64 * 3_600_000
                + r.minute.unwrap_or(0) as i64 * 60_000
                + r.second.unwrap_or(0) as i64 * 1000
                + r.frac
                    .as_ref()
                    .map(|f| {
                        format!("{:0<3}", &f[..f.len().min(3)])
                            .parse::<i64>()
                            .unwrap_or(0)
                    })
                    .unwrap_or(0);
            let total = cur_ms + ms;
            let day_shift = total.div_euclid(86_400_000);
            let rem = total.rem_euclid(86_400_000);
            r.hour = Some((rem / 3_600_000) as u32);
            if r.minute.is_some() || matches!(cal, "minute" | "second" | "millisecond") {
                r.minute = Some(((rem % 3_600_000) / 60_000) as u32);
            }
            if r.second.is_some() || matches!(cal, "second" | "millisecond") {
                r.second = Some(((rem % 60_000) / 1000) as u32);
            }
            if r.frac.is_some() || cal == "millisecond" {
                r.frac = Some(format!("{:03}", rem % 1000));
            }
            if r.kind != DTKind::Time && day_shift != 0 {
                add_days(&mut r, day_shift);
            }
        }
        _ => return None,
    }
    // clamp day for month/year arithmetic
    if let (Some(m), Some(dd)) = (r.month, r.day) {
        let dim = days_in_month(r.year, m);
        if dd > dim {
            r.day = Some(dim);
        }
    }
    Some(r)
}

fn add_days(r: &mut DT, mut days: i64) {
    let (mut y, mut m, mut d) = (r.year, r.month.unwrap_or(1), r.day.unwrap_or(1) as i64);
    d += days;
    days = 0;
    let _ = days;
    while d < 1 {
        m = if m == 1 {
            y -= 1;
            12
        } else {
            m - 1
        };
        d += days_in_month(y, m) as i64;
    }
    while d > days_in_month(y, m) as i64 {
        d -= days_in_month(y, m) as i64;
        m = if m == 12 {
            y += 1;
            1
        } else {
            m + 1
        };
    }
    r.year = y;
    r.month = Some(m);
    r.day = Some(d as u32);
}

fn check_args(name: &str, args: &[Expr], min: usize, max: usize) -> R<()> {
    if args.len() < min || args.len() > max {
        return err(format!(
            "Function {name} takes {} arguments but {} were given",
            if min == max {
                min.to_string()
            } else {
                format!("{min}-{max}")
            },
            args.len()
        ));
    }
    Ok(())
}

fn str_arg(
    args: &[Expr],
    i: usize,
    input: &Collection,
    env: &Env,
    f: &mut Frame,
) -> R<Option<String>> {
    let c = eval(&args[i], input, env, f)?;
    Ok(single(&c, "argument")?.and_then(|v| v.as_str()))
}

fn int_arg(
    args: &[Expr],
    i: usize,
    input: &Collection,
    env: &Env,
    f: &mut Frame,
) -> R<Option<i64>> {
    let c = eval(&args[i], input, env, f)?;
    match single(&c, "argument")? {
        None => Ok(None),
        Some(v) => match v.as_int() {
            Some(i) => Ok(Some(i)),
            None => err("Argument must be an integer"),
        },
    }
}

fn base_str(b: &Collection, name: &str) -> R<Option<String>> {
    match single(b, name)? {
        None => Ok(None),
        Some(v) => match v.to_system() {
            Some(Value::Str(s)) => Ok(Some(s)),
            Some(other) => {
                if matches!(other, Value::Node(_) | Value::Obj(_)) {
                    err(format!("Function {name} requires a string input"))
                } else {
                    err(format!(
                        "Function {name} requires a string input but found {}",
                        other.type_name()
                    ))
                }
            }
            None => Ok(None),
        },
    }
}

fn iterate<Fn_>(b: &Collection, arg: &Expr, env: &Env, f: &mut Frame, mut cb: Fn_) -> R<()>
where
    Fn_: FnMut(usize, &Value, Collection) -> R<bool>,
{
    let saved = (f.this.take(), f.index.take());
    for (i, v) in b.iter().enumerate() {
        f.this = Some(v.clone());
        f.index = Some(i);
        let r = eval_scoped(arg, &vec![v.clone()], env, f);
        let r = match r {
            Ok(r) => r,
            Err(e) => {
                f.this = saved.0;
                f.index = saved.1;
                return Err(e);
            }
        };
        if !cb(i, v, r)? {
            break;
        }
    }
    f.this = saved.0;
    f.index = saved.1;
    Ok(())
}

fn regex_for(pat: &str, full: bool) -> R<regex::Regex> {
    thread_local! {
        static CACHE: RefCell<HashMap<(String, bool), regex::Regex>> = RefCell::new(HashMap::new());
    }
    if let Some(r) = CACHE.with(|c| c.borrow().get(&(pat.to_string(), full)).cloned()) {
        return Ok(r);
    }
    let p = if full {
        format!("(?s)^(?:{pat})$")
    } else {
        format!("(?s){pat}")
    };
    let r = regex::Regex::new(&p)
        .map_err(|e| EvalError(format!("Invalid regular expression '{pat}': {e}")))?;
    CACHE.with(|c| c.borrow_mut().insert((pat.to_string(), full), r.clone()));
    Ok(r)
}

fn children_of(v: &Value) -> Collection {
    match v {
        Value::Node(n) => n
            .node()
            .children
            .iter()
            .map(|&c| {
                Value::Node(NodeRef {
                    tree: n.tree.clone(),
                    id: c,
                })
            })
            .collect(),
        _ => vec![],
    }
}

fn convert_to_bool(v: &Value) -> Option<bool> {
    match v.to_system()? {
        Value::Bool(b) => Some(b),
        Value::Int(i) | Value::Long(i) => match i {
            1 => Some(true),
            0 => Some(false),
            _ => None,
        },
        Value::Dec(d) => {
            if d == Decimal::ONE {
                Some(true)
            } else if d.is_zero() {
                Some(false)
            } else {
                None
            }
        }
        Value::Str(s) => match s.to_lowercase().as_str() {
            "true" | "t" | "yes" | "y" | "1" | "1.0" => Some(true),
            "false" | "f" | "no" | "n" | "0" | "0.0" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

fn convert_to_int(v: &Value) -> Option<i64> {
    match v.to_system()? {
        Value::Int(i) => Some(i),
        Value::Long(i) => Some(i),
        Value::Bool(b) => Some(b as i64),
        Value::Str(s) => {
            let t = s.strip_prefix('+').unwrap_or(&s);
            if t.strip_prefix('-')
                .unwrap_or(t)
                .bytes()
                .all(|b| b.is_ascii_digit())
                && !t.is_empty()
            {
                t.parse()
                    .ok()
                    .filter(|i: &i64| *i >= i32::MIN as i64 && *i <= i32::MAX as i64)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn convert_to_dec(v: &Value) -> Option<Decimal> {
    match v.to_system()? {
        Value::Int(i) | Value::Long(i) => Some(Decimal::from(i)),
        Value::Dec(d) => Some(d),
        Value::Bool(b) => Some(if b { Decimal::ONE } else { Decimal::ZERO }),
        Value::Str(s) => {
            let t = s.trim();
            let ok = {
                let u = t.strip_prefix(['+', '-']).unwrap_or(t);
                let (a, b) = u.split_once('.').unwrap_or((u, "0"));
                !a.is_empty()
                    && a.bytes().all(|c| c.is_ascii_digit())
                    && !b.is_empty()
                    && b.bytes().all(|c| c.is_ascii_digit())
            };
            if ok {
                Decimal::from_str(t).ok()
            } else {
                None
            }
        }
        _ => None,
    }
}

fn convert_to_quantity(v: &Value) -> Option<Value> {
    match v.to_system()? {
        Value::Quantity(d, u) => Some(Value::Quantity(d, u)),
        Value::Int(i) | Value::Long(i) => Some(Value::Quantity(Decimal::from(i), "1".into())),
        Value::Dec(d) => Some(Value::Quantity(d, "1".into())),
        Value::Bool(b) => Some(Value::Quantity(
            if b { Decimal::ONE } else { Decimal::ZERO },
            "1".into(),
        )),
        Value::Str(s) => {
            let s = s.trim();
            let (num, rest) = match s.find([' ', '\'']) {
                Some(i) => (&s[..i], s[i..].trim()),
                None => (s, ""),
            };
            let d = convert_to_dec(&Value::Str(num.to_string()))?;
            if rest.is_empty() {
                return Some(Value::Quantity(d, "1".into()));
            }
            if rest.starts_with('\'') && rest.ends_with('\'') && rest.len() >= 2 {
                return Some(Value::Quantity(d, rest[1..rest.len() - 1].to_string()));
            }
            calendar_unit(rest).map(|c| Value::Quantity(d, c.to_string()))
        }
        _ => None,
    }
}

fn convert_to_string(v: &Value) -> Option<String> {
    value_to_string(v)
}

fn convert_to_date(v: &Value) -> Option<DT> {
    match v.to_system()? {
        Value::Date(d) => Some(d),
        Value::DateTime(d) => {
            let mut d = d.clone();
            d.kind = DTKind::Date;
            d.hour = None;
            d.minute = None;
            d.second = None;
            d.frac = None;
            d.tz = None;
            Some(d)
        }
        Value::Str(s) => DT::parse_date(&s)
            .or_else(|| convert_to_date(&Value::DateTime(DT::parse_datetime(&s)?))),
        _ => None,
    }
}

fn convert_to_datetime(v: &Value) -> Option<DT> {
    match v.to_system()? {
        Value::DateTime(d) => Some(d),
        Value::Date(d) => {
            let mut d = d.clone();
            d.kind = DTKind::DateTime;
            Some(d)
        }
        Value::Str(s) => DT::parse_datetime(&s),
        _ => None,
    }
}

fn convert_to_time(v: &Value) -> Option<DT> {
    match v.to_system()? {
        Value::Time(d) => Some(d),
        Value::Str(s) => DT::parse_time(&s),
        _ => None,
    }
}

fn dec_precision(d: &Decimal) -> u32 {
    d.scale()
}

fn boundary_dec(d: Decimal, precision: Option<i64>, high: bool) -> Option<Decimal> {
    let p = precision.unwrap_or(8);
    if !(0..=28).contains(&p) {
        return None;
    }
    let p = p as u32;
    if d.is_sign_negative() && !d.is_zero() {
        let mut r = boundary_pos(d.abs(), p, !high)?;
        r.set_sign_negative(true);
        return Some(r);
    }
    boundary_pos(d.abs(), p, high)
}

fn boundary_pos(d: Decimal, p: u32, high: bool) -> Option<Decimal> {
    let half = Decimal::new(5, d.scale() + 1);
    let mut r = if high {
        (d + half).round_dp_with_strategy(p, RoundingStrategy::MidpointAwayFromZero)
    } else {
        (d - half).round_dp_with_strategy(p, RoundingStrategy::ToZero)
    };
    r.rescale(p);
    Some(r)
}

fn boundary_dt(d: &DT, precision: Option<i64>, high: bool) -> Option<DT> {
    let mut r = d.clone();
    let p = precision.unwrap_or(match d.kind {
        DTKind::Date => 8,
        DTKind::DateTime => 17,
        DTKind::Time => 9,
    });
    match d.kind {
        DTKind::Date => {
            if p >= 6 && r.month.is_none() {
                r.month = Some(if high { 12 } else { 1 });
            }
            if p >= 8 && r.day.is_none() {
                r.day = Some(if high {
                    days_in_month(r.year, r.month.unwrap())
                } else {
                    1
                });
            }
            if p < 6 {
                r.month = None;
                r.day = None;
            } else if p < 8 {
                r.day = None;
            }
        }
        DTKind::DateTime => {
            if r.month.is_none() {
                r.month = Some(if high { 12 } else { 1 });
            }
            if r.day.is_none() {
                r.day = Some(if high {
                    days_in_month(r.year, r.month.unwrap())
                } else {
                    1
                });
            }
            if r.hour.is_none() {
                r.hour = Some(if high { 23 } else { 0 });
            }
            if r.minute.is_none() {
                r.minute = Some(if high { 59 } else { 0 });
            }
            if r.second.is_none() {
                r.second = Some(if high { 59 } else { 0 });
            }
            if r.frac.is_none() {
                r.frac = Some(if high { "999".into() } else { "000".into() });
            }
            if r.tz.is_none() {
                r.tz = Some(if high { -12 * 60 } else { 14 * 60 });
            }
            match p {
                4 => {
                    r.month = None;
                    r.day = None;
                    r.hour = None;
                    r.minute = None;
                    r.second = None;
                    r.frac = None;
                    r.tz = None;
                }
                6 => {
                    r.day = None;
                    r.hour = None;
                    r.minute = None;
                    r.second = None;
                    r.frac = None;
                    r.tz = None;
                }
                8 => {
                    r.hour = None;
                    r.minute = None;
                    r.second = None;
                    r.frac = None;
                    r.tz = None;
                }
                10 => {
                    r.minute = None;
                    r.second = None;
                    r.frac = None;
                }
                12 => {
                    r.second = None;
                    r.frac = None;
                }
                14 => r.frac = None,
                17 => {}
                _ => return None,
            }
        }
        DTKind::Time => {
            if r.minute.is_none() {
                r.minute = Some(if high { 59 } else { 0 });
            }
            if r.second.is_none() {
                r.second = Some(if high { 59 } else { 0 });
            }
            if r.frac.is_none() {
                r.frac = Some(if high { "999".into() } else { "000".into() });
            }
            match p {
                2 => {
                    r.minute = None;
                    r.second = None;
                    r.frac = None;
                }
                4 => {
                    r.second = None;
                    r.frac = None;
                }
                6 => r.frac = None,
                9 => {}
                _ => return None,
            }
        }
    }
    Some(r)
}

fn dt_precision(d: &DT) -> i64 {
    match d.kind {
        DTKind::Time => {
            2 + d.minute.map(|_| 2).unwrap_or(0)
                + d.second.map(|_| 2).unwrap_or(0)
                + d.frac.as_ref().map(|_| 3).unwrap_or(0)
        }
        _ => {
            4 + d.month.map(|_| 2).unwrap_or(0)
                + d.day.map(|_| 2).unwrap_or(0)
                + d.hour.map(|_| 2).unwrap_or(0)
                + d.minute.map(|_| 2).unwrap_or(0)
                + d.second.map(|_| 2).unwrap_or(0)
                + d.frac.as_ref().map(|_| 3).unwrap_or(0)
        }
    }
}

fn json_unescape(s: &str) -> String {
    let mut o = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\\' {
            o.push(c);
            continue;
        }
        match it.next() {
            Some('n') => o.push('\n'),
            Some('t') => o.push('\t'),
            Some('r') => o.push('\r'),
            Some('b') => o.push('\u{8}'),
            Some('f') => o.push('\u{c}'),
            Some('u') => {
                let hex: String = (0..4).filter_map(|_| it.next()).collect();
                if let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    o.push(ch);
                }
            }
            Some(other) => o.push(other),
            None => o.push('\\'),
        }
    }
    o
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
fn html_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn type_info(v: &Value) -> Value {
    let tn = v.type_name();
    let (ns, n) = tn.split_once('.').unwrap_or(("System", &tn));
    Value::Obj(std::sync::Arc::new(vec![
        ("namespace".into(), Value::Str(ns.into())),
        ("name".into(), Value::Str(n.into())),
    ]))
}

fn func(
    name: &str,
    b: &Collection,
    args: &[Expr],
    input: &Collection,
    env: &Env,
    f: &mut Frame,
) -> R<Collection> {
    // argument evaluation context: the function's input collection
    let ctx_in = input;
    match name {
        // ---------------------------------------------------- existence
        "empty" => {
            check_args(name, args, 0, 0)?;
            Ok(bool_c(b.is_empty()))
        }
        "exists" => {
            check_args(name, args, 0, 1)?;
            if args.is_empty() {
                return Ok(bool_c(!b.is_empty()));
            }
            let mut found = false;
            iterate(b, &args[0], env, f, |_, _, r| {
                if to_bool(&r)? == Some(true) {
                    found = true;
                    return Ok(false);
                }
                Ok(true)
            })?;
            Ok(bool_c(found))
        }
        "all" => {
            check_args(name, args, 1, 1)?;
            let mut all = true;
            iterate(b, &args[0], env, f, |_, _, r| {
                if to_bool(&r)? != Some(true) {
                    all = false;
                    return Ok(false);
                }
                Ok(true)
            })?;
            Ok(bool_c(all))
        }
        "allTrue" | "anyTrue" | "allFalse" | "anyFalse" => {
            check_args(name, args, 0, 0)?;
            let bools: Vec<Option<bool>> = b.iter().map(|v| v.as_bool()).collect();
            if bools.iter().any(|x| x.is_none()) {
                return err(format!("{name}() requires a collection of booleans"));
            }
            Ok(bool_c(match name {
                "allTrue" => bools.iter().all(|x| *x == Some(true)),
                "anyTrue" => bools.contains(&Some(true)),
                "allFalse" => bools.iter().all(|x| *x == Some(false)),
                _ => bools.contains(&Some(false)),
            }))
        }
        "subsetOf" | "supersetOf" => {
            check_args(name, args, 1, 1)?;
            let other = eval_scoped(&args[0], ctx_in, env, f)?;
            let (sub, sup) = if name == "subsetOf" {
                (b, &other)
            } else {
                (&other, b)
            };
            Ok(bool_c(sub.iter().all(|x| {
                sup.iter().any(|y| equals(x, y).unwrap_or(false))
            })))
        }
        "count" => {
            check_args(name, args, 0, 0)?;
            Ok(vec![Value::Int(b.len() as i64)])
        }
        "distinct" => {
            check_args(name, args, 0, 0)?;
            Ok(dedupe(b.clone()))
        }
        "isDistinct" => {
            check_args(name, args, 0, 0)?;
            Ok(bool_c(dedupe(b.clone()).len() == b.len()))
        }
        // ---------------------------------------------------- filtering
        "where" => {
            check_args(name, args, 1, 1)?;
            let mut out = Vec::new();
            iterate(b, &args[0], env, f, |_, v, r| {
                if to_bool(&r)? == Some(true) {
                    out.push(v.clone());
                }
                Ok(true)
            })?;
            Ok(out)
        }
        "select" => {
            check_args(name, args, 1, 1)?;
            let mut out = Vec::new();
            iterate(b, &args[0], env, f, |_, _, r| {
                out.extend(r);
                Ok(true)
            })?;
            Ok(out)
        }
        "repeat" | "repeatAll" => {
            check_args(name, args, 1, 1)?;
            let mut out: Collection = Vec::new();
            let mut frontier = b.clone();
            let mut guard = 0;
            while !frontier.is_empty() && guard < 10000 {
                guard += 1;
                let mut next = Vec::new();
                iterate(&frontier, &args[0], env, f, |_, _, r| {
                    next.extend(r);
                    Ok(true)
                })?;
                let mut fresh = Vec::new();
                for v in next {
                    if name == "repeatAll" || !out.iter().any(|o| same_or_equal(o, &v)) {
                        out.push(v.clone());
                        fresh.push(v);
                    }
                }
                frontier = fresh;
                if name == "repeatAll" && guard > 1000 {
                    return err("repeatAll did not terminate");
                }
            }
            Ok(out)
        }
        "ofType" => {
            check_args(name, args, 1, 1)?;
            let ts = type_spec_from_expr(&args[0])
                .ok_or(EvalError("ofType requires a type name".into()))?;
            check_type_known(&ts, env)?;
            Ok(b.iter()
                .filter(|v| is_type_exact(v, &ts, env))
                .cloned()
                .collect())
        }
        "is" => {
            check_args(name, args, 1, 1)?;
            let ts =
                type_spec_from_expr(&args[0]).ok_or(EvalError("is requires a type name".into()))?;
            let Some(v) = single(b, "is")? else {
                return Ok(vec![]);
            };
            Ok(bool_c(is_type(v, &ts, env)))
        }
        "as" => {
            check_args(name, args, 1, 1)?;
            let ts =
                type_spec_from_expr(&args[0]).ok_or(EvalError("as requires a type name".into()))?;
            check_type_known(&ts, env)?;
            // R4 invariants apply as() to collections (e.g. descendants().as(canonical)), so it filters
            Ok(b.iter()
                .filter(|v| is_type_exact(v, &ts, env))
                .cloned()
                .collect())
        }
        "type" => {
            check_args(name, args, 0, 0)?;
            Ok(b.iter().map(type_info).collect())
        }
        // ---------------------------------------------------- subsetting
        "single" => {
            check_args(name, args, 0, 0)?;
            match b.len() {
                0 => Ok(vec![]),
                1 => Ok(b.clone()),
                _ => err("single() called on a collection with more than one item"),
            }
        }
        "first" => {
            check_args(name, args, 0, 0)?;
            Ok(b.first().cloned().into_iter().collect())
        }
        "last" => {
            check_args(name, args, 0, 0)?;
            Ok(b.last().cloned().into_iter().collect())
        }
        "tail" => {
            check_args(name, args, 0, 0)?;
            Ok(b.iter().skip(1).cloned().collect())
        }
        "skip" | "take" => {
            check_args(name, args, 1, 1)?;
            let Some(n) = int_arg(args, 0, ctx_in, env, f)? else {
                return Ok(vec![]);
            };
            let n = n.max(0) as usize;
            Ok(if name == "skip" {
                b.iter().skip(n).cloned().collect()
            } else {
                b.iter().take(n).cloned().collect()
            })
        }
        "intersect" => {
            check_args(name, args, 1, 1)?;
            let other = eval_scoped(&args[0], ctx_in, env, f)?;
            Ok(dedupe(
                b.iter()
                    .filter(|x| other.iter().any(|y| same_or_equal(x, y)))
                    .cloned()
                    .collect(),
            ))
        }
        "exclude" => {
            check_args(name, args, 1, 1)?;
            let other = eval_scoped(&args[0], ctx_in, env, f)?;
            Ok(b.iter()
                .filter(|x| !other.iter().any(|y| same_or_equal(x, y)))
                .cloned()
                .collect())
        }
        "union" => {
            check_args(name, args, 1, 1)?;
            let mut c = b.clone();
            c.extend(eval_scoped(&args[0], ctx_in, env, f)?);
            Ok(dedupe(c))
        }
        "combine" => {
            check_args(name, args, 1, 1)?;
            let mut c = b.clone();
            c.extend(eval_scoped(&args[0], ctx_in, env, f)?);
            Ok(c)
        }
        // ---------------------------------------------------- conversion
        "iif" => {
            check_args(name, args, 2, 3)?;
            if b.len() > 1 {
                return err("iif() requires an input collection of at most one item");
            }
            let saved = f.this.clone();
            if b.len() == 1 {
                f.this = Some(b[0].clone());
            }
            let cin = if b.len() == 1 {
                b.clone()
            } else {
                ctx_in.clone()
            };
            let c = eval_scoped(&args[0], &cin, env, f)?;
            let cond = match c.len() {
                0 => None,
                1 => match c[0].to_system() {
                    Some(Value::Bool(x)) => Some(x),
                    _ => {
                        f.this = saved;
                        return err("iif() criterion must be a boolean");
                    }
                },
                _ => {
                    f.this = saved;
                    return err("iif() criterion must be a single boolean");
                }
            };
            let r = if cond == Some(true) {
                eval_scoped(&args[1], &cin, env, f)
            } else if args.len() == 3 {
                eval_scoped(&args[2], &cin, env, f)
            } else {
                Ok(vec![])
            };
            f.this = saved;
            r
        }
        "toBoolean" | "convertsToBoolean" => {
            conv(name, b, args, |v| convert_to_bool(v).map(Value::Bool))
        }
        "toInteger" | "convertsToInteger" => {
            conv(name, b, args, |v| convert_to_int(v).map(Value::Int))
        }
        "toLong" | "convertsToLong" => conv(name, b, args, |v| convert_to_int(v).map(Value::Long)),
        "toDecimal" | "convertsToDecimal" => {
            conv(name, b, args, |v| convert_to_dec(v).map(Value::Dec))
        }
        "toString" | "convertsToString" => {
            conv(name, b, args, |v| convert_to_string(v).map(Value::Str))
        }
        "toDate" | "convertsToDate" => conv(name, b, args, |v| convert_to_date(v).map(Value::Date)),
        "toDateTime" | "convertsToDateTime" => conv(name, b, args, |v| {
            convert_to_datetime(v).map(Value::DateTime)
        }),
        "toTime" | "convertsToTime" => conv(name, b, args, |v| convert_to_time(v).map(Value::Time)),
        "toQuantity" | "convertsToQuantity" => {
            check_args(name, args, 0, 1)?;
            let unit = if args.len() == 1 {
                str_arg(args, 0, ctx_in, env, f)?
            } else {
                None
            };
            let Some(v) = single(b, name)? else {
                return Ok(vec![]);
            };
            let q = convert_to_quantity(v);
            let q = match (q, unit) {
                (Some(Value::Quantity(d, u)), Some(target)) => {
                    if u == target {
                        Some(Value::Quantity(d, u))
                    } else {
                        let (u2, t2) = (ucum_unit(&u), ucum_unit(&target));
                        match (crate::ucum::canonical(&u2), crate::ucum::canonical(&t2)) {
                            (Some((k1, f1)), Some((k2, f2))) if k1 == k2 => {
                                Some(Value::Quantity((d * f1 / f2).normalize(), target))
                            }
                            _ => None,
                        }
                    }
                }
                (q, _) => q,
            };
            if name == "convertsToQuantity" {
                Ok(bool_c(q.is_some()))
            } else {
                Ok(q.into_iter().collect())
            }
        }
        // ---------------------------------------------------- strings
        "indexOf" | "lastIndexOf" => {
            check_args(name, args, 1, 1)?;
            let Some(s) = base_str(b, name)? else {
                return Ok(vec![]);
            };
            let Some(sub) = str_arg(args, 0, ctx_in, env, f)? else {
                return Ok(vec![]);
            };
            let r = if name == "indexOf" {
                s.find(&sub)
            } else {
                s.rfind(&sub)
            };
            Ok(vec![Value::Int(
                r.map(|i| s[..i].chars().count() as i64).unwrap_or(-1),
            )])
        }
        "substring" => {
            check_args(name, args, 1, 2)?;
            let Some(s) = base_str(b, name)? else {
                return Ok(vec![]);
            };
            let Some(start) = int_arg(args, 0, ctx_in, env, f)? else {
                return Ok(vec![]);
            };
            let chars: Vec<char> = s.chars().collect();
            if start < 0 || start as usize >= chars.len() {
                return Ok(vec![]);
            }
            let len = if args.len() == 2 {
                int_arg(args, 1, ctx_in, env, f)?
            } else {
                None
            };
            let end = match len {
                Some(l) => ((start + l.max(0)) as usize).min(chars.len()),
                None if args.len() == 2 => chars.len(),
                None => chars.len(),
            };
            Ok(vec![Value::Str(
                chars[start as usize..end].iter().collect(),
            )])
        }
        "startsWith" | "endsWith" | "contains" => {
            check_args(name, args, 1, 1)?;
            let Some(s) = base_str(b, name)? else {
                return Ok(vec![]);
            };
            let Some(sub) = str_arg(args, 0, ctx_in, env, f)? else {
                return Ok(vec![]);
            };
            Ok(bool_c(match name {
                "startsWith" => s.starts_with(&sub),
                "endsWith" => s.ends_with(&sub),
                _ => s.contains(&sub),
            }))
        }
        "upper" | "lower" | "trim" | "length" | "toChars" => {
            check_args(name, args, 0, 0)?;
            let Some(s) = base_str(b, name)? else {
                return Ok(vec![]);
            };
            Ok(match name {
                "upper" => vec![Value::Str(s.to_uppercase())],
                "lower" => vec![Value::Str(s.to_lowercase())],
                "trim" => vec![Value::Str(s.trim().to_string())],
                "length" => vec![Value::Int(s.chars().count() as i64)],
                _ => s.chars().map(|c| Value::Str(c.to_string())).collect(),
            })
        }
        "replace" => {
            check_args(name, args, 2, 2)?;
            let Some(s) = base_str(b, name)? else {
                return Ok(vec![]);
            };
            let (Some(p), Some(r)) = (
                str_arg(args, 0, ctx_in, env, f)?,
                str_arg(args, 1, ctx_in, env, f)?,
            ) else {
                return Ok(vec![]);
            };
            if p.is_empty() {
                // insert r between every character
                let mut o = r.clone();
                for c in s.chars() {
                    o.push(c);
                    o.push_str(&r);
                }
                return Ok(vec![Value::Str(o)]);
            }
            Ok(vec![Value::Str(s.replace(&p, &r))])
        }
        "matches" | "matchesFull" => {
            check_args(name, args, 1, 1)?;
            let Some(s) = base_str(b, name)? else {
                return Ok(vec![]);
            };
            let Some(p) = str_arg(args, 0, ctx_in, env, f)? else {
                return Ok(vec![]);
            };
            let re = regex_for(&p, name == "matchesFull")?;
            Ok(bool_c(re.is_match(&s)))
        }
        "replaceMatches" => {
            check_args(name, args, 2, 2)?;
            let Some(s) = base_str(b, name)? else {
                return Ok(vec![]);
            };
            let (Some(p), Some(r)) = (
                str_arg(args, 0, ctx_in, env, f)?,
                str_arg(args, 1, ctx_in, env, f)?,
            ) else {
                return Ok(vec![]);
            };
            if p.is_empty() {
                return Ok(vec![Value::Str(s)]);
            }
            let re = regex_for(&p, false)?;
            // Java-style $1 → ${1}
            let rr = regex::Regex::new(r"\$(\d+)")
                .unwrap()
                .replace_all(&r, "$${$1}")
                .to_string();
            Ok(vec![Value::Str(
                re.replace_all(&s, rr.as_str()).to_string(),
            )])
        }
        "split" => {
            check_args(name, args, 1, 1)?;
            let Some(s) = base_str(b, name)? else {
                return Ok(vec![]);
            };
            let Some(sep) = str_arg(args, 0, ctx_in, env, f)? else {
                return Ok(vec![]);
            };
            if sep.is_empty() {
                return Ok(s.chars().map(|c| Value::Str(c.to_string())).collect());
            }
            Ok(s.split(sep.as_str())
                .map(|p| Value::Str(p.to_string()))
                .collect())
        }
        "join" => {
            check_args(name, args, 0, 1)?;
            let sep = if args.len() == 1 {
                str_arg(args, 0, ctx_in, env, f)?.unwrap_or_default()
            } else {
                String::new()
            };
            if b.is_empty() {
                return Ok(vec![]);
            }
            let parts: Vec<String> = b.iter().filter_map(|v| v.as_str()).collect();
            Ok(vec![Value::Str(parts.join(&sep))])
        }
        "encode" | "decode" => {
            check_args(name, args, 1, 1)?;
            let Some(s) = base_str(b, name)? else {
                return Ok(vec![]);
            };
            let Some(fmt) = str_arg(args, 0, ctx_in, env, f)? else {
                return Ok(vec![]);
            };
            let std_ = base64::engine::general_purpose::STANDARD;
            let url = base64::engine::general_purpose::URL_SAFE;
            let r = if name == "encode" {
                match fmt.as_str() {
                    "base64" => Some(std_.encode(s.as_bytes())),
                    "urlbase64" => Some(url.encode(s.as_bytes())),
                    "hex" => Some(s.bytes().map(|b| format!("{b:02x}")).collect()),
                    _ => None,
                }
            } else {
                match fmt.as_str() {
                    "base64" => std_
                        .decode(s.as_bytes())
                        .ok()
                        .and_then(|b| String::from_utf8(b).ok()),
                    "urlbase64" => url
                        .decode(s.as_bytes())
                        .ok()
                        .and_then(|b| String::from_utf8(b).ok()),
                    "hex" => (0..s.len())
                        .step_by(2)
                        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
                        .collect::<Option<Vec<u8>>>()
                        .and_then(|b| String::from_utf8(b).ok()),
                    _ => None,
                }
            };
            Ok(r.map(Value::Str).into_iter().collect())
        }
        "escape" | "unescape" => {
            check_args(name, args, 1, 1)?;
            let Some(s) = base_str(b, name)? else {
                return Ok(vec![]);
            };
            let Some(fmt) = str_arg(args, 0, ctx_in, env, f)? else {
                return Ok(vec![]);
            };
            let r = match (name, fmt.as_str()) {
                ("escape", "html") => Some(html_escape(&s)),
                ("unescape", "html") => Some(html_unescape(&s)),
                ("escape", "json") => {
                    let mut o = String::new();
                    crate::json::write_json_string(&mut o, &s);
                    Some(o[1..o.len() - 1].to_string())
                }
                ("unescape", "json") => Some(json_unescape(&s)),
                _ => None,
            };
            Ok(r.map(Value::Str).into_iter().collect())
        }
        // ---------------------------------------------------- math
        "abs" | "ceiling" | "floor" | "exp" | "ln" | "sqrt" | "truncate" => {
            check_args(name, args, 0, 0)?;
            let Some(v) = single(b, name)? else {
                return Ok(vec![]);
            };
            let v = v.to_system().unwrap_or(Value::Bool(false));
            Ok(match (name, &v) {
                ("abs", Value::Int(i)) => vec![Value::Int(i.abs())],
                ("abs", Value::Long(i)) => vec![Value::Long(i.abs())],
                ("abs", Value::Dec(d)) => vec![Value::Dec(d.abs())],
                ("abs", Value::Quantity(d, u)) => vec![Value::Quantity(d.abs(), u.clone())],
                ("ceiling", Value::Int(_) | Value::Long(_)) => {
                    vec![Value::Int(v.as_int().unwrap())]
                }
                ("ceiling", Value::Dec(d)) => vec![Value::Int(d.ceil().to_i64().unwrap_or(0))],
                ("floor", Value::Int(_) | Value::Long(_)) => vec![Value::Int(v.as_int().unwrap())],
                ("floor", Value::Dec(d)) => vec![Value::Int(d.floor().to_i64().unwrap_or(0))],
                ("truncate", Value::Int(_) | Value::Long(_)) => {
                    vec![Value::Int(v.as_int().unwrap())]
                }
                ("truncate", Value::Dec(d)) => vec![Value::Int(d.trunc().to_i64().unwrap_or(0))],
                ("exp" | "ln" | "sqrt", Value::Int(_) | Value::Long(_) | Value::Dec(_)) => {
                    let x = dec_of(&v).unwrap().to_f64().unwrap_or(0.0);
                    let r = match name {
                        "exp" => x.exp(),
                        "ln" => x.ln(),
                        _ => x.sqrt(),
                    };
                    if r.is_finite() {
                        Decimal::from_f64(r)
                            .map(|d| vec![Value::Dec(d.round_dp(8).normalize())])
                            .unwrap_or_default()
                    } else {
                        vec![]
                    }
                }
                _ => return err(format!("Function {name} requires a number")),
            })
        }
        "log" | "power" => {
            check_args(name, args, 1, 1)?;
            let Some(v) = single(b, name)? else {
                return Ok(vec![]);
            };
            let a = eval_scoped(&args[0], ctx_in, env, f)?;
            let Some(y) = single(&a, name)? else {
                return Ok(vec![]);
            };
            let (Some(xs), Some(ys)) = (v.to_system(), y.to_system()) else {
                return Ok(vec![]);
            };
            if name == "power" {
                if let (Value::Int(i), Value::Int(j)) = (&xs, &ys) {
                    if *j >= 0 {
                        return Ok(i
                            .checked_pow(*j as u32)
                            .map(|r| vec![Value::Int(r)])
                            .unwrap_or_default());
                    }
                }
            }
            let (Some(x), Some(yv)) = (dec_of(&xs), dec_of(&ys)) else {
                return err(format!("Function {name} requires numbers"));
            };
            let (x, yv) = (x.to_f64().unwrap_or(0.0), yv.to_f64().unwrap_or(0.0));
            let r = if name == "log" {
                x.ln() / yv.ln()
            } else {
                x.powf(yv)
            };
            Ok(if r.is_finite() {
                Decimal::from_f64(r)
                    .map(|d| vec![Value::Dec(d.round_dp(8).normalize())])
                    .unwrap_or_default()
            } else {
                vec![]
            })
        }
        "round" => {
            check_args(name, args, 0, 1)?;
            let Some(v) = single(b, name)? else {
                return Ok(vec![]);
            };
            let p = if args.len() == 1 {
                int_arg(args, 0, ctx_in, env, f)?.unwrap_or(0)
            } else {
                0
            };
            if !(0..=28).contains(&p) {
                return Ok(vec![]);
            }
            match v.to_system() {
                Some(Value::Int(i)) => Ok(vec![Value::Int(i)]),
                Some(Value::Dec(d)) => Ok(vec![Value::Dec(
                    d.round_dp_with_strategy(p as u32, RoundingStrategy::MidpointAwayFromZero),
                )]),
                _ => err("round() requires a number"),
            }
        }
        // ---------------------------------------------------- tree navigation
        "children" => {
            check_args(name, args, 0, 0)?;
            Ok(b.iter().flat_map(children_of).collect())
        }
        "descendants" => {
            check_args(name, args, 0, 0)?;
            let mut out = Vec::new();
            let mut stack: Vec<Value> = b
                .iter()
                .rev()
                .flat_map(|v| children_of(v).into_iter().rev())
                .collect();
            while let Some(v) = stack.pop() {
                let kids = children_of(&v);
                out.push(v);
                stack.extend(kids.into_iter().rev());
            }
            Ok(out)
        }
        // ---------------------------------------------------- utility
        "trace" => {
            check_args(name, args, 1, 2)?;
            let label = str_arg(args, 0, ctx_in, env, f)?.unwrap_or_default();
            let shown = if args.len() == 2 {
                let mut out = Vec::new();
                iterate(b, &args[1], env, f, |_, _, r| {
                    out.extend(r);
                    Ok(true)
                })?;
                out
            } else {
                b.clone()
            };
            env.trace.borrow_mut().push((
                label,
                shown
                    .iter()
                    .map(|v| value_to_string(v).unwrap_or_else(|| v.type_name()))
                    .collect::<Vec<_>>()
                    .join(", "),
            ));
            Ok(b.clone())
        }
        "now" => Ok(vec![Value::DateTime(env.now.clone())]),
        "today" => {
            let mut d = env.now.clone();
            d.kind = DTKind::Date;
            d.hour = None;
            d.minute = None;
            d.second = None;
            d.frac = None;
            d.tz = None;
            Ok(vec![Value::Date(d)])
        }
        "timeOfDay" => {
            let mut d = env.now.clone();
            d.kind = DTKind::Time;
            d.year = 0;
            d.month = None;
            d.day = None;
            d.tz = None;
            Ok(vec![Value::Time(d)])
        }
        "not" => {
            check_args(name, args, 0, 0)?;
            Ok(opt_bool(to_bool(b)?.map(|x| !x)))
        }
        "aggregate" => {
            check_args(name, args, 1, 2)?;
            let mut total = if args.len() == 2 {
                eval_scoped(&args[1], ctx_in, env, f)?
            } else {
                vec![]
            };
            let saved = (f.this.take(), f.index.take(), f.total.take());
            for (i, v) in b.iter().enumerate() {
                f.this = Some(v.clone());
                f.index = Some(i);
                f.total = Some(total.clone());
                match eval_scoped(&args[0], &vec![v.clone()], env, f) {
                    Ok(r) => total = r,
                    Err(e) => {
                        f.this = saved.0;
                        f.index = saved.1;
                        f.total = saved.2;
                        return Err(e);
                    }
                }
            }
            f.this = saved.0;
            f.index = saved.1;
            f.total = saved.2;
            Ok(total)
        }
        "sort" => {
            type SortKeys = Vec<(Option<Value>, bool)>;
            let mut keyed: Vec<(SortKeys, Value)> = Vec::new();
            for v in b {
                let mut keys = Vec::new();
                for a in args {
                    let (e, desc) = match a {
                        Expr::Neg(inner) => (inner.as_ref(), true),
                        e => (e, false),
                    };
                    let saved = f.this.replace(v.clone());
                    let r = eval_scoped(e, &vec![v.clone()], env, f);
                    f.this = saved;
                    let r = r?;
                    keys.push((r.into_iter().next().and_then(|x| x.to_system()), desc));
                }
                if args.is_empty() {
                    keys.push((v.to_system(), false));
                }
                keyed.push((keys, v.clone()));
            }
            keyed.sort_by(|a, b| {
                for ((ka, desc), (kb, _)) in a.0.iter().zip(b.0.iter()) {
                    let o = match (ka, kb) {
                        (None, None) => Ordering::Equal,
                        (None, Some(_)) => Ordering::Less,
                        (Some(_), None) => Ordering::Greater,
                        (Some(x), Some(y)) => {
                            let o = compare(x, y).ok().flatten().unwrap_or(Ordering::Equal);
                            if *desc {
                                o.reverse()
                            } else {
                                o
                            }
                        }
                    };
                    if o != Ordering::Equal {
                        return o;
                    }
                }
                Ordering::Equal
            });
            Ok(keyed.into_iter().map(|(_, v)| v).collect())
        }
        "defineVariable" => {
            check_args(name, args, 1, 2)?;
            let Some(vn) = str_arg(args, 0, ctx_in, env, f)? else {
                return err("defineVariable requires a name");
            };
            if f.defs.iter().any(|(n, _)| *n == vn)
                || matches!(
                    vn.as_str(),
                    "context" | "resource" | "rootResource" | "ucum" | "sct" | "loinc"
                )
            {
                return err(format!("Variable %{vn} is already defined"));
            }
            let val = if args.len() == 2 {
                eval_scoped(&args[1], b, env, f)?
            } else {
                b.clone()
            };
            f.defs.push((vn, val));
            Ok(b.clone())
        }
        "lowBoundary" | "highBoundary" => {
            check_args(name, args, 0, 1)?;
            let Some(v) = single(b, name)? else {
                return Ok(vec![]);
            };
            let p = if args.len() == 1 {
                int_arg(args, 0, ctx_in, env, f)?
            } else {
                None
            };
            let high = name == "highBoundary";
            Ok(match v.to_system() {
                Some(Value::Dec(d)) => boundary_dec(d, p, high)
                    .map(Value::Dec)
                    .into_iter()
                    .collect(),
                Some(Value::Int(i)) => boundary_dec(Decimal::from(i), p, high)
                    .map(Value::Dec)
                    .into_iter()
                    .collect(),
                Some(Value::Quantity(d, u)) => boundary_dec(d, p, high)
                    .map(|d| Value::Quantity(d, u))
                    .into_iter()
                    .collect(),
                Some(Value::Date(d)) => boundary_dt(&d, p, high)
                    .map(Value::Date)
                    .into_iter()
                    .collect(),
                Some(Value::DateTime(d)) => boundary_dt(&d, p, high)
                    .map(Value::DateTime)
                    .into_iter()
                    .collect(),
                Some(Value::Time(d)) => boundary_dt(&d, p, high)
                    .map(Value::Time)
                    .into_iter()
                    .collect(),
                _ => vec![],
            })
        }
        "precision" => {
            check_args(name, args, 0, 0)?;
            let Some(v) = single(b, name)? else {
                return Ok(vec![]);
            };
            Ok(match v.to_system() {
                Some(Value::Dec(d)) => vec![Value::Int(dec_precision(&d) as i64)],
                Some(Value::Int(_)) => vec![Value::Int(0)],
                Some(Value::Date(d) | Value::DateTime(d) | Value::Time(d)) => {
                    vec![Value::Int(dt_precision(&d))]
                }
                _ => vec![],
            })
        }
        "comparable" => {
            check_args(name, args, 1, 1)?;
            let Some(v) = single(b, name)? else {
                return Ok(vec![]);
            };
            let o = eval_scoped(&args[0], ctx_in, env, f)?;
            let Some(w) = single(&o, name)? else {
                return Ok(vec![]);
            };
            match (v.to_system(), w.to_system()) {
                (Some(Value::Quantity(_, u1)), Some(Value::Quantity(_, u2))) => {
                    let (a, b2) = (
                        crate::ucum::canonical(&ucum_unit(&u1)),
                        crate::ucum::canonical(&ucum_unit(&u2)),
                    );
                    Ok(bool_c(
                        matches!((a, b2), (Some((k1, _)), Some((k2, _))) if k1 == k2),
                    ))
                }
                _ => Ok(bool_c(false)),
            }
        }
        // ---------------------------------------------------- date components (2.1)
        "yearOf" | "monthOf" | "dayOf" | "hourOf" | "minuteOf" | "secondOf" | "millisecondOf"
        | "timezoneOffsetOf" => {
            let Some(v) = single(b, name)? else {
                return Ok(vec![]);
            };
            let Some(Value::Date(d) | Value::DateTime(d) | Value::Time(d)) = v.to_system() else {
                return Ok(vec![]);
            };
            let r: Option<i64> = match name {
                "yearOf" => Some(d.year as i64),
                "monthOf" => d.month.map(|x| x as i64),
                "dayOf" => d.day.map(|x| x as i64),
                "hourOf" => d.hour.map(|x| x as i64),
                "minuteOf" => d.minute.map(|x| x as i64),
                "secondOf" => d.second.map(|x| x as i64),
                "millisecondOf" => d
                    .frac
                    .as_ref()
                    .map(|f| format!("{:0<3}", &f[..f.len().min(3)]).parse().unwrap_or(0)),
                _ => d.tz.map(|t| t as i64),
            };
            if name == "timezoneOffsetOf" {
                return Ok(r
                    .map(|m| Value::Dec(Decimal::from(m) / Decimal::from(60)))
                    .into_iter()
                    .collect());
            }
            Ok(r.map(Value::Int).into_iter().collect())
        }
        // ---------------------------------------------------- FHIR
        "extension" => {
            check_args(name, args, 1, 1)?;
            let Some(url) = str_arg(args, 0, ctx_in, env, f)? else {
                return Ok(vec![]);
            };
            let mut out = Vec::new();
            for v in b {
                let mut exts = Vec::new();
                children_named(v, "extension", &mut exts);
                for e in exts {
                    if let Value::Node(n) = &e {
                        if n.tree.child_value(n.id, "url") == Some(url.as_str()) {
                            out.push(e.clone());
                        }
                    }
                }
            }
            Ok(out)
        }
        "hasValue" => {
            check_args(name, args, 0, 0)?;
            Ok(bool_c(
                b.len() == 1
                    && matches!(&b[0], Value::Node(n) if n.node().kind == Kind::Primitive && n.node().value.is_some()),
            ))
        }
        "getValue" => {
            check_args(name, args, 0, 0)?;
            if b.len() == 1 {
                if let Value::Node(n) = &b[0] {
                    if n.node().kind == Kind::Primitive {
                        return Ok(node_system_value(n).into_iter().collect());
                    }
                }
            }
            Ok(vec![])
        }
        "hasCoding" => {
            check_args(name, args, 2, 2)?;
            let (Some(sys), Some(code)) = (
                str_arg(args, 0, ctx_in, env, f)?,
                str_arg(args, 1, ctx_in, env, f)?,
            ) else {
                return Ok(vec![]);
            };
            let mut hit = false;
            for v in b {
                if let Value::Node(n) = v {
                    for c in n.tree.children_named(n.id, "coding") {
                        if n.tree.child_value(c, "system") == Some(sys.as_str())
                            && n.tree.child_value(c, "code") == Some(code.as_str())
                        {
                            hit = true;
                        }
                    }
                }
            }
            Ok(bool_c(hit))
        }
        "resolve" => {
            check_args(name, args, 0, 0)?;
            let mut out = Vec::new();
            for v in b {
                let reference = match v {
                    Value::Node(n) if n.node().kind == Kind::Complex => {
                        n.tree.child_value(n.id, "reference").map(String::from)
                    }
                    other => other.as_str(),
                };
                let Some(r) = reference else { continue };
                let from = match v {
                    Value::Node(n) => n.clone(),
                    _ => match ctx_in.first() {
                        Some(Value::Node(n)) => n.clone(),
                        _ => continue,
                    },
                };
                if let Some(res) = resolve_local(&r, &from).or_else(|| env.hooks.resolve(&r, &from))
                {
                    out.push(res);
                }
            }
            Ok(out)
        }
        "memberOf" => {
            check_args(name, args, 1, 1)?;
            let Some(vs) = str_arg(args, 0, ctx_in, env, f)? else {
                return Ok(vec![]);
            };
            let Some(v) = single(b, name)? else {
                return Ok(vec![]);
            };
            Ok(opt_bool(env.hooks.member_of(v, &vs)))
        }
        "conformsTo" => {
            check_args(name, args, 1, 1)?;
            let Some(p) = str_arg(args, 0, ctx_in, env, f)? else {
                return Ok(vec![]);
            };
            let Some(v) = single(b, name)? else {
                return Ok(vec![]);
            };
            if let Some(ctx) = env.ctx {
                if ctx.structure(&p).is_none() {
                    return err(format!("Unable to resolve profile {p}"));
                }
            }
            Ok(opt_bool(env.hooks.conforms_to(v, &p)))
        }
        "subsumes" | "subsumedBy" => {
            check_args(name, args, 1, 1)?;
            let Some(v) = single(b, name)? else {
                return Ok(vec![]);
            };
            let o = eval_scoped(&args[0], ctx_in, env, f)?;
            let Some(w) = single(&o, name)? else {
                return Ok(vec![]);
            };
            let code_of = |x: &Value| -> Option<(String, String)> {
                match x {
                    Value::Node(n) => Some((
                        n.tree.child_value(n.id, "system")?.to_string(),
                        n.tree.child_value(n.id, "code")?.to_string(),
                    )),
                    _ => None,
                }
            };
            let (Some((s1, c1)), Some((s2, c2))) = (code_of(v), code_of(w)) else {
                return Ok(vec![]);
            };
            if s1 != s2 {
                return Ok(bool_c(false));
            }
            Ok(opt_bool(if name == "subsumes" {
                env.hooks.subsumes(&s1, &c1, &c2)
            } else {
                env.hooks.subsumes(&s1, &c2, &c1)
            }))
        }
        "htmlChecks" | "htmlChecks2" => {
            check_args(name, args, 0, 0)?;
            let Some(v) = single(b, name)? else {
                return Ok(vec![]);
            };
            Ok(bool_c(env.hooks.html_checks(v).unwrap_or(true)))
        }
        "elementDefinition" | "slice" | "checkModifiers" => Ok(b.clone()),
        "isKnown" => Ok(bool_c(true)),
        "getResourceKey" => Ok(b
            .iter()
            .filter_map(|v| match v {
                Value::Node(n) if n.node().kind == Kind::Resource => n
                    .tree
                    .child_value(n.id, "id")
                    .map(|id| Value::Str(format!("{}/{}", n.node().type_code, id))),
                _ => None,
            })
            .collect()),
        "getReferenceKey" => Ok(b
            .iter()
            .filter_map(|v| match v {
                Value::Node(n) => n.tree.child_value(n.id, "reference").map(|r| {
                    Value::Str(
                        r.rsplit('/')
                            .take(2)
                            .collect::<Vec<_>>()
                            .into_iter()
                            .rev()
                            .collect::<Vec<_>>()
                            .join("/"),
                    )
                }),
                _ => None,
            })
            .collect()),
        _ => err(format!("The name {name} is not a valid function name")),
    }
}

fn conv(
    name: &str,
    b: &Collection,
    args: &[Expr],
    fun: impl Fn(&Value) -> Option<Value>,
) -> R<Collection> {
    check_args(name, args, 0, 0)?;
    let Some(v) = single(b, name)? else {
        return Ok(vec![]);
    };
    let r = fun(v);
    if name.starts_with("convertsTo") {
        Ok(bool_c(r.is_some()))
    } else {
        Ok(r.into_iter().collect())
    }
}

/// Resolve a reference within the same document: contained resources and Bundle entries.
pub fn resolve_local(reference: &str, from: &NodeRef) -> Option<Value> {
    let tree = &from.tree;
    if let Some(id) = reference.strip_prefix('#') {
        // container resource: nearest resource that holds contained
        let mut r = tree.resource_of(from.id);
        loop {
            for c in tree.children_named(r, "contained") {
                if tree.child_value(c, "id") == Some(id) {
                    return Some(Value::Node(NodeRef {
                        tree: tree.clone(),
                        id: c,
                    }));
                }
            }
            if id.is_empty() {
                return Some(Value::Node(NodeRef {
                    tree: tree.clone(),
                    id: r,
                }));
            }
            r = tree.resource_of(tree.node(r).parent?);
        }
    }
    // bundle entries
    let mut cur = Some(from.id);
    while let Some(c) = cur {
        let n = tree.node(c);
        if n.kind == Kind::Resource && n.type_code == "Bundle" {
            for e in tree.children_named(c, "entry") {
                let full = tree.child_value(e, "fullUrl");
                let res = tree.child(e, "resource");
                if let (Some(fu), Some(res)) = (full, res) {
                    if fu == reference
                        || fu.ends_with(&format!("/{reference}")) && reference.contains('/')
                    {
                        return Some(Value::Node(NodeRef {
                            tree: tree.clone(),
                            id: res,
                        }));
                    }
                }
                if let Some(res) = res {
                    let rt = &tree.node(res).type_code;
                    if let Some(id) = tree.child_value(res, "id") {
                        if reference == format!("{rt}/{id}") {
                            return Some(Value::Node(NodeRef {
                                tree: tree.clone(),
                                id: res,
                            }));
                        }
                    }
                }
            }
        }
        cur = n.parent;
    }
    None
}
