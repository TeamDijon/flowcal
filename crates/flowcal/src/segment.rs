//! Shopify's customer segment query language, the subset a customer's own fields carry, for the fixture store's
//! `customerSegmentMembership` (Flow's Look up customer in segment). lsf evaluates segments itself
//! (`--store lsf:<url>`); this is the fixture store's evaluator.
//!
//! Filters: `customer_tags` (CONTAINS / NOT CONTAINS), `amount_spent`, `number_of_orders`, `email_subscription_status`,
//! `sms_subscription_status`, `customer_countries` (CONTAINS), `customer_added_date`, `customer_email_domain`,
//! `customer_account_status`. Operators `=`, `!=`, `>`, `>=`, `<`, `<=`, `BETWEEN x AND y`, `IS NULL`, `IS NOT NULL`;
//! `AND`, `OR`, `NOT`, parentheses. Dates: `2026-01-01`, `'2026-01-01'`, `today`, `yesterday`, `-30d` (`d`, `w`, `m`,
//! `y`), compared by UTC day. Any other filter or form: `not covered: segment clause <x>` (Shopify's segment editor
//! [doc help.shopify.com .../customers/customer-segmentation/segmentation-query-language]).

use crate::{error, not_covered, time, Result};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Word(String),
    Str(String),
    Op(String),
    Open,
    Close,
    Comma,
}

fn tokens(q: &str) -> Result<Vec<Tok>> {
    let c: Vec<char> = q.chars().collect();
    let mut out = vec![];
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        if ch.is_whitespace() {
            i += 1;
        } else if ch == '\'' || ch == '"' {
            let mut j = i + 1;
            let mut s = String::new();
            while j < c.len() && c[j] != ch {
                s.push(c[j]);
                j += 1;
            }
            if j >= c.len() {
                return error(format!("segment query: unterminated string at {i}"));
            }
            out.push(Tok::Str(s));
            i = j + 1;
        } else if ch == '(' {
            out.push(Tok::Open);
            i += 1;
        } else if ch == ')' {
            out.push(Tok::Close);
            i += 1;
        } else if ch == ',' {
            out.push(Tok::Comma);
            i += 1;
        } else if "=!<>".contains(ch) {
            let two: String = c[i..(i + 2).min(c.len())].iter().collect();
            let op = if ["!=", ">=", "<="].contains(&two.as_str()) { two } else { ch.to_string() };
            i += op.len();
            out.push(Tok::Op(op));
        } else {
            let mut s = String::new();
            while i < c.len() && !c[i].is_whitespace() && !"()',\"=!<>".contains(c[i]) {
                s.push(c[i]);
                i += 1;
            }
            out.push(Tok::Word(s));
        }
    }
    Ok(out)
}

/// A clause's right-hand value.
#[derive(Debug, Clone)]
enum Lit {
    Text(String),
    Word(String),
}

impl Lit {
    fn text(&self) -> &str {
        match self {
            Lit::Text(s) | Lit::Word(s) => s,
        }
    }
}

#[derive(Debug, Clone)]
enum Expr {
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
    Cmp(String, String, Lit),
    Between(String, Lit, Lit),
    Contains(String, Lit, bool),
    Null(String, bool),
}

struct P {
    t: Vec<Tok>,
    i: usize,
}

impl P {
    fn peek_kw(&self, kw: &str) -> bool {
        matches!(self.t.get(self.i), Some(Tok::Word(w)) if w.eq_ignore_ascii_case(kw))
    }
    fn kw(&mut self, kw: &str) -> bool {
        let hit = self.peek_kw(kw);
        if hit {
            self.i += 1;
        }
        hit
    }
    fn or(&mut self) -> Result<Expr> {
        let mut e = self.and()?;
        while self.kw("OR") {
            e = Expr::Or(Box::new(e), Box::new(self.and()?));
        }
        Ok(e)
    }
    fn and(&mut self) -> Result<Expr> {
        let mut e = self.not()?;
        while self.kw("AND") {
            e = Expr::And(Box::new(e), Box::new(self.not()?));
        }
        Ok(e)
    }
    fn not(&mut self) -> Result<Expr> {
        if self.kw("NOT") {
            return Ok(Expr::Not(Box::new(self.not()?)));
        }
        if self.t.get(self.i) == Some(&Tok::Open) {
            self.i += 1;
            let e = self.or()?;
            if self.t.get(self.i) != Some(&Tok::Close) {
                return error("segment query: expected )");
            }
            self.i += 1;
            return Ok(e);
        }
        self.clause()
    }
    fn lit(&mut self) -> Result<Lit> {
        let v = match self.t.get(self.i) {
            Some(Tok::Str(s)) => Lit::Text(s.clone()),
            Some(Tok::Word(w)) => Lit::Word(w.clone()),
            other => return error(format!("segment query: expected a value, got {other:?}")),
        };
        self.i += 1;
        Ok(v)
    }
    fn clause(&mut self) -> Result<Expr> {
        let name = match self.t.get(self.i) {
            Some(Tok::Word(w)) => w.clone(),
            other => return error(format!("segment query: expected a filter, got {other:?}")),
        };
        self.i += 1;
        if matches!(self.t.get(self.i), Some(Tok::Open)) {
            return not_covered(format!("segment clause {name}(...)"));
        }
        if !FILTERS.contains(&name.as_str()) {
            return not_covered(format!("segment clause {name}"));
        }
        if let Some(Tok::Op(op)) = self.t.get(self.i).cloned() {
            self.i += 1;
            return Ok(Expr::Cmp(name, op, self.lit()?));
        }
        if self.kw("CONTAINS") {
            return Ok(Expr::Contains(name, self.lit()?, true));
        }
        if self.kw("NOT") {
            if self.kw("CONTAINS") {
                return Ok(Expr::Contains(name, self.lit()?, false));
            }
            return not_covered(format!("segment clause {name} NOT ..."));
        }
        if self.kw("BETWEEN") {
            let a = self.lit()?;
            if !self.kw("AND") {
                return error("segment query: BETWEEN needs AND");
            }
            return Ok(Expr::Between(name, a, self.lit()?));
        }
        if self.kw("IS") {
            let neg = self.kw("NOT");
            if !self.kw("NULL") {
                return error("segment query: IS needs NULL");
            }
            return Ok(Expr::Null(name, !neg));
        }
        not_covered(format!("segment clause {name} {:?}", self.t.get(self.i)))
    }
}

const FILTERS: &[&str] = &[
    "customer_tags",
    "amount_spent",
    "number_of_orders",
    "email_subscription_status",
    "sms_subscription_status",
    "customer_countries",
    "customer_added_date",
    "customer_email_domain",
    "customer_account_status",
];

fn parse(q: &str) -> Result<Expr> {
    let mut p = P { t: tokens(q)?, i: 0 };
    if p.t.is_empty() {
        return error("segment query is empty");
    }
    let e = p.or()?;
    if p.i < p.t.len() {
        return error(format!("segment query: unexpected {:?}", p.t[p.i]));
    }
    Ok(e)
}

/// A number the store writes as a number, a string, or a MoneyV2 (`{ amount }`).
fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        Value::Object(o) => o.get("amount").and_then(num),
        _ => None,
    }
}

const DAY: i64 = 86_400_000;

/// A date value as a UTC day number.
fn day_of(l: &Lit, now: i64) -> Result<i64> {
    let s = l.text();
    let today = now.div_euclid(DAY);
    match s.to_ascii_lowercase().as_str() {
        "today" => return Ok(today),
        "yesterday" => return Ok(today - 1),
        _ => {}
    }
    if let Some(rest) = s.strip_prefix('-') {
        let (n, unit) = rest.split_at(rest.len().saturating_sub(1));
        if let Ok(n) = n.parse::<i64>() {
            return match unit {
                "d" => Ok(today - n),
                "w" => Ok(today - 7 * n),
                "m" => Ok(time::add_months(now, -n).div_euclid(DAY)),
                "y" => Ok(time::add_months(now, -12 * n).div_euclid(DAY)),
                _ => not_covered(format!("segment clause date {s}")),
            };
        }
    }
    match time::parse(s) {
        Some(ms) => Ok(ms.div_euclid(DAY)),
        None => not_covered(format!("segment clause date {s}")),
    }
}

/// The customer's value for a filter: a number, a day, a text, or a list of texts.
enum Got {
    Num(Option<f64>),
    Day(Option<i64>),
    Text(Option<String>),
    List(Vec<String>),
}

fn field(name: &str, c: &Value, orders: &[Value]) -> Got {
    let s = |p: &str| c.pointer(p).and_then(Value::as_str).map(str::to_string);
    let id = c.get("id").and_then(Value::as_str).unwrap_or("");
    let own = || orders.iter().filter(|o| o.pointer("/customer/id").and_then(Value::as_str) == Some(id) && !id.is_empty());
    match name {
        "customer_tags" => Got::List(c.get("tags").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect()),
        "amount_spent" => Got::Num(c.get("amountSpent").and_then(num).or_else(|| Some(own().filter_map(|o| o.pointer("/totalPriceSet/shopMoney/amount").and_then(num)).sum()))),
        "number_of_orders" => Got::Num(c.get("numberOfOrders").and_then(num).or_else(|| Some(own().count() as f64))),
        "email_subscription_status" => Got::Text(s("/emailMarketingConsent/marketingState")),
        "sms_subscription_status" => Got::Text(s("/smsMarketingConsent/marketingState")),
        "customer_countries" => {
            let mut l: Vec<String> = c.get("addresses").and_then(Value::as_array).into_iter().flatten().chain(c.get("defaultAddress")).filter_map(|a| a.get("countryCodeV2").or(a.get("countryCode")).and_then(Value::as_str)).map(str::to_string).collect();
            l.dedup();
            Got::List(l)
        }
        "customer_added_date" => Got::Day(c.get("createdAt").and_then(Value::as_str).and_then(time::parse).map(|ms| ms.div_euclid(DAY))),
        "customer_email_domain" => Got::Text(s("/email").and_then(|e| e.rsplit_once('@').map(|(_, d)| d.to_lowercase()))),
        "customer_account_status" => Got::Text(s("/state")),
        _ => Got::Text(None),
    }
}

fn cmp<T: PartialOrd>(a: T, op: &str, b: T) -> Result<bool> {
    Ok(match op {
        "=" => a == b,
        "!=" => a != b,
        ">" => a > b,
        ">=" => a >= b,
        "<" => a < b,
        "<=" => a <= b,
        _ => return error(format!("segment query: operator {op}")),
    })
}

fn eval(e: &Expr, c: &Value, orders: &[Value], now: i64) -> Result<bool> {
    Ok(match e {
        Expr::And(a, b) => eval(a, c, orders, now)? && eval(b, c, orders, now)?,
        Expr::Or(a, b) => eval(a, c, orders, now)? || eval(b, c, orders, now)?,
        Expr::Not(a) => !eval(a, c, orders, now)?,
        Expr::Null(f, want_null) => {
            let null = match field(f, c, orders) {
                Got::Num(v) => v.is_none(),
                Got::Day(v) => v.is_none(),
                Got::Text(v) => v.is_none(),
                Got::List(v) => v.is_empty(),
            };
            null == *want_null
        }
        Expr::Contains(f, v, yes) => match field(f, c, orders) {
            Got::List(l) => l.iter().any(|x| x.eq_ignore_ascii_case(v.text())) == *yes,
            _ => return not_covered(format!("segment clause {f} CONTAINS")),
        },
        Expr::Cmp(f, op, v) => match field(f, c, orders) {
            Got::Num(Some(x)) => match v.text().parse::<f64>() {
                Ok(y) => cmp(x, op, y)?,
                Err(_) => return error(format!("segment query: {f} takes a number, got {}", v.text())),
            },
            Got::Day(Some(x)) => cmp(x, op, day_of(v, now)?)?,
            Got::Text(Some(x)) => cmp(x.to_lowercase(), op, v.text().to_lowercase())?,
            Got::Num(None) | Got::Day(None) | Got::Text(None) => op == "!=",
            Got::List(_) => return not_covered(format!("segment clause {f} {op}")),
        },
        Expr::Between(f, a, b) => match field(f, c, orders) {
            Got::Num(Some(x)) => {
                let (a, b) = (a.text().parse::<f64>().unwrap_or(f64::NAN), b.text().parse::<f64>().unwrap_or(f64::NAN));
                x >= a && x <= b
            }
            Got::Day(Some(x)) => x >= day_of(a, now)? && x <= day_of(b, now)?,
            Got::Num(None) | Got::Day(None) => false,
            _ => return not_covered(format!("segment clause {f} BETWEEN")),
        },
    })
}

/// Whether the customer is in the segment its query defines. `orders`: the store's orders (amount spent and the
/// number of orders when the customer does not carry them); `now`: the store's clock (ms).
pub fn member(query: &str, customer: &Value, orders: &[Value], now: i64) -> Result<bool> {
    eval(&parse(query)?, customer, orders, now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn m(q: &str, c: &Value) -> Result<bool> {
        member(q, c, &[], time::parse("2026-11-22T12:00:00Z").unwrap())
    }

    #[test]
    fn the_customer_fields() {
        let c = json!({ "id": "gid://shopify/Customer/1", "email": "A@Gmail.com", "tags": ["VIP", "b2b"], "amountSpent": { "amount": "150.0" }, "numberOfOrders": "3",
            "emailMarketingConsent": { "marketingState": "SUBSCRIBED" }, "defaultAddress": { "countryCodeV2": "FR" }, "createdAt": "2026-11-01T10:00:00Z" });
        assert!(m("customer_tags CONTAINS 'vip'", &c).unwrap());
        assert!(!m("customer_tags NOT CONTAINS 'vip'", &c).unwrap());
        assert!(m("amount_spent >= 100 AND number_of_orders > 2", &c).unwrap());
        assert!(!m("amount_spent > 150", &c).unwrap());
        assert!(m("email_subscription_status = 'SUBSCRIBED'", &c).unwrap());
        assert!(m("customer_countries CONTAINS 'FR' AND customer_email_domain = 'gmail.com'", &c).unwrap());
        assert!(m("customer_added_date >= -30d", &c).unwrap());
        assert!(!m("customer_added_date < 2026-11-01", &c).unwrap());
        assert!(m("customer_added_date BETWEEN 2026-10-01 AND 2026-11-01", &c).unwrap());
        assert!(m("(number_of_orders = 0 OR customer_tags CONTAINS 'b2b') AND NOT amount_spent < 10", &c).unwrap());
        assert!(m("sms_subscription_status IS NULL", &c).unwrap());
    }

    #[test]
    fn beyond_the_subset_is_not_covered() {
        let c = json!({});
        assert_eq!(m("predicted_spend_tier = 'HIGH'", &c).unwrap_err(), crate::FlowError::NotCovered("segment clause predicted_spend_tier".into()));
        assert!(m("products_purchased(id: 1) = true", &c).unwrap_err().is_not_covered());
        assert!(!m("customer_tags CONTAINS", &c).unwrap_err().is_not_covered());
    }
}
